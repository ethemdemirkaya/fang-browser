//! Tree construction: decides where each token goes in the document.
//!
//! This file holds the parser state and the common operations. `rules` has one function
//! for each kind of token with the insertion modes inside, `formatting` handles
//! misnested tags like `<b><p></b>`, and `tables` holds fixed lists.

mod formatting;
mod rules;
mod tables;
#[cfg(test)]
mod tests;

use crate::{State, Tag, Token, Tokenizer};
use fang_dom::{Document, Element, Name, Namespace, NodeData, NodeId, QuirksMode};
use formatting::Entry;
use tables::flag;

/// Deepest element in a parsed page. The standard has no limit, but later stages use
/// recursion, and browsers have a limit too (512 in Chromium).
pub const MAX_DEPTH: usize = 256;
/// Repeated `<html>` and `<body>` tags add attributes only up to this number, because
/// each new one is compared with all others.
const MAX_MERGED_ATTRS: usize = 256;
/// Parsing stops when the document has less room than this. One token can create at most
/// a few hundred nodes, because the list of formatting elements is limited.
const RESERVED_NODES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Initial,
    BeforeHtml,
    BeforeHead,
    InHead,
    InHeadNoscript,
    AfterHead,
    InBody,
    Text,
    InTable,
    InTableText,
    InCaption,
    InColumnGroup,
    InTableBody,
    InRow,
    InCell,
    InTemplate,
    AfterBody,
    InFrameset,
    AfterFrameset,
    AfterAfterBody,
    AfterAfterFrameset,
}

/// What to do after a rule was applied to a token.
#[derive(PartialEq, Eq)]
enum Flow {
    Done,
    /// The insertion mode changed and the same token must be handled again.
    Again,
}

/// An entry of the stack of open elements.
#[derive(Debug, Clone, Copy)]
struct Open {
    id: NodeId,
    /// Empty for uncommon names, which no rule mentions.
    name: &'static str,
    namespace: Namespace,
    /// Distance from the root, or a bit more after misnested tags were moved.
    depth: usize,
    flags: u16,
}

impl Open {
    /// Whether this is the HTML element `name`.
    fn is(&self, name: &str) -> bool {
        self.namespace == Namespace::Html && self.name == name
    }

    fn is_any(&self, names: &[&str]) -> bool {
        self.namespace == Namespace::Html && names.contains(&self.name)
    }

    fn has(&self, flags: u16) -> bool {
        self.flags & flags != 0
    }
}

/// Where to insert a node: in `parent`, before `before` or at the end.
#[derive(Clone, Copy)]
struct Place {
    parent: NodeId,
    before: Option<NodeId>,
}

struct Parser<'a> {
    doc: Document,
    tokens: Tokenizer<'a>,
    mode: Mode,
    /// Mode to return to after `Text` and `InTableText`.
    original_mode: Mode,
    template_modes: Vec<Mode>,
    /// The first entry is always `<html>` once it exists, and it is never removed.
    stack: Vec<Open>,
    formatting: Vec<Entry>,
    /// Bytes that copies of formatting elements may still use.
    copy_budget: usize,
    head: Option<NodeId>,
    form: Option<NodeId>,
    /// Element whose inner HTML is parsed, if this is not a whole page.
    context: Option<Open>,
    table_text: String,
    /// Content for a table that is not allowed there goes in front of the table.
    foster: bool,
    frameset_ok: bool,
    /// The next token may start with a line feed that does not count.
    skip_line_feed: bool,
    scripting: bool,
}

/// Parses a whole page. Always produces `html`, `head` and `body` or `frameset`.
/// `<noscript>` content is used, because Fang does not run scripts yet.
pub fn parse(input: &str) -> Document {
    parse_with_scripting(input, false)
}

/// With `scripting`, the content of `<noscript>` is only text.
pub fn parse_with_scripting(input: &str, scripting: bool) -> Document {
    let mut parser = Parser::new(Document::new(), input, scripting);
    parser.run();
    parser.doc.shrink_to_fit();
    parser.doc
}

/// Parses `input` as the inner HTML of `context`, which is an element of `doc` and is not
/// changed. Returns a detached fragment with the new nodes.
pub fn parse_fragment(doc: &mut Document, context: NodeId, input: &str, scripting: bool) -> NodeId {
    let mut parser = Parser::new(std::mem::take(doc), input, scripting);
    let fragment = parser.fragment(context);
    *doc = parser.doc;
    fragment
}

fn known_name(name: &str) -> &'static str {
    Name::from(name).as_static().unwrap_or("")
}

impl<'a> Parser<'a> {
    fn new(doc: Document, input: &'a str, scripting: bool) -> Self {
        Self {
            doc,
            tokens: Tokenizer::new(input),
            mode: Mode::Initial,
            original_mode: Mode::Initial,
            template_modes: Vec::new(),
            stack: Vec::new(),
            formatting: Vec::new(),
            // Plenty for real pages. Without it, "<b>" tags followed by many paragraphs
            // could turn each input byte into kilobytes of nodes.
            copy_budget: (1 << 20) + 8 * input.len(),
            head: None,
            form: None,
            context: None,
            table_text: String::new(),
            foster: false,
            frameset_ok: true,
            skip_line_feed: false,
            scripting,
        }
    }

    fn run(&mut self) {
        while self.doc.room() > RESERVED_NODES {
            let foreign = self
                .adjusted_current()
                .is_some_and(|open| open.namespace != Namespace::Html);
            self.tokens.set_foreign(foreign);
            let Some(token) = self.tokens.next() else {
                break;
            };
            self.token(token);
        }
        self.finish();
    }

    fn fragment(&mut self, context: NodeId) -> NodeId {
        let fragment = self.doc.create_fragment();
        let Some(element) = self.doc.element(context) else {
            return fragment;
        };
        let depth = std::iter::successors(Some(context), |id| self.doc.parent(*id)).count();
        let open = Open {
            id: context,
            name: known_name(&element.name),
            namespace: element.namespace,
            depth,
            flags: tables::flags(element),
        };
        self.context = Some(open);
        if open.namespace == Namespace::Html {
            self.tokens.set_state(match open.name {
                "title" | "textarea" => State::Rcdata,
                "style" | "xmp" | "iframe" | "noembed" | "noframes" => State::Rawtext,
                "script" => State::ScriptData,
                "noscript" if self.scripting => State::Rawtext,
                "plaintext" => State::Plaintext,
                _ => State::Data,
            });
            if open.name == "template" {
                self.template_modes.push(Mode::InTemplate);
            }
        }
        self.form = std::iter::successors(Some(context), |id| self.doc.parent(*id)).find(|id| {
            self.doc
                .element(*id)
                .is_some_and(|e| e.namespace == Namespace::Html && &*e.name == "form")
        });
        let html = self.doc.create_element(Element::new("html", Vec::new()));
        self.push(html, depth);
        self.reset_mode();
        self.run();
        self.doc.move_children(html, fragment);
        self.doc.remove(html);
        fragment
    }

    fn token(&mut self, token: Token) {
        let skip_line_feed = std::mem::take(&mut self.skip_line_feed);
        if !matches!(token, Token::Text(_)) && self.mode == Mode::InTableText {
            self.flush_table_text();
        }
        match token {
            Token::Text(text) => {
                let text = match text.strip_prefix('\n') {
                    Some(rest) if skip_line_feed => rest,
                    _ => &text,
                };
                self.text(text);
            }
            Token::Start(tag) => self.start_tag(tag),
            Token::End(name) => self.end_tag(&name),
            Token::Comment(text) => {
                let node = self.doc.create(NodeData::Comment(text));
                self.insert(self.comment_place(), node);
            }
            Token::ProcessingInstruction { target, data } => {
                let node = self.doc.create_instruction(&target, data);
                self.insert(self.comment_place(), node);
            }
            Token::Doctype(token) => {
                if self.mode == Mode::Initial {
                    self.doctype(token);
                }
            }
        }
    }

    fn current(&self) -> Option<&Open> {
        self.stack.last()
    }

    fn current_is(&self, name: &str) -> bool {
        self.current().is_some_and(|open| open.is(name))
    }

    /// In a fragment, the outermost level behaves like the context element.
    fn adjusted_current(&self) -> Option<&Open> {
        match &self.context {
            Some(context) if self.stack.len() == 1 => Some(context),
            _ => self.stack.last(),
        }
    }

    fn position(&self, id: NodeId) -> Option<usize> {
        self.stack.iter().rposition(|open| open.id == id)
    }

    /// Finds an open element, unless an element with one of the `stop` flags comes first.
    fn in_scope(&self, stop: u16, wanted: impl Fn(&Open) -> bool) -> Option<usize> {
        for (at, open) in self.stack.iter().enumerate().rev() {
            if wanted(open) {
                return Some(at);
            }
            if open.has(stop) {
                break;
            }
        }
        None
    }

    fn find_in_scope(&self, name: &str) -> Option<usize> {
        self.in_scope(flag::SCOPE, |open| open.is(name))
    }

    fn find_in_table_scope(&self, names: &[&str]) -> Option<usize> {
        self.in_scope(flag::TABLE_SCOPE, |open| open.is_any(names))
    }

    /// Closes the open element at `at` and everything inside it, but never `<html>`.
    fn pop_to(&mut self, at: usize) {
        self.stack.truncate(at.max(1));
    }

    fn pop(&mut self) {
        self.pop_to(self.stack.len().saturating_sub(1));
    }

    fn pop_while(&mut self, condition: impl Fn(&Open) -> bool) {
        while self.stack.len() > 1 && self.current().is_some_and(&condition) {
            self.stack.pop();
        }
    }

    fn close_implied(&mut self, except: &str) {
        self.pop_while(|open| open.has(flag::IMPLIED_END) && !open.is(except));
    }

    /// Closes a `<p>` that cannot contain the element that comes next.
    fn close_p(&mut self) {
        if let Some(at) = self.in_scope(flag::BUTTON_SCOPE, |open| open.is("p")) {
            self.pop_to(at);
        }
    }

    fn in_template(&self) -> bool {
        self.stack.iter().any(|open| open.is("template"))
    }

    /// Forms in a template are independent of forms in the page.
    fn in_template_contents(&self) -> bool {
        self.in_template() || self.context.is_some_and(|open| open.is("template"))
    }

    /// Finds the place for a new node in the open element at `target`.
    fn place_in(&self, target: usize) -> Place {
        let mut open = &self.stack[target];
        let mut before = None;
        if self.foster && open.has(flag::FOSTER) {
            let outer = self
                .stack
                .iter()
                .rposition(|open| open.is_any(&["table", "template"]));
            open = &self.stack[outer.unwrap_or(0)];
            if open.is("table") {
                if let Some(parent) = self.doc.parent(open.id) {
                    before = Some(open.id);
                    return Place { parent, before };
                }
                open = &self.stack[outer.unwrap_or(1).max(1) - 1];
            }
        }
        let parent = self.doc.template_contents(open.id).unwrap_or(open.id);
        Place { parent, before }
    }

    fn place(&self) -> Place {
        match self.stack.len() {
            0 => Place {
                parent: self.doc.root(),
                before: None,
            },
            len => self.place_in(len - 1),
        }
    }

    fn comment_place(&self) -> Place {
        let foreign = self
            .current()
            .is_some_and(|open| open.namespace != Namespace::Html);
        let parent = match self.mode {
            _ if foreign => return self.place(),
            Mode::AfterAfterBody | Mode::AfterAfterFrameset => self.doc.root(),
            Mode::AfterBody => self.stack[0].id,
            _ => return self.place(),
        };
        Place {
            parent,
            before: None,
        }
    }

    fn insert(&mut self, place: Place, node: NodeId) {
        match place.before {
            None => self.doc.append(place.parent, node),
            Some(_) => {
                let result = self.doc.insert_before(place.parent, node, place.before);
                debug_assert_eq!(result, Ok(()));
            }
        }
    }

    fn insert_text(&mut self, text: &str) {
        let place = self.place();
        let previous = match place.before {
            Some(next) => self.doc.prev_sibling(next),
            None => self.doc.last_child(place.parent),
        };
        if let Some(previous) = previous
            && let NodeData::Text(old) = self.doc.data_mut(previous)
        {
            old.push_str(text);
            return;
        }
        let node = self.doc.create(NodeData::Text(text.into()));
        self.insert(place, node);
    }

    fn push(&mut self, id: NodeId, depth: usize) {
        if let Some(element) = self.doc.element(id) {
            self.stack.push(Open {
                id,
                name: known_name(&element.name),
                namespace: element.namespace,
                depth,
                flags: tables::flags(element),
            });
        }
    }

    fn insert_element(&mut self, element: Element) -> NodeId {
        // Close the innermost elements when the tree gets too deep. The new element then
        // becomes a sibling, and its own content and end tag still work.
        self.pop_while(|open| open.depth >= MAX_DEPTH);
        let depth = self.current().map_or(1, |open| open.depth + 1);
        let place = self.place();
        let id = self.doc.create_element(element);
        self.insert(place, id);
        self.push(id, depth);
        id
    }

    /// Inserts the HTML element for a start tag and leaves it open.
    fn open(&mut self, tag: &mut Tag) -> NodeId {
        self.insert_element(Element::new(&tag.name, std::mem::take(&mut tag.attrs)))
    }

    /// Inserts an HTML element that has no start tag in the page.
    fn open_implied(&mut self, name: &str) -> NodeId {
        self.insert_element(Element::new(name, Vec::new()))
    }

    /// Inserts an element that never has content.
    fn insert_void(&mut self, tag: &mut Tag) {
        self.open(tag);
        self.pop();
    }

    fn open_foreign(&mut self, tag: &mut Tag, namespace: Namespace) {
        let mut attrs = std::mem::take(&mut tag.attrs);
        tables::adjust_attributes(namespace, &mut attrs);
        let name = match namespace {
            Namespace::Svg => tables::svg_tag(&tag.name),
            _ => &tag.name,
        };
        let mut element = Element::new(name, attrs);
        element.namespace = namespace;
        self.insert_element(element);
        if tag.self_closing {
            self.pop();
        }
    }

    /// Inserts an element whose content is only text.
    fn open_raw(&mut self, tag: &mut Tag, state: State) {
        self.open(tag);
        self.tokens.set_state(state);
        self.original_mode = self.mode;
        self.mode = Mode::Text;
    }

    /// Adds attributes from a repeated `<html>` or `<body>` tag.
    fn merge(&mut self, id: NodeId, tag: &mut Tag) {
        let NodeData::Element(element) = self.doc.data_mut(id) else {
            return;
        };
        let mut attrs = std::mem::take(&mut element.attrs).into_vec();
        for (name, value) in std::mem::take(&mut tag.attrs) {
            if attrs.len() < MAX_MERGED_ATTRS && attrs.iter().all(|(old, _)| *old != name) {
                attrs.push((name, value));
            }
        }
        element.attrs = attrs.into();
    }

    /// Chooses the insertion mode from the open elements, after some were closed.
    fn reset_mode(&mut self) {
        for (at, open) in self.stack.iter().enumerate().rev() {
            let last = at == 0;
            let open = match &self.context {
                Some(context) if last => context,
                _ => open,
            };
            let name = if open.namespace == Namespace::Html {
                open.name
            } else {
                ""
            };
            self.mode = match name {
                "td" | "th" if !last => Mode::InCell,
                "tr" => Mode::InRow,
                "tbody" | "thead" | "tfoot" => Mode::InTableBody,
                "caption" => Mode::InCaption,
                "colgroup" => Mode::InColumnGroup,
                "table" => Mode::InTable,
                "template" => self.template_modes.last().copied().unwrap_or(Mode::InBody),
                "head" if !last => Mode::InHead,
                "body" => Mode::InBody,
                "frameset" => Mode::InFrameset,
                "html" if self.head.is_none() => Mode::BeforeHead,
                "html" => Mode::AfterHead,
                _ if last => Mode::InBody,
                _ => continue,
            };
            return;
        }
    }

    fn doctype(&mut self, token: crate::DoctypeToken) {
        let name = token.name.unwrap_or_default();
        let (public, system) = (token.public_id.as_deref(), token.system_id.as_deref());
        self.doc.quirks = if token.force_quirks {
            QuirksMode::Quirks
        } else {
            tables::quirks_mode(&name, public, system)
        };
        let node = self.doc.create_doctype(fang_dom::Doctype {
            name: name.into(),
            public_id: token.public_id.unwrap_or_default().into(),
            system_id: token.system_id.unwrap_or_default().into(),
        });
        self.insert(self.place(), node);
        self.mode = Mode::BeforeHtml;
    }
}
