//! Turns text into glyphs. Words are shaped one by one, which is enough for all scripts
//! that have spaces, and lets the widths of words be remembered.

use crate::Font;
use crate::face::Face;
use crate::installed::Installed;
use crate::stack::Stack;
use crate::web::WebFonts;
use fang_css::Lang;
use harfrust::{Buffer, Direction, Language, Script, ShapeOptions, ShaperFont, shape, unicode};
use icu_properties::CodePointSetData;
use icu_properties::props::{EmojiPresentation, GraphemeExtend};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

/// Longer words are shaped in parts, so that hostile pages cannot make a single one that
/// takes a long time.
const MAX_WORD: usize = 256;
/// Pages use a few different styles, so there are rarely more than ten.
const MAX_STACKS: usize = 64;
/// Long articles have about ten thousand different words.
const WIDTHS: usize = 4096;
/// Words with the same place, the newest one first.
type Known = [(u32, f32); 4];

/// Lengths are in em.
pub(crate) struct Glyph {
    pub id: u32,
    /// Position in the word of the text that this glyph belongs to.
    pub cluster: usize,
    pub advance: f32,
    pub dx: f32,
    pub dy: f32,
}

/// Neighbouring glyphs from the same font.
pub(crate) struct Run {
    pub face: Rc<Face>,
    pub glyphs: Range<usize>,
}

/// A shaped word. Glyphs are in the order in which they appear, from left to right.
#[derive(Default)]
pub(crate) struct Shaped {
    pub runs: Vec<Run>,
    pub glyphs: Vec<Glyph>,
}

/// Part of a word with the same script and font.
struct Section {
    range: Range<usize>,
    face: Rc<Face>,
    script: Script,
}

pub(crate) struct Shaper {
    pub installed: Installed,
    stacks: Vec<Stack>,
    /// Hash and width in em of words that were measured before.
    widths: Box<[Known; WIDTHS]>,
    pub shaped: Shaped,
    buffer: Buffer,
}

/// The fonts of the page that is being measured or drawn.
type Web<'a> = Option<&'a Arc<WebFonts>>;

impl Shaper {
    pub fn new() -> Self {
        Self {
            installed: Installed::new(),
            stacks: Vec::new(),
            widths: Box::new([Known::default(); WIDTHS]),
            shaped: Shaped::default(),
            buffer: Buffer::new(),
        }
    }

    fn stack(&mut self, font: Font, web: Web) -> usize {
        if let Some(at) = self.stacks.iter().position(|stack| stack.is(font, web)) {
            self.stacks[at].refresh(web);
            return at;
        }
        self.stacks.retain(|stack| !stack.is_dead());
        if self.stacks.len() >= MAX_STACKS {
            self.stacks.clear();
        }
        self.installed.clean();
        self.stacks.push(Stack::new(font, web));
        self.stacks.len() - 1
    }

    /// See [`crate::Fonts::release`]. Known widths stay.
    pub fn release(&mut self) {
        if self.installed.has_many_faces() {
            self.shaped = Shaped::default();
            self.stacks.iter_mut().for_each(Stack::release);
            self.installed.close();
        }
    }

    /// Ascent, descent and line gap in em.
    pub fn line(&mut self, font: Font, web: Web) -> (f32, f32, f32) {
        let stack = self.stack(font, web);
        self.stacks[stack].line(web.map(|web| &**web), &mut self.installed)
    }

    pub fn width(&mut self, font: Font, text: &str, web: Web) -> f32 {
        let stack = self.stack(font, web);
        let mut width = 0.0;
        let mut rest = text;
        while let Some(word) = next_word(&mut rest, false) {
            width += self.word_width(font, stack, word, web);
        }
        width * font.size
    }

    /// Width of one word in em.
    pub fn word_width(&mut self, font: Font, stack: usize, word: &str, web: Web) -> f32 {
        if font.letter_spacing != 0 {
            self.shape(font, stack, word, web);
            return self.shaped.width() + font.word_space(word);
        }
        let kind = u32::from(font.lang.number()) << 1 | u32::from(font.rtl);
        let hash = hash(self.stacks[stack].id, kind, word);
        let (at, tag) = (hash as usize % WIDTHS, (hash >> 32) as u32 | 1);
        let known = self.widths[at].iter().find(|known| known.0 == tag);
        let width = match known {
            Some((_, width)) => *width,
            None => {
                self.shape(font, stack, word, web);
                let width = self.shaped.width();
                let known = &mut self.widths[at];
                known.rotate_right(1);
                known[0] = (tag, width);
                width
            }
        };
        width + font.word_space(word)
    }

    /// Shapes one word into `self.shaped`.
    pub fn shape(&mut self, font: Font, stack: usize, word: &str, web: Web) {
        self.shaped.runs.clear();
        self.shaped.glyphs.clear();
        let sections = self.sections(font, stack, word, web);
        let mut in_order = sections.iter();
        let mut reversed = sections.iter().rev();
        let next: &mut dyn Iterator<Item = &Section> = if font.rtl {
            &mut reversed
        } else {
            &mut in_order
        };
        for section in next {
            self.shape_section(font, word, section);
        }
        if font.letter_spacing != 0 {
            self.space_letters(font, word);
        }
    }

    /// Finds the font for every letter.
    fn sections(&mut self, font: Font, stack: usize, word: &str, web: Web) -> Vec<Section> {
        let mut sections: Vec<Section> = Vec::new();
        let mut lang = font.lang;
        if lang == Lang::NONE && word.contains(|c| matches!(c, '\u{3041}'..='\u{30ff}')) {
            lang = Lang::JAPANESE;
        }
        let web = web.map(|web| &**web);
        let stack = &mut self.stacks[stack];
        let mut start = 0;
        while let Some(length) = cluster(&word[start..]) {
            let text = &word[start..start + length];
            let base = text.chars().next().unwrap_or(' ');
            let script = unicode::script(base.into());
            let emoji = is_emoji(base, text);
            let end = start + length;
            let common = matches!(script, Script::COMMON | Script::INHERITED);
            // Most letters are like the one before.
            let chosen = sections.last().filter(|last| {
                base.is_ascii_alphanumeric() && last.script == Script::LATIN && length == 1
            });
            let face = match chosen {
                Some(last) if last.face.glyph(base).is_some() => Some(last.face.clone()),
                _ => stack.choose(text, emoji, script, lang, web, &mut self.installed),
            };
            let Some(face) = face else {
                return sections;
            };
            match sections.last_mut() {
                Some(last)
                    if Rc::ptr_eq(&last.face, &face)
                        && (common || last.script == Script::COMMON || last.script == script) =>
                {
                    last.range.end = end;
                    if !common {
                        last.script = script;
                    }
                }
                _ => sections.push(Section {
                    range: start..end,
                    face,
                    script: if common { Script::COMMON } else { script },
                }),
            }
            start = end;
        }
        sections
    }

    fn shape_section(&mut self, font: Font, word: &str, section: &Section) {
        // Arabic is never written from left to right, whatever the style says.
        let rtl = font.rtl || is_rtl_script(section.script);
        let ligatures = font.letter_spacing == 0;
        let face = &section.face;
        let plan = face.plan((Some(section.script), rtl, font.lang, ligatures));
        let buffer = &mut self.buffer;
        buffer.reset();
        buffer.push_str(&word[section.range.clone()]);
        buffer.set_direction(if rtl {
            Direction::RightToLeft
        } else {
            Direction::LeftToRight
        });
        buffer.set_script(Some(section.script));
        buffer.set_language(Language::new(font.lang.tag()));
        let shaper = ShaperFont::new(&face.font);
        let options = ShapeOptions::new().plan(Some(&plan));
        if shape(&shaper, buffer, options).is_err() {
            return;
        }
        let em = f32::from(face.font.units_per_em());
        // Hostile fonts can have any number here.
        let length = |units: i32| (units as f32 / em).clamp(-100.0, 100.0);
        let from = self.shaped.glyphs.len();
        let glyphs = buffer.glyph_infos().iter().zip(buffer.glyph_positions());
        self.shaped.glyphs.extend(glyphs.map(|(info, place)| Glyph {
            id: info.glyph_id,
            cluster: section.range.start + info.cluster as usize,
            advance: length(place.x_advance).max(0.0),
            dx: length(place.x_offset),
            dy: length(place.y_offset),
        }));
        self.shaped.runs.push(Run {
            face: face.clone(),
            glyphs: from..self.shaped.glyphs.len(),
        });
    }

    /// Adds `letter-spacing` after every letter.
    fn space_letters(&mut self, font: Font, word: &str) {
        let spacing = f32::from(font.letter_spacing) / 64.0 / font.size.max(1.0);
        let glyphs = &mut self.shaped.glyphs;
        for at in 0..glyphs.len() {
            let cluster = glyphs[at].cluster;
            let char = word.get(cluster..).and_then(|rest| rest.chars().next());
            // Joined letters would fall apart.
            let joined = char.is_none_or(|char| {
                is_invisible(char) || is_joined_script(unicode::script(char.into()))
            });
            if !joined
                && glyphs
                    .get(at + 1)
                    .is_none_or(|next| next.cluster != cluster)
            {
                glyphs[at].advance += spacing;
            }
        }
    }

    /// End in `text` and width of all parts that must not be cut, in the order of the text.
    pub fn clusters(&mut self, font: Font, text: &str, web: Web) -> Vec<(usize, f32)> {
        let stack = self.stack(font, web);
        let mut clusters: Vec<(usize, f32)> = Vec::new();
        let mut rest = text;
        let mut start = 0;
        while let Some(word) = next_word(&mut rest, false) {
            self.shape(font, stack, word, web);
            let first = clusters.len();
            for glyph in &self.shaped.glyphs {
                match clusters[first..].last_mut() {
                    Some((at, width)) if *at == start + glyph.cluster => *width += glyph.advance,
                    _ => clusters.push((start + glyph.cluster, glyph.advance)),
                }
            }
            clusters[first..].sort_by_key(|(at, _)| *at);
            if let Some((_, width)) = clusters.last_mut() {
                *width += font.word_space(word);
            }
            start += word.len();
        }
        // Until now, these were the places where the parts begin.
        for at in 0..clusters.len() {
            clusters[at].0 = clusters.get(at + 1).map_or(text.len(), |next| next.0);
            clusters[at].1 *= font.size;
        }
        clusters
    }

    /// Prepares drawing with a font.
    pub fn style(&mut self, font: Font, web: Web) -> usize {
        self.stack(font, web)
    }
}

impl Shaped {
    fn width(&self) -> f32 {
        self.glyphs.iter().map(|glyph| glyph.advance).sum()
    }
}

/// Much faster than the hashes of the standard library. A page that makes collisions only
/// spoils its own text.
fn hash(stack: u32, kind: u32, word: &str) -> u64 {
    let mix = |hash: u64, part: u64| {
        let product = u128::from(hash ^ part) * 0x9e37_79b9_7f4a_7c15;
        product as u64 ^ (product >> 64) as u64
    };
    let start = u64::from(stack) << 32 | u64::from(kind);
    let (parts, rest) = word.as_bytes().as_chunks();
    let hash = parts
        .iter()
        .fold(mix(start, word.len() as u64), |hash, part| {
            mix(hash, u64::from_le_bytes(*part))
        });
    let mut last = [0; 8];
    last[..rest.len()].copy_from_slice(rest);
    mix(hash, u64::from_le_bytes(last))
}

/// Takes a word or a single space from one end of the text.
pub(crate) fn next_word<'t>(rest: &mut &'t str, from_end: bool) -> Option<&'t str> {
    let text = *rest;
    let is_space = |char| matches!(char, ' ' | '\u{a0}');
    let (first, last) = (text.chars().next()?, text.chars().next_back()?);
    if from_end {
        let start = if is_space(last) {
            text.len() - last.len_utf8()
        } else {
            let start = text
                .char_indices()
                .rev()
                .find(|(_, char)| is_space(*char))
                .map_or(0, |(at, char)| at + char.len_utf8());
            if text.len() - start > MAX_WORD {
                boundary(text, text.len() - MAX_WORD).max(start)
            } else {
                start
            }
        };
        *rest = &text[..start];
        return Some(&text[start..]);
    }
    let end = if is_space(first) {
        first.len_utf8()
    } else {
        // Nothing beyond the longest word matters.
        let end = text
            .char_indices()
            .take(MAX_WORD + 1)
            .find(|(_, char)| is_space(*char))
            .map_or(text.len(), |(at, _)| at);
        if end > MAX_WORD {
            boundary(text, MAX_WORD)
        } else {
            end
        }
    };
    *rest = &text[end..];
    Some(&text[..end])
}

/// A place near `at` that does not separate a letter from its marks, if there is one.
fn boundary(text: &str, at: usize) -> usize {
    let mut at = text.floor_char_boundary(at).max(1);
    while !text.is_char_boundary(at) {
        at += 1;
    }
    let good = |at: usize| {
        let after = text[at..].chars().next();
        after.is_none_or(|char| !continues(char)) && !text[..at].ends_with('\u{200d}')
    };
    let near = text[..at].char_indices().rev().take(32);
    near.map(|(start, _)| start)
        .find(|start| *start > 0 && good(*start))
        .filter(|_| !good(at))
        .unwrap_or(at)
}

/// Marks and similar, which belong to the letter before them.
fn continues(char: char) -> bool {
    char >= '\u{300}'
        && (CodePointSetData::new::<GraphemeExtend>().contains(char)
            // Skin tones, and the character that joins emoji.
            || matches!(char, '\u{1f3fb}'..='\u{1f3ff}' | '\u{200d}'))
}

/// Length of the first letter with its marks. Emoji that are joined to one count as one.
fn cluster(text: &str) -> Option<usize> {
    let mut chars = text.char_indices().peekable();
    let (_, mut last) = chars.next()?;
    if last.is_ascii() && chars.peek().is_none_or(|(_, next)| next.is_ascii()) {
        return Some(1);
    }
    let base = last;
    for (at, char) in chars {
        let joined = last == '\u{200d}' && base >= '\u{2000}';
        if !joined && !continues(char) {
            return Some(at);
        }
        last = char;
    }
    Some(text.len())
}

/// Whether a letter should be shown as a coloured picture.
fn is_emoji(base: char, cluster: &str) -> bool {
    if cluster.contains('\u{fe0f}') {
        return true;
    }
    base >= '\u{231a}'
        && !cluster.contains('\u{fe0e}')
        && CodePointSetData::new::<EmojiPresentation>().contains(base)
}

/// Characters without a shape, which only control others.
fn is_invisible(char: char) -> bool {
    matches!(char, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

fn is_rtl_script(script: Script) -> bool {
    matches!(
        &script.tag().to_be_bytes(),
        b"Arab" | b"Hebr" | b"Syrc" | b"Thaa" | b"Nkoo" | b"Adlm" | b"Samr" | b"Mand" | b"Rohg"
    )
}

fn is_joined_script(script: Script) -> bool {
    matches!(
        &script.tag().to_be_bytes(),
        b"Arab" | b"Syrc" | b"Nkoo" | b"Adlm" | b"Mand" | b"Rohg" | b"Mong" | b"Phag"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str, from_end: bool) -> Vec<&str> {
        let mut rest = text;
        std::iter::from_fn(|| next_word(&mut rest, from_end)).collect()
    }

    #[test]
    fn splits_text_into_words() {
        assert_eq!(
            words(" ab  c\u{a0}d", false),
            [" ", "ab", " ", " ", "c", "\u{a0}", "d"]
        );
        assert_eq!(words("ab c ", true), [" ", "c", " ", "ab"]);
        assert!(words("", false).is_empty());
        // Hostile text without spaces, with nothing but marks, or with long characters.
        for long in ["x", "é", "\u{301}", "漢", "😀", "e\u{301}", "\u{200d}"] {
            let text = long.repeat(3000);
            for from_end in [false, true] {
                let mut parts = words(&text, from_end);
                if from_end {
                    parts.reverse();
                }
                assert_eq!(parts.concat(), text);
                assert!(parts.iter().all(|part| part.len() <= MAX_WORD + 4));
                assert!(parts.len() < 3000);
            }
        }
        assert!(
            words(&"e\u{301}".repeat(3000), false)
                .iter()
                .all(|part| part.starts_with('e'))
        );
    }

    #[test]
    fn keeps_letters_together() {
        for (text, first) in [
            ("ab", "a"),
            ("e\u{301}a", "e\u{301}"),
            ("👩‍👩‍👧x", "👩‍👩‍👧"),
            ("👍🏽👍", "👍🏽"),
            ("1\u{fe0f}\u{20e3}2", "1\u{fe0f}\u{20e3}"),
            ("क\u{94d}ष", "क\u{94d}"),
        ] {
            assert_eq!(cluster(text), Some(first.len()), "{text}");
        }
        assert!(is_emoji('😀', "😀") && is_emoji('❤', "❤\u{fe0f}"));
        assert!(!is_emoji('❤', "❤") && !is_emoji('1', "1") && !is_emoji('⌚', "⌚\u{fe0e}"));
    }
}
