//! The insertion modes of the standard: what each token does in each part of a page.

use super::tables::{self, flag};
use super::{Flow, Mode, Parser};
use crate::{State, Tag};
use fang_dom::{Element, Name, Namespace, QuirksMode};

fn is_space(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\x0c' | '\r' | ' ')
}

fn is_heading(name: &str) -> bool {
    matches!(name, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

fn is_hidden_input(tag: &Tag) -> bool {
    tag.attrs
        .iter()
        .any(|(name, value)| *name == "type" && value.eq_ignore_ascii_case("hidden"))
}

const HEADINGS: &[&str] = &["h1", "h2", "h3", "h4", "h5", "h6"];
const TABLE_SECTIONS: &[&str] = &["tbody", "tfoot", "thead"];

/// Start and end of a page.
impl Parser {
    fn no_doctype(&mut self) {
        self.doc.quirks = QuirksMode::Quirks;
        self.mode = Mode::BeforeHtml;
    }

    fn implied_html(&mut self) {
        self.open_implied("html");
        self.mode = Mode::BeforeHead;
    }

    fn implied_head(&mut self) {
        self.head = Some(self.open_implied("head"));
        self.mode = Mode::InHead;
    }

    fn close_head(&mut self) {
        self.pop();
        self.mode = Mode::AfterHead;
    }

    fn close_head_noscript(&mut self) {
        self.pop();
        self.mode = Mode::InHead;
    }

    fn implied_body(&mut self) {
        self.open_implied("body");
        // A template in the head may have cleared this.
        self.frameset_ok = true;
        self.mode = Mode::InBody;
    }

    /// The end of the input: adds missing elements and closes the open ones.
    pub fn finish(&mut self) {
        loop {
            match self.mode {
                Mode::Initial => self.no_doctype(),
                Mode::BeforeHtml => self.implied_html(),
                Mode::BeforeHead => self.implied_head(),
                Mode::InHead => self.close_head(),
                Mode::InHeadNoscript => self.close_head_noscript(),
                Mode::AfterHead => self.implied_body(),
                Mode::Text => {
                    self.pop();
                    self.mode = self.original_mode;
                }
                Mode::InTableText => self.flush_table_text(),
                Mode::AfterBody
                | Mode::AfterAfterBody
                | Mode::InFrameset
                | Mode::AfterFrameset
                | Mode::AfterAfterFrameset => return,
                _ => {
                    // A template in the head still needs the body after it.
                    if self.template_modes.is_empty() || !self.in_template() {
                        return;
                    }
                    self.close_template();
                }
            }
        }
    }
}

/// Text.
impl Parser {
    /// Handles a run of text. Some modes treat spaces differently from other
    /// characters, so there the run is split.
    pub fn text(&mut self, mut text: &str) {
        while let Some(first) = text.chars().next() {
            if self.text_is_foreign() {
                self.foreign_text(text);
                return;
            }
            let len = match self.mode {
                Mode::InBody
                | Mode::InCaption
                | Mode::InCell
                | Mode::InTemplate
                | Mode::Text
                | Mode::InTableText => text.len(),
                _ => {
                    let space = is_space(first);
                    text.find(|c| is_space(c) != space).unwrap_or(text.len())
                }
            };
            if self.text_run(&text[..len], is_space(first)) == Flow::Done {
                text = &text[len..];
            }
        }
    }

    fn text_is_foreign(&self) -> bool {
        self.adjusted_current().is_some_and(|open| {
            open.namespace != Namespace::Html && !open.has(flag::MATH_TEXT | flag::HTML_POINT)
        })
    }

    fn foreign_text(&mut self, text: &str) {
        self.frameset_ok &= text.chars().all(|c| is_space(c) || c == '\0');
        if text.contains('\0') {
            self.insert_text(&text.replace('\0', "\u{fffd}"));
        } else {
            self.insert_text(text);
        }
    }

    /// `space` tells whether `text` is only whitespace, in modes where that matters.
    fn text_run(&mut self, text: &str, space: bool) -> Flow {
        match self.mode {
            Mode::Initial | Mode::BeforeHtml | Mode::BeforeHead if space => {}
            Mode::Initial => {
                self.no_doctype();
                return Flow::Again;
            }
            Mode::BeforeHtml => {
                self.implied_html();
                return Flow::Again;
            }
            Mode::BeforeHead => {
                self.implied_head();
                return Flow::Again;
            }
            Mode::InHead
            | Mode::InHeadNoscript
            | Mode::AfterHead
            | Mode::InColumnGroup
            | Mode::InFrameset
            | Mode::AfterFrameset
                if space =>
            {
                self.insert_text(text);
            }
            Mode::InHead => {
                self.close_head();
                return Flow::Again;
            }
            Mode::InHeadNoscript => {
                self.close_head_noscript();
                return Flow::Again;
            }
            Mode::AfterHead => {
                self.implied_body();
                return Flow::Again;
            }
            Mode::InColumnGroup => return self.leave_column_group(),
            Mode::InFrameset | Mode::AfterFrameset => {}
            Mode::AfterAfterFrameset if !space => {}
            Mode::AfterBody | Mode::AfterAfterBody if !space => {
                self.mode = Mode::InBody;
                return Flow::Again;
            }
            Mode::InTable | Mode::InTableBody | Mode::InRow => {
                let in_table = self
                    .current()
                    .is_some_and(|open| open.has(flag::FOSTER) || open.is("template"));
                if in_table {
                    // Decide about this text when all of it is known.
                    self.original_mode = self.mode;
                    self.mode = Mode::InTableText;
                    return Flow::Again;
                }
                self.foster = true;
                self.body_text(text);
                self.foster = false;
            }
            Mode::InTableText => self.table_text.extend(text.split('\0')),
            Mode::Text => self.insert_text(text),
            _ => self.body_text(text),
        }
        Flow::Done
    }

    fn body_text(&mut self, text: &str) {
        for part in text.split('\0').filter(|part| !part.is_empty()) {
            self.reconstruct_formatting();
            self.insert_text(part);
            self.frameset_ok &= part.chars().all(is_space);
        }
    }

    /// Text in a table moves in front of the table, but spaces between tags stay.
    pub fn flush_table_text(&mut self) {
        self.mode = self.original_mode;
        let text = std::mem::take(&mut self.table_text);
        if text.is_empty() {
            return;
        }
        if text.chars().all(is_space) {
            self.insert_text(&text);
        } else {
            self.foster = true;
            self.body_text(&text);
            self.foster = false;
        }
    }
}

/// Start tags.
impl Parser {
    pub fn start_tag(&mut self, mut tag: Tag) {
        let html = self.adjusted_current().is_none_or(|open| {
            open.namespace == Namespace::Html
                || open.has(flag::HTML_POINT)
                || open.has(flag::MATH_TEXT) && tag.name != "mglyph" && tag.name != "malignmark"
                || open.name == "annotation-xml" && tag.name == "svg"
        });
        if !html && !self.foreign_start(&mut tag) {
            return;
        }
        while self.start(self.mode, &mut tag) == Flow::Again {}
    }

    /// Returns true if the tag ends the foreign content and must be handled as HTML.
    fn foreign_start(&mut self, tag: &mut Tag) -> bool {
        if tables::leaves_foreign(&tag.name, &tag.attrs) {
            self.leave_foreign();
            return true;
        }
        let namespace = self
            .adjusted_current()
            .map_or(Namespace::Html, |open| open.namespace);
        self.open_foreign(tag, namespace);
        false
    }

    fn leave_foreign(&mut self) {
        self.pop_while(|open| {
            open.namespace != Namespace::Html && !open.has(flag::MATH_TEXT | flag::HTML_POINT)
        });
    }

    /// Applies the rules of `mode`, which can differ from the current mode.
    fn start(&mut self, mode: Mode, tag: &mut Tag) -> Flow {
        let name = tag.name.clone();
        let name = &*name;
        match mode {
            Mode::Initial => {
                self.no_doctype();
                return Flow::Again;
            }
            Mode::BeforeHtml => {
                if name != "html" {
                    self.implied_html();
                    return Flow::Again;
                }
                self.open(tag);
                self.mode = Mode::BeforeHead;
            }
            Mode::BeforeHead => match name {
                "html" => return self.start(Mode::InBody, tag),
                "head" => {
                    self.head = Some(self.open(tag));
                    self.mode = Mode::InHead;
                }
                _ => {
                    self.implied_head();
                    return Flow::Again;
                }
            },
            Mode::InHead => return self.start_in_head(tag),
            Mode::InHeadNoscript => match name {
                "html" => return self.start(Mode::InBody, tag),
                "basefont" | "bgsound" | "link" | "meta" | "noframes" | "style" => {
                    return self.start_in_head(tag);
                }
                "head" | "noscript" => {}
                _ => {
                    self.close_head_noscript();
                    return Flow::Again;
                }
            },
            Mode::AfterHead => return self.start_after_head(tag),
            Mode::InBody => return self.start_in_body(tag),
            // Raw text has no start tags, and table text was handled before the tag.
            Mode::Text | Mode::InTableText => {}
            Mode::InTable => return self.start_in_table(tag),
            Mode::InCaption => match name {
                "caption" | "col" | "colgroup" | "tbody" | "td" | "tfoot" | "th" | "thead"
                | "tr" => {
                    if self.close_caption() {
                        return Flow::Again;
                    }
                }
                _ => return self.start_in_body(tag),
            },
            Mode::InColumnGroup => match name {
                "html" => return self.start_in_body(tag),
                "col" => self.insert_void(tag),
                "template" => return self.start_in_head(tag),
                _ => return self.leave_column_group(),
            },
            Mode::InTableBody => match name {
                "tr" => {
                    self.clear_to(TABLE_SECTIONS);
                    self.open(tag);
                    self.mode = Mode::InRow;
                }
                "th" | "td" => {
                    self.clear_to(TABLE_SECTIONS);
                    self.open_implied("tr");
                    self.mode = Mode::InRow;
                    return Flow::Again;
                }
                "caption" | "col" | "colgroup" | "tbody" | "tfoot" | "thead" => {
                    if self.close_table_section(TABLE_SECTIONS) {
                        return Flow::Again;
                    }
                }
                _ => return self.start_in_table(tag),
            },
            Mode::InRow => match name {
                "th" | "td" => {
                    self.clear_to(&["tr"]);
                    self.open(tag);
                    self.mode = Mode::InCell;
                    self.push_marker();
                }
                "caption" | "col" | "colgroup" | "tbody" | "tfoot" | "thead" | "tr" => {
                    if self.close_row() {
                        return Flow::Again;
                    }
                }
                _ => return self.start_in_table(tag),
            },
            Mode::InCell => match name {
                "caption" | "col" | "colgroup" | "tbody" | "td" | "tfoot" | "th" | "thead"
                | "tr" => {
                    if self.close_cell(&["td", "th"]) {
                        return Flow::Again;
                    }
                }
                _ => return self.start_in_body(tag),
            },
            Mode::InTemplate => {
                // The first tag tells what kind of content the template has.
                let mode = match name {
                    "base" | "basefont" | "bgsound" | "link" | "meta" | "noframes" | "script"
                    | "style" | "template" | "title" => return self.start_in_head(tag),
                    "caption" | "colgroup" | "tbody" | "tfoot" | "thead" => Mode::InTable,
                    "col" => Mode::InColumnGroup,
                    "tr" => Mode::InTableBody,
                    "td" | "th" => Mode::InRow,
                    _ => Mode::InBody,
                };
                self.template_modes.pop();
                self.template_modes.push(mode);
                self.mode = mode;
                return Flow::Again;
            }
            Mode::AfterBody | Mode::AfterAfterBody => {
                if name == "html" {
                    return self.start_in_body(tag);
                }
                self.mode = Mode::InBody;
                return Flow::Again;
            }
            Mode::InFrameset => match name {
                "html" => return self.start_in_body(tag),
                "frameset" => {
                    self.open(tag);
                }
                "frame" => self.insert_void(tag),
                "noframes" => return self.start_in_head(tag),
                _ => {}
            },
            Mode::AfterFrameset | Mode::AfterAfterFrameset => match name {
                "html" => return self.start_in_body(tag),
                "noframes" => return self.start_in_head(tag),
                _ => {}
            },
        }
        Flow::Done
    }

    fn start_in_head(&mut self, tag: &mut Tag) -> Flow {
        match &*tag.name {
            "html" => return self.start_in_body(tag),
            "base" | "basefont" | "bgsound" | "link" | "meta" => self.insert_void(tag),
            "title" => self.open_raw(tag, State::Rcdata),
            "noscript" if !self.scripting => {
                self.open(tag);
                self.mode = Mode::InHeadNoscript;
            }
            "noscript" | "noframes" | "style" => self.open_raw(tag, State::Rawtext),
            "script" => self.open_raw(tag, State::ScriptData),
            "template" => {
                self.push_marker();
                self.frameset_ok = false;
                self.mode = Mode::InTemplate;
                self.template_modes.push(Mode::InTemplate);
                self.open(tag);
            }
            "head" => {}
            _ => {
                self.close_head();
                return Flow::Again;
            }
        }
        Flow::Done
    }

    fn start_after_head(&mut self, tag: &mut Tag) -> Flow {
        match &*tag.name {
            "html" => return self.start_in_body(tag),
            "body" => {
                self.open(tag);
                self.frameset_ok = false;
                self.mode = Mode::InBody;
            }
            "frameset" => {
                self.open(tag);
                self.mode = Mode::InFrameset;
            }
            "base" | "basefont" | "bgsound" | "link" | "meta" | "noframes" | "script" | "style"
            | "template" | "title" => {
                // These belong in the head even if they come after it.
                if let Some(head) = self.head {
                    self.push_open(head, self.stack.len() + 1);
                    self.start_in_head(tag);
                    self.stack.retain(|open| open.id != head);
                }
            }
            "head" => {}
            _ => {
                self.implied_body();
                return Flow::Again;
            }
        }
        Flow::Done
    }

    fn start_in_body(&mut self, tag: &mut Tag) -> Flow {
        let name = tag.name.clone();
        match &*name {
            "html" => {
                if !self.in_template() {
                    self.merge(self.stack[0].id, tag);
                }
            }
            "base" | "basefont" | "bgsound" | "link" | "meta" | "noframes" | "script" | "style"
            | "template" | "title" => return self.start_in_head(tag),
            "body" => {
                if let Some(body) = self.stack.get(1).filter(|open| open.is("body"))
                    && !self.in_template()
                {
                    let id = body.id;
                    self.frameset_ok = false;
                    self.merge(id, tag);
                }
            }
            "frameset" => {
                if let Some(body) = self.stack.get(1).filter(|open| open.is("body"))
                    && self.frameset_ok
                {
                    // Nothing important is in the body yet, so frames can replace it.
                    let id = body.id;
                    self.pop_to(1);
                    self.formatting.clear();
                    self.form = None;
                    self.doc.remove(id);
                    self.open(tag);
                    self.mode = Mode::InFrameset;
                }
            }
            "address" | "article" | "aside" | "blockquote" | "center" | "details" | "dialog"
            | "dir" | "div" | "dl" | "fieldset" | "figcaption" | "figure" | "footer" | "header"
            | "hgroup" | "main" | "menu" | "nav" | "ol" | "p" | "search" | "section"
            | "summary" | "ul" => {
                self.close_p();
                self.open(tag);
            }
            name if is_heading(name) => {
                self.close_p();
                if self.current().is_some_and(|open| open.is_any(HEADINGS)) {
                    self.pop();
                }
                self.open(tag);
            }
            "pre" | "listing" => {
                self.close_p();
                self.open(tag);
                self.skip_line_feed = true;
                self.frameset_ok = false;
            }
            "form" => {
                let in_template = self.in_template_contents();
                if self.form.is_none() || in_template {
                    self.close_p();
                    let form = self.open(tag);
                    if !in_template {
                        self.form = Some(form);
                    }
                }
            }
            "li" => self.open_item(tag, &["li"]),
            "dd" | "dt" => self.open_item(tag, &["dd", "dt"]),
            "plaintext" => {
                self.close_p();
                self.open(tag);
                self.tokens.state = State::Plaintext;
            }
            "button" => {
                if let Some(at) = self.find_in_scope("button") {
                    self.pop_to(at);
                }
                self.reconstruct_formatting();
                self.open(tag);
                self.frameset_ok = false;
            }
            "a" => {
                if let Some((_, old)) = self.find_formatting("a") {
                    self.close_formatting("a");
                    self.forget_formatting(old);
                    self.stack.retain(|open| open.id != old);
                }
                self.open_formatting(tag);
            }
            "b" | "big" | "code" | "em" | "font" | "i" | "s" | "small" | "strike" | "strong"
            | "tt" | "u" => self.open_formatting(tag),
            "nobr" => {
                self.reconstruct_formatting();
                if self.find_in_scope("nobr").is_some() {
                    self.close_formatting("nobr");
                }
                self.open_formatting(tag);
            }
            "applet" | "marquee" | "object" => {
                self.reconstruct_formatting();
                self.open(tag);
                self.push_marker();
                self.frameset_ok = false;
            }
            "table" => {
                if self.doc.quirks != QuirksMode::Quirks {
                    self.close_p();
                }
                self.open(tag);
                self.frameset_ok = false;
                self.mode = Mode::InTable;
            }
            "area" | "br" | "embed" | "img" | "keygen" | "wbr" => {
                self.reconstruct_formatting();
                self.insert_void(tag);
                self.frameset_ok = false;
            }
            "input" => {
                if self.context.is_some_and(|open| open.is("select")) {
                    return Flow::Done;
                }
                if let Some(at) = self.find_in_scope("select") {
                    self.pop_to(at);
                }
                self.reconstruct_formatting();
                self.frameset_ok &= is_hidden_input(tag);
                self.insert_void(tag);
            }
            "param" | "source" | "track" => self.insert_void(tag),
            "hr" => {
                self.close_p();
                if self.find_in_scope("select").is_some() {
                    self.close_implied("");
                }
                self.insert_void(tag);
                self.frameset_ok = false;
            }
            "image" => {
                tag.name = "img".into();
                return self.start_in_body(tag);
            }
            "textarea" => {
                self.open_raw(tag, State::Rcdata);
                self.skip_line_feed = true;
                self.frameset_ok = false;
            }
            "xmp" => {
                self.close_p();
                self.reconstruct_formatting();
                self.frameset_ok = false;
                self.open_raw(tag, State::Rawtext);
            }
            "iframe" => {
                self.frameset_ok = false;
                self.open_raw(tag, State::Rawtext);
            }
            "noembed" => self.open_raw(tag, State::Rawtext),
            "noscript" if self.scripting => self.open_raw(tag, State::Rawtext),
            "select" => {
                if self.context.is_some_and(|open| open.is("select")) {
                    return Flow::Done;
                }
                if let Some(at) = self.find_in_scope("select") {
                    self.pop_to(at);
                    return Flow::Done;
                }
                self.reconstruct_formatting();
                self.open(tag);
                self.frameset_ok = false;
            }
            "option" | "optgroup" => {
                if self.find_in_scope("select").is_some() {
                    self.close_implied(if &*name == "option" { "optgroup" } else { "" });
                } else if self.current_is("option") {
                    self.pop();
                }
                self.reconstruct_formatting();
                self.open(tag);
            }
            "rb" | "rtc" | "rp" | "rt" => {
                if self.find_in_scope("ruby").is_some() {
                    let small = matches!(&*name, "rp" | "rt");
                    self.close_implied(if small { "rtc" } else { "" });
                }
                self.open(tag);
            }
            "math" => {
                self.reconstruct_formatting();
                self.open_foreign(tag, Namespace::MathMl);
            }
            "svg" => {
                self.reconstruct_formatting();
                self.open_foreign(tag, Namespace::Svg);
            }
            "caption" | "col" | "colgroup" | "frame" | "head" | "tbody" | "td" | "tfoot" | "th"
            | "thead" | "tr" => {}
            _ => {
                self.reconstruct_formatting();
                self.open(tag);
            }
        }
        Flow::Done
    }

    fn open_formatting(&mut self, tag: &mut Tag) {
        self.reconstruct_formatting();
        let id = self.open(tag);
        self.push_formatting(id);
    }

    /// Opens a list item and closes the one before it.
    fn open_item(&mut self, tag: &mut Tag, names: &[&str]) {
        self.frameset_ok = false;
        for at in (0..self.stack.len()).rev() {
            let open = self.stack[at];
            if open.is_any(names) {
                self.pop_to(at);
                break;
            }
            if open.has(flag::SPECIAL) && !open.is_any(&["address", "div", "p"]) {
                break;
            }
        }
        self.close_p();
        self.open(tag);
    }

    fn start_in_table(&mut self, tag: &mut Tag) -> Flow {
        match &*tag.name {
            "caption" => {
                self.clear_to(&["table"]);
                self.push_marker();
                self.open(tag);
                self.mode = Mode::InCaption;
            }
            "colgroup" => {
                self.clear_to(&["table"]);
                self.open(tag);
                self.mode = Mode::InColumnGroup;
            }
            "col" => {
                self.clear_to(&["table"]);
                self.open_implied("colgroup");
                self.mode = Mode::InColumnGroup;
                return Flow::Again;
            }
            "tbody" | "tfoot" | "thead" => {
                self.clear_to(&["table"]);
                self.open(tag);
                self.mode = Mode::InTableBody;
            }
            "td" | "th" | "tr" => {
                self.clear_to(&["table"]);
                self.open_implied("tbody");
                self.mode = Mode::InTableBody;
                return Flow::Again;
            }
            "table" => {
                if self.close_table() {
                    return Flow::Again;
                }
            }
            "style" | "script" | "template" => return self.start_in_head(tag),
            "input" if is_hidden_input(tag) => self.insert_void(tag),
            "form" => {
                if self.form.is_none() || self.in_template_contents() {
                    let form = self.open(tag);
                    if !self.in_template_contents() {
                        self.form = Some(form);
                    }
                    self.pop();
                }
            }
            _ => {
                self.foster = true;
                let flow = self.start_in_body(tag);
                self.foster = false;
                return flow;
            }
        }
        Flow::Done
    }
}

/// Closing table parts. The functions return whether there was something to close.
impl Parser {
    /// Closes everything inside the nearest table part from `names`.
    fn clear_to(&mut self, names: &[&str]) {
        self.pop_while(|open| !open.is_any(names) && !open.is_any(&["template", "html"]));
    }

    fn close_table(&mut self) -> bool {
        let Some(at) = self.find_in_table_scope(&["table"]) else {
            return false;
        };
        self.pop_to(at);
        self.reset_mode();
        true
    }

    fn close_caption(&mut self) -> bool {
        let Some(at) = self.find_in_table_scope(&["caption"]) else {
            return false;
        };
        self.pop_to(at);
        self.clear_to_marker();
        self.mode = Mode::InTable;
        true
    }

    fn leave_column_group(&mut self) -> Flow {
        if !self.current_is("colgroup") {
            return Flow::Done;
        }
        self.pop();
        self.mode = Mode::InTable;
        Flow::Again
    }

    fn close_table_section(&mut self, names: &[&str]) -> bool {
        let Some(at) = self.find_in_table_scope(names) else {
            return false;
        };
        self.pop_to(at);
        self.mode = Mode::InTable;
        true
    }

    fn close_row(&mut self) -> bool {
        let Some(at) = self.find_in_table_scope(&["tr"]) else {
            return false;
        };
        self.pop_to(at);
        self.mode = Mode::InTableBody;
        true
    }

    fn close_cell(&mut self, names: &[&str]) -> bool {
        let Some(at) = self.find_in_table_scope(names) else {
            return false;
        };
        self.pop_to(at);
        self.clear_to_marker();
        self.mode = Mode::InRow;
        true
    }

    fn close_template(&mut self) {
        if let Some(at) = self.stack.iter().rposition(|open| open.is("template")) {
            self.pop_to(at);
            self.clear_to_marker();
            self.template_modes.pop();
            self.reset_mode();
        }
    }
}

/// End tags.
impl Parser {
    pub fn end_tag(&mut self, name: &Name) {
        let foreign = self
            .adjusted_current()
            .is_some_and(|open| open.namespace != Namespace::Html);
        if foreign && !self.foreign_end(name) {
            return;
        }
        while self.end_in(self.mode, name) == Flow::Again {}
    }

    /// Returns true if the tag must be handled as HTML.
    fn foreign_end(&mut self, name: &str) -> bool {
        if matches!(name, "br" | "p") {
            self.leave_foreign();
            return true;
        }
        for at in (1..self.stack.len()).rev() {
            let open = self.stack[at];
            if open.namespace == Namespace::Html {
                return !open.is("template") || name == "template";
            }
            let same = self
                .doc
                .element(open.id)
                .is_some_and(|element| element.name.eq_ignore_ascii_case(name));
            if same {
                self.pop_to(at);
                return false;
            }
        }
        false
    }

    fn end_in(&mut self, mode: Mode, name: &str) -> Flow {
        // End tags that imply the missing start tags of the page.
        let page_tag = matches!(name, "head" | "body" | "html" | "br");
        match mode {
            Mode::Initial => {
                self.no_doctype();
                return Flow::Again;
            }
            Mode::BeforeHtml if page_tag => {
                self.implied_html();
                return Flow::Again;
            }
            Mode::BeforeHead if page_tag => {
                self.implied_head();
                return Flow::Again;
            }
            Mode::BeforeHtml => {}
            Mode::BeforeHead | Mode::InHead | Mode::AfterHead if name == "template" => {
                if mode != Mode::BeforeHead {
                    self.close_template();
                }
            }
            Mode::BeforeHead => {}
            Mode::InHead if page_tag => {
                self.close_head();
                if name != "head" {
                    return Flow::Again;
                }
            }
            Mode::InHeadNoscript if matches!(name, "noscript" | "br") => {
                self.close_head_noscript();
                if name == "br" {
                    return Flow::Again;
                }
            }
            Mode::AfterHead if page_tag && name != "head" => {
                self.implied_body();
                return Flow::Again;
            }
            Mode::InHead | Mode::InHeadNoscript | Mode::AfterHead => {}
            Mode::InBody => return self.end_in_body(name),
            Mode::Text => {
                self.script = self
                    .current()
                    .filter(|open| open.is("script"))
                    .map(|open| open.id);
                self.pop();
                self.mode = self.original_mode;
            }
            Mode::InTable => return self.end_in_table(name),
            Mode::InTableText => {}
            Mode::InCaption => match name {
                "caption" => {
                    self.close_caption();
                }
                "table" => {
                    if self.close_caption() {
                        return Flow::Again;
                    }
                }
                "body" | "col" | "colgroup" | "html" | "tbody" | "td" | "tfoot" | "th"
                | "thead" | "tr" => {}
                _ => return self.end_in_body(name),
            },
            Mode::InColumnGroup => match name {
                "colgroup" => {
                    self.leave_column_group();
                }
                "col" => {}
                "template" => self.close_template(),
                _ => return self.leave_column_group(),
            },
            Mode::InTableBody => match name {
                "tbody" | "tfoot" | "thead" => {
                    self.close_table_section(&[name]);
                }
                "table" => {
                    if self.close_table_section(TABLE_SECTIONS) {
                        return Flow::Again;
                    }
                }
                "body" | "caption" | "col" | "colgroup" | "html" | "td" | "th" | "tr" => {}
                _ => return self.end_in_table(name),
            },
            Mode::InRow => match name {
                "tr" => {
                    self.close_row();
                }
                "table" => {
                    if self.close_row() {
                        return Flow::Again;
                    }
                }
                "tbody" | "tfoot" | "thead" => {
                    if self.find_in_table_scope(&[name]).is_some() && self.close_row() {
                        return Flow::Again;
                    }
                }
                "body" | "caption" | "col" | "colgroup" | "html" | "td" | "th" => {}
                _ => return self.end_in_table(name),
            },
            Mode::InCell => match name {
                "td" | "th" => {
                    self.close_cell(&[name]);
                }
                "body" | "caption" | "col" | "colgroup" | "html" => {}
                "table" | "tbody" | "tfoot" | "thead" | "tr" => {
                    if self.find_in_table_scope(&[name]).is_some() && self.close_cell(&["td", "th"])
                    {
                        return Flow::Again;
                    }
                }
                _ => return self.end_in_body(name),
            },
            Mode::InTemplate => {
                if name == "template" {
                    self.close_template();
                }
            }
            Mode::AfterBody if name == "html" => {
                if self.context.is_none() {
                    self.mode = Mode::AfterAfterBody;
                }
            }
            Mode::AfterBody | Mode::AfterAfterBody => {
                self.mode = Mode::InBody;
                return Flow::Again;
            }
            Mode::InFrameset => {
                if name == "frameset" && self.stack.len() > 1 {
                    self.pop();
                    if self.context.is_none() && !self.current_is("frameset") {
                        self.mode = Mode::AfterFrameset;
                    }
                }
            }
            Mode::AfterFrameset => {
                if name == "html" {
                    self.mode = Mode::AfterAfterFrameset;
                }
            }
            Mode::AfterAfterFrameset => {}
        }
        Flow::Done
    }

    fn end_in_table(&mut self, name: &str) -> Flow {
        match name {
            "table" => {
                self.close_table();
            }
            "body" | "caption" | "col" | "colgroup" | "html" | "tbody" | "td" | "tfoot" | "th"
            | "thead" | "tr" => {}
            "template" => self.close_template(),
            _ => {
                self.foster = true;
                let flow = self.end_in_body(name);
                self.foster = false;
                return flow;
            }
        }
        Flow::Done
    }

    fn end_in_body(&mut self, name: &str) -> Flow {
        match name {
            "template" => self.close_template(),
            "body" | "html" => {
                if self.find_in_scope("body").is_some() {
                    self.mode = Mode::AfterBody;
                    if name == "html" {
                        return Flow::Again;
                    }
                }
            }
            // For these, everything inside closes too, whatever it is.
            "address" | "article" | "aside" | "blockquote" | "button" | "center" | "details"
            | "dialog" | "dir" | "div" | "dl" | "fieldset" | "figcaption" | "figure" | "footer"
            | "header" | "hgroup" | "listing" | "main" | "menu" | "nav" | "ol" | "pre"
            | "search" | "section" | "select" | "summary" | "ul" | "dd" | "dt" => {
                if let Some(at) = self.find_in_scope(name) {
                    self.pop_to(at);
                }
            }
            "form" => self.end_form(),
            "p" => {
                if self
                    .in_scope(flag::BUTTON_SCOPE, |open| open.is("p"))
                    .is_none()
                {
                    self.open_implied("p");
                }
                self.close_p();
            }
            "li" => {
                if let Some(at) = self.in_scope(flag::LIST_SCOPE, |open| open.is("li")) {
                    self.pop_to(at);
                }
            }
            name if is_heading(name) => {
                if let Some(at) = self.in_scope(flag::SCOPE, |open| open.is_any(HEADINGS)) {
                    self.pop_to(at);
                }
            }
            "a" | "b" | "big" | "code" | "em" | "font" | "i" | "nobr" | "s" | "small"
            | "strike" | "strong" | "tt" | "u" => self.close_formatting(name),
            "applet" | "marquee" | "object" => {
                if let Some(at) = self.find_in_scope(name) {
                    self.pop_to(at);
                    self.clear_to_marker();
                }
            }
            "br" => {
                self.reconstruct_formatting();
                self.insert_element(Element::new("br", Vec::new()));
                self.pop();
                self.frameset_ok = false;
            }
            _ => self.close_other(name),
        }
        Flow::Done
    }

    fn end_form(&mut self) {
        if self.in_template_contents() {
            if let Some(at) = self.find_in_scope("form") {
                self.pop_to(at);
            }
            return;
        }
        let Some(form) = self.form.take() else {
            return;
        };
        if self.in_scope(flag::SCOPE, |open| open.id == form).is_some() {
            self.close_implied("");
            // Elements inside the form that are still open stay open.
            self.stack.retain(|open| open.id != form);
        }
    }

    /// An end tag without its own rule closes the nearest element with its name, but it
    /// does not reach over block elements.
    pub fn close_other(&mut self, name: &str) {
        for at in (1..self.stack.len()).rev() {
            let open = self.stack[at];
            let same = match open.name {
                _ if open.namespace != Namespace::Html => false,
                "" => self
                    .doc
                    .element(open.id)
                    .is_some_and(|element| &*element.name == name),
                known => known == name,
            };
            if same {
                self.pop_to(at);
                return;
            }
            if open.has(flag::SPECIAL) {
                return;
            }
        }
    }
}
