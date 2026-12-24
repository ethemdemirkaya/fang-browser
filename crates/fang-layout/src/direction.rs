//! Changes of the text before layout: capital letters, and the direction of every letter.

use crate::flow::{Elem, Flow, Kind};
use fang_css::{Bidi, Case, Display, Float, Lang, Style, Styles};
use fang_dom::{Document, NodeData, NodeId};
use fang_text::bidi;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

/// Texts that look different than written, because of `text-transform`.
pub(crate) type Texts = HashMap<(NodeId, Kind), String>;
/// The direction of texts and of boxes in a line.
#[derive(Default)]
pub(crate) struct Levels {
    /// End and level of the parts of a text. A box has a single part. Whatever is missing
    /// here has the direction of its block.
    runs: HashMap<(NodeId, Kind), Vec<(usize, u8)>>,
    /// Elements with anything from right to left inside.
    special: HashSet<NodeId>,
}

/// Applies `text-transform` to all texts of a page.
pub(crate) fn transform(doc: &Document, styles: &Styles) -> Texts {
    let mut texts = Texts::new();
    let mut change = |key, text: &str, style: &Style| {
        let case = style.text().case;
        if case != Case::Unchanged {
            texts.insert(key, change_case(text, case, style.lang));
        }
    };
    for id in doc.ids() {
        if doc.element(id).is_none() {
            continue;
        }
        for (kind, content) in [
            (Kind::Before, styles.before(id)),
            (Kind::After, styles.after(id)),
        ] {
            if let Some((style, text)) = content {
                change((id, kind), text, style);
            }
        }
        let style = styles.get(id);
        if style.text().case == Case::Unchanged {
            continue;
        }
        for child in doc.children(id) {
            if let NodeData::Text(text) = doc.data(child) {
                change((child, Kind::Text), text, style);
            }
        }
    }
    texts
}

fn change_case(text: &str, case: Case, lang: Lang) -> String {
    let turkish = lang.has_dotless_i();
    let upper = |out: &mut String, char: char| match char {
        'i' if turkish => out.push('İ'),
        _ => out.extend(char.to_uppercase()),
    };
    let mut out = String::with_capacity(text.len());
    match case {
        Case::Unchanged => out.push_str(text),
        Case::Upper => text.chars().for_each(|char| upper(&mut out, char)),
        // The library knows the special form of sigma at the end of Greek words.
        Case::Lower if !turkish => out = text.to_lowercase(),
        Case::Lower => {
            for char in text.replace("I\u{307}", "i").chars() {
                match char {
                    'I' => out.push('ı'),
                    'İ' => out.push('i'),
                    _ => out.extend(char.to_lowercase()),
                }
            }
        }
        Case::Capitalize => {
            let mut inside = false;
            for char in text.chars() {
                if inside || !char.is_alphanumeric() {
                    out.push(char);
                } else {
                    upper(&mut out, char);
                }
                // The letters after an apostrophe belong to the same word.
                inside = char.is_alphanumeric() || inside && matches!(char, '\'' | '’');
            }
        }
    }
    out
}

/// A text, a line of it, or a box.
struct Part {
    /// Place in the paragraph.
    range: Range<usize>,
    key: (NodeId, Kind),
    /// Where the line starts in its text.
    start: usize,
}

/// Text of neighbouring inline elements, which decide together about the direction.
struct Paragraph {
    /// Of the block around it. `None` lets the first letter decide.
    rtl: Option<bool>,
    text: String,
    parts: Vec<Part>,
    /// Marks of the elements that are open, and those that close them again.
    open: Vec<(&'static str, &'static str)>,
}

impl Paragraph {
    fn new(style: &Style) -> Self {
        Self {
            rtl: (style.bidi != Bidi::Plaintext).then_some(style.rtl),
            text: String::new(),
            parts: Vec::new(),
            open: Vec::new(),
        }
    }

    fn add(&mut self, key: (NodeId, Kind), start: usize, text: &str) {
        let from = self.text.len();
        self.text.push_str(text);
        self.parts.push(Part {
            range: from..self.text.len(),
            key,
            start,
        });
    }

    fn finish(&mut self, levels: &mut Levels) {
        // Most paragraphs go from left to right, even on pages that quote other scripts.
        let found = if self.rtl == Some(false) && !bidi::has_rtl(&self.text) {
            self.parts.clear();
            Vec::new()
        } else {
            bidi::levels(&self.text, self.rtl)
        };
        for part in self.parts.drain(..) {
            let runs = levels.runs.entry(part.key).or_default();
            let mut end = part.start;
            if runs.last().map_or(0, |last| last.0) < end {
                // Lines before this one were left out.
                runs.push((end, 0));
            }
            for run in found[part.range].chunk_by(|a, b| a == b) {
                end += run.len();
                match runs.last_mut() {
                    Some(last) if last.1 == run[0] => last.0 = end,
                    _ => runs.push((end, run[0])),
                }
            }
        }
        self.text.clear();
        self.text.extend(self.open.iter().map(|marks| marks.0));
    }
}

/// The characters that have the same effect as the style of an inline element.
fn marks(style: &Style) -> Option<(&'static str, &'static str)> {
    let rtl = style.rtl;
    let pick = |left, right| if rtl { right } else { left };
    Some(match style.bidi {
        Bidi::Normal => return None,
        Bidi::Embed => (pick("\u{202a}", "\u{202b}"), "\u{202c}"),
        Bidi::Override => (pick("\u{202d}", "\u{202e}"), "\u{202c}"),
        Bidi::Isolate => (pick("\u{2066}", "\u{2067}"), "\u{2069}"),
        Bidi::IsolateOverride => (
            pick("\u{2068}\u{202d}", "\u{2068}\u{202e}"),
            "\u{202c}\u{2069}",
        ),
        Bidi::Plaintext => ("\u{2068}", "\u{2069}"),
    })
}

impl<'a> Flow<'a> {
    /// Finds the direction of all texts, if the page has any from right to left.
    pub fn find_levels(&self, roots: &[Elem<'a>]) -> Option<Levels> {
        let doc = self.doc;
        let needed = |id| match doc.data(id) {
            NodeData::Text(text) => bidi::has_rtl(text),
            NodeData::Element(_) => {
                let style = self.styles.get(id);
                let generated = [self.styles.before(id), self.styles.after(id)];
                style.rtl
                    || style.bidi == Bidi::Override
                    || self.alt(self.elem(id)).is_some_and(bidi::has_rtl)
                    || generated
                        .iter()
                        .flatten()
                        .any(|(_, text)| bidi::has_rtl(text))
            }
            _ => false,
        };
        // With everything around them, so that the other blocks can be skipped.
        let mut special = HashSet::new();
        for id in doc.ids().filter(|id| needed(*id)) {
            let mut around = Some(id);
            while let Some(id) = around.filter(|id| special.insert(*id)) {
                around = doc.parent(id);
            }
        }
        if special.is_empty() {
            return None;
        }
        let mut levels = Levels {
            special,
            ..Levels::default()
        };
        for root in roots {
            self.block_levels(*root, &mut levels);
        }
        Some(levels)
    }

    fn block_levels(&self, elem: Elem<'a>, levels: &mut Levels) {
        if !levels.special.contains(&elem.id) {
            return;
        }
        let mut paragraph = Paragraph::new(elem.line_style());
        self.inline_levels(elem, &mut paragraph, levels);
        paragraph.finish(levels);
    }

    fn inline_levels(&self, elem: Elem<'a>, paragraph: &mut Paragraph, levels: &mut Levels) {
        let own = self.alt(elem).map(|alt| (alt, elem.style));
        if let Some((text, style)) = own.or(elem.text) {
            let key = (elem.id, elem.kind);
            if !style.white_space.keeps_lines() {
                // Here, the end of a line is only a space.
                return paragraph.add(key, 0, &text.replace('\n', " "));
            }
            let mut start = 0;
            for line in text.split_inclusive('\n') {
                if start > 0 {
                    paragraph.finish(levels);
                }
                paragraph.add(key, start, line);
                start += line.len();
            }
            return;
        }
        for kid in self.kids(elem) {
            let style = kid.style;
            if kid.is_text() {
                self.inline_levels(kid, paragraph, levels);
            } else if style.is_absolute() || style.float != Float::None {
                self.block_levels(kid, levels);
            } else if kid.name == "br" {
                paragraph.finish(levels);
            } else if self.picture(kid).is_some()
                || style.display.is_inline() && style.display != Display::Inline
            {
                // Counts like a symbol.
                paragraph.add((kid.id, kid.kind), 0, "\u{fffc}");
                self.block_levels(kid, levels);
            } else if style.display == Display::Inline {
                let marks = marks(style);
                if let Some(marks) = marks {
                    paragraph.text.push_str(marks.0);
                    paragraph.open.push(marks);
                }
                self.inline_levels(kid, paragraph, levels);
                if let Some(marks) = marks {
                    paragraph.open.pop();
                    paragraph.text.push_str(marks.1);
                }
            } else {
                paragraph.finish(levels);
                self.block_levels(kid, levels);
            }
        }
    }

    /// Remembers where the letters of a text are, for [`Flow::level_at`].
    pub fn enter_text(&mut self, elem: Elem<'a>, text: &'a str) {
        if let Some(levels) = &self.levels {
            let runs = levels.runs.get(&(elem.id, elem.kind));
            self.current = (text, runs.cloned().unwrap_or_default());
        }
    }

    /// The level at the beginning of `part`, which must be a part of the entered text, and
    /// how many bytes of it have the same level.
    pub fn level_at(&self, part: &str) -> (u8, usize) {
        if self.levels.is_none() {
            return (0, part.len());
        }
        let (text, runs) = &self.current;
        let at = (part.as_ptr() as usize).saturating_sub(text.as_ptr() as usize);
        let next = runs.partition_point(|run| run.0 <= at);
        match runs.get(next) {
            Some((end, level)) => (*level, part.floor_char_boundary(end - at).max(1)),
            None => (self.base_level(), part.len()),
        }
    }

    /// The level of a box in a line.
    pub fn level_of(&self, elem: Elem<'a>) -> u8 {
        let runs = self
            .levels
            .as_ref()
            .and_then(|levels| levels.runs.get(&(elem.id, elem.kind)));
        runs.and_then(|runs| runs.first())
            .map_or(self.base_level(), |run| run.1)
    }

    pub fn base_level(&self) -> u8 {
        u8::from(self.cx.block.rtl && self.levels.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_only_what_is_special() {
        let key = (Document::new().root(), Kind::Text);
        let mut levels = Levels::default();
        let mut paragraph = Paragraph::new(&Style::initial());
        for (start, line) in [(0, "abc\n"), (4, "a אב"), (10, "d\n")] {
            paragraph.add(key, start, line);
            paragraph.finish(&mut levels);
        }
        assert_eq!(levels.runs[&key], [(6, 0), (10, 1)]);
        paragraph.rtl = Some(true);
        paragraph.add(key, 12, "x");
        paragraph.finish(&mut levels);
        assert_eq!(levels.runs[&key], [(6, 0), (10, 1), (12, 0), (13, 2)]);
    }

    #[test]
    fn changes_letters_by_language() {
        let (tr, en) = (Lang::parse("tr"), Lang::NONE);
        assert_eq!(change_case("istanbul ısı", Case::Upper, tr), "İSTANBUL ISI");
        assert_eq!(change_case("istanbul", Case::Upper, en), "ISTANBUL");
        assert_eq!(
            change_case("IĞDIR İZMİR I\u{307}", Case::Lower, tr),
            "ığdır izmir i"
        );
        assert_eq!(change_case("TITLE ΟΔΟΣ", Case::Lower, en), "title οδος");
        assert_eq!(change_case("straße", Case::Upper, en), "STRASSE");
        assert_eq!(
            change_case("ince memed'in x-y “ışık”", Case::Capitalize, tr),
            "İnce Memed'in X-Y “Işık”"
        );
    }
}
