//! Glyphs and fonts for files that bring their own fonts, such as PDF.

use crate::Font;
use crate::face::Face;
use crate::raster::SLANT;
use crate::shape::Shaped;
use read_fonts::model::glyph::outline::{DrawMemory, DrawOptions, PathSink};
use read_fonts::model::name::NameId;
use read_fonts::types::{GlyphId, Tag};
use read_fonts::{FontRef, model::Source};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;

/// The glyphs of a hostile font can all have the same large outline.
const MAX_FILE: usize = 16 << 20;

/// One font in one style, which stays open as long as this is there.
#[derive(Clone)]
pub struct Typeface(Rc<Face>);

impl PartialEq for Typeface {
    fn eq(&self, other: &Self) -> bool {
        self.0.id == other.0.id
    }
}

impl Eq for Typeface {}

impl Hash for Typeface {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.id.hash(state);
    }
}

/// One glyph of a text.
#[derive(Clone, Debug, PartialEq)]
pub struct Letter {
    pub glyph: u32,
    /// Distance from the start of the text to the right, and from the baseline up.
    pub x: f32,
    pub y: f32,
    /// The part of the text that it shows. Only the first glyph of a letter has one.
    pub text: Range<usize>,
}

/// A part of an outline, in em with y pointing up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    Move(f32, f32),
    Line(f32, f32),
    Cubic([f32; 6]),
    Close,
}

/// Adds a shaped word that starts at `pen`. `place` is the start and length of the word.
pub(crate) fn add(
    runs: &mut Vec<(Typeface, Vec<Letter>)>,
    shaped: &Shaped,
    font: Font,
    place: (usize, usize),
    mut pen: f32,
) {
    let (start, length) = place;
    let mut starts: Vec<usize> = shaped.glyphs.iter().map(|glyph| glyph.cluster).collect();
    starts.sort_unstable();
    let mut last = usize::MAX;
    for run in &shaped.runs {
        for glyph in &shaped.glyphs[run.glyphs.clone()] {
            let from = glyph.cluster.min(length);
            let next = starts.partition_point(|at| *at <= from);
            let end = starts.get(next).map_or(length, |at| (*at).min(length));
            let text = match glyph.cluster == last {
                true => start + end..start + end,
                false => start + from..start + end,
            };
            last = glyph.cluster;
            let letter = Letter {
                glyph: glyph.id,
                x: pen + glyph.dx * font.size,
                y: glyph.dy * font.size,
                text,
            };
            pen += glyph.advance * font.size;
            match runs.last_mut() {
                Some((face, letters)) if face.0.id == run.face.id => letters.push(letter),
                _ => runs.push((Typeface(run.face.clone()), vec![letter])),
            }
        }
    }
}

impl Typeface {
    /// The name for programs, without anything but letters, digits and hyphens.
    pub fn name(&self) -> String {
        let names = self.0.font.names();
        let name = names.get(NameId::POSTSCRIPT_NAME);
        let name = name.and_then(|name| name.english_or_first());
        let name = name.map(|name| name.name().chars().collect::<String>());
        let mut name = name.unwrap_or_default();
        name.retain(|char| char.is_ascii_alphanumeric() || char == '-');
        name.truncate(60);
        if name.is_empty() { "Font".into() } else { name }
    }

    /// Width of a glyph in em, without the spacing of a text.
    pub fn width(&self, glyph: u32) -> f32 {
        let em = f32::from(self.0.font.units_per_em());
        let width = self.0.font.glyph_metrics().h_advance(GlyphId::new(glyph)) / em;
        if width.is_finite() {
            width.clamp(0.0, 100.0)
        } else {
            0.0
        }
    }

    /// Ascent and descent in em.
    pub fn line(&self) -> (f32, f32) {
        self.0.line().map_or((0.8, 0.2), |line| (line.0, line.1))
    }

    /// How far the letters have to be slanted, because the font has no such style.
    pub fn slant(&self) -> f32 {
        if self.0.slanted() { SLANT } else { 0.0 }
    }

    /// How much thicker the letters have to be in em, because the font has no such style.
    pub fn extra(&self) -> f32 {
        if self.0.bold() { 1.0 / 24.0 } else { 0.0 }
    }

    /// Whether the glyph is a picture with colours of its own.
    pub fn is_colored(&self, glyph: u32) -> bool {
        self.0.has_color
            && self
                .0
                .font
                .color_glyphs()
                .get(GlyphId::new(glyph))
                .is_some()
    }

    pub fn outline(&self, glyph: u32) -> Vec<Curve> {
        let mut path = Path {
            em: f32::from(self.0.font.units_per_em()),
            pen: (0.0, 0.0),
            curves: Vec::new(),
        };
        let glyphs = self.0.font.outline_glyphs();
        let glyph = glyphs.get(GlyphId::new(glyph));
        let options = DrawOptions::new();
        let drawn = glyph.map(|glyph| glyph.draw(&options, DrawMemory::Scratch, &mut path));
        match drawn {
            Some(Ok(_)) => path.curves,
            _ => Vec::new(),
        }
    }

    /// A TrueType file with only these glyphs, in this order after an empty one. `None` if the
    /// outlines of the font are of another kind, or can be changed.
    pub fn subset(&self, glyphs: &[u32]) -> Option<Vec<u8>> {
        if !self.0.font.axes().is_empty() {
            return None;
        }
        let Source::Blob(file) = self.0.font.source() else {
            return None;
        };
        subset(&FontRef::from_index(file, self.0.index).ok()?, glyphs)
    }
}

struct Path {
    em: f32,
    pen: (f32, f32),
    curves: Vec<Curve>,
}

impl Path {
    fn place(&self, x: f32, y: f32) -> (f32, f32) {
        let part = |value: f32| {
            let value = value / self.em;
            if value.is_finite() {
                value.clamp(-100.0, 100.0)
            } else {
                0.0
            }
        };
        (part(x), part(y))
    }
}

impl PathSink for Path {
    fn move_to(&mut self, x: f32, y: f32) {
        self.pen = self.place(x, y);
        self.curves.push(Curve::Move(self.pen.0, self.pen.1));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.pen = self.place(x, y);
        self.curves.push(Curve::Line(self.pen.0, self.pen.1));
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (from, control, end) = (self.pen, self.place(cx0, cy0), self.place(x, y));
        // The same curve with two controls.
        let near = |end: f32, control: f32| end + (control - end) * 2.0 / 3.0;
        self.curves.push(Curve::Cubic([
            near(from.0, control.0),
            near(from.1, control.1),
            near(end.0, control.0),
            near(end.1, control.1),
            end.0,
            end.1,
        ]));
        self.pen = end;
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (a, b, end) = (self.place(cx0, cy0), self.place(cx1, cy1), self.place(x, y));
        self.curves
            .push(Curve::Cubic([a.0, a.1, b.0, b.1, end.0, end.1]));
        self.pen = end;
    }

    fn close(&mut self) {
        self.curves.push(Curve::Close);
    }
}

fn number(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

/// The places of the numbers of other glyphs that a glyph is put together from.
fn parts(glyph: &[u8]) -> Vec<usize> {
    let mut places = Vec::new();
    if number(glyph, 0).is_none_or(|contours| contours < 0x8000) {
        return places;
    }
    let mut at = 10;
    while let Some(flags) = number(glyph, at) {
        places.push(at + 2);
        at += 4 + if flags & 1 != 0 { 4 } else { 2 };
        at += match flags {
            flags if flags & 8 != 0 => 2,
            flags if flags & 0x40 != 0 => 4,
            flags if flags & 0x80 != 0 => 8,
            _ => 0,
        };
        if flags & 0x20 == 0 {
            break;
        }
    }
    // The last one may be cut off.
    places.retain(|at| at + 2 <= glyph.len());
    places
}

/// `None` for broken fonts too.
fn subset(font: &FontRef, glyphs: &[u32]) -> Option<Vec<u8>> {
    let table = |tag: &[u8; 4]| font.table_data(Tag::new(tag)).map(|data| data.as_bytes());
    let (head, hhea, maxp) = (table(b"head")?, table(b"hhea")?, table(b"maxp")?);
    let (glyf, loca, hmtx) = (table(b"glyf")?, table(b"loca")?, table(b"hmtx")?);
    if head.len() < 54 || hhea.len() < 36 || maxp.len() < 6 {
        return None;
    }
    let is_long = number(head, 50)? != 0;
    let place = |glyph: usize| {
        if is_long {
            let bytes = loca.get(glyph * 4..glyph * 4 + 4)?;
            return Some(u32::from_be_bytes(bytes.try_into().ok()?) as usize);
        }
        Some(usize::from(number(loca, glyph * 2)?) * 2)
    };
    let outline = |glyph: u32| {
        let glyph = glyph as usize;
        let range = place(glyph).zip(place(glyph + 1));
        range
            .and_then(|(from, to)| glyf.get(from..to))
            .unwrap_or(&[])
    };
    let widths = usize::from(number(hhea, 34)?).max(1);
    let metrics = |glyph: u32| {
        let glyph = glyph as usize;
        let width = number(hmtx, glyph.min(widths - 1) * 4).unwrap_or(0);
        let left = match glyph.checked_sub(widths) {
            None => glyph * 4 + 2,
            Some(more) => widths * 4 + more * 2,
        };
        (width, number(hmtx, left).unwrap_or(0))
    };

    // The parts of composed glyphs come after those that were asked for.
    let mut list: Vec<u32> = std::iter::once(0).chain(glyphs.iter().copied()).collect();
    let mut known: HashMap<u32, u16> = HashMap::new();
    let (mut new_glyf, mut new_loca) = (Vec::<u8>::new(), vec![0u32]);
    let mut at = 0;
    while let Some(glyph) = list.get(at) {
        let mut data = outline(*glyph).to_vec();
        for part in parts(&data) {
            let old = u32::from(number(&data, part)?);
            let next = list.len();
            let new = match known.get(&old) {
                Some(new) => *new,
                None => {
                    let new = u16::try_from(next).ok()?;
                    list.push(old);
                    known.insert(old, new);
                    new
                }
            };
            data[part..part + 2].copy_from_slice(&new.to_be_bytes());
        }
        new_glyf.extend(data);
        new_glyf.resize(new_glyf.len().next_multiple_of(4), 0);
        if new_glyf.len() > MAX_FILE {
            return None;
        }
        new_loca.push(u32::try_from(new_glyf.len()).ok()?);
        at += 1;
    }
    let count = u16::try_from(list.len()).ok()?.to_be_bytes();
    let new_loca: Vec<u8> = new_loca
        .iter()
        .flat_map(|place| place.to_be_bytes())
        .collect();
    let mut new_hmtx = Vec::with_capacity(list.len() * 4);
    for glyph in &list {
        let (width, left) = metrics(*glyph);
        new_hmtx.extend(width.to_be_bytes());
        new_hmtx.extend(left.to_be_bytes());
    }
    let (mut head, mut hhea, mut maxp) = (head.to_vec(), hhea.to_vec(), maxp.to_vec());
    head[8..12].fill(0);
    head[50..52].copy_from_slice(&[0, 1]);
    hhea[34..36].copy_from_slice(&count);
    maxp[4..6].copy_from_slice(&count);
    let same = |tag: &'static [u8; 4]| Some((tag, table(tag)?.to_vec()));
    // Ordered by name.
    let tables = [
        same(b"cvt "),
        same(b"fpgm"),
        Some((b"glyf", new_glyf)),
        Some((b"head", head)),
        Some((b"hhea", hhea)),
        Some((b"hmtx", new_hmtx)),
        Some((b"loca", new_loca)),
        Some((b"maxp", maxp)),
        same(b"prep"),
    ];
    Some(file(&tables.into_iter().flatten().collect::<Vec<_>>()))
}

fn sum(bytes: &[u8]) -> u32 {
    let words = bytes.chunks(4).map(|chunk| {
        let mut word = [0; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        u32::from_be_bytes(word)
    });
    words.fold(0, u32::wrapping_add)
}

fn file(tables: &[(&'static [u8; 4], Vec<u8>)]) -> Vec<u8> {
    let count = tables.len() as u16;
    let power = 1 << count.ilog2();
    let mut out = 0x0001_0000u32.to_be_bytes().to_vec();
    for value in [
        count,
        power * 16,
        count.ilog2() as u16,
        (count - power) * 16,
    ] {
        out.extend(value.to_be_bytes());
    }
    let mut place = 12 + 16 * tables.len();
    let mut head = 0;
    for (tag, data) in tables {
        if *tag == b"head" {
            head = place;
        }
        out.extend(*tag);
        for value in [sum(data), place as u32, data.len() as u32] {
            out.extend(value.to_be_bytes());
        }
        place += data.len().next_multiple_of(4);
    }
    for (_, data) in tables {
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    let rest = 0xb1b0_afbau32.wrapping_sub(sum(&out));
    out[head + 8..head + 12].copy_from_slice(&rest.to_be_bytes());
    out
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::Fonts;
    use fang_css::Family;

    const FONT: Font = Font::new(Family::Sans, 20.0);

    #[test]
    fn gives_out_glyphs_with_their_text() {
        let fonts = Fonts::new();
        let text = "Iğdır şu";
        let runs = fonts.letters(FONT, text);
        assert_eq!(runs.len(), 1);
        let letters = &runs[0].1;
        let parts: Vec<&str> = letters.iter().map(|own| &text[own.text.clone()]).collect();
        assert_eq!(parts, ["I", "ğ", "d", "ı", "r", " ", "ş", "u"]);
        assert!(letters.windows(2).all(|two| two[0].x < two[1].x));
        let end = letters[7].x + runs[0].0.width(letters[7].glyph) * 20.0;
        assert!((end - fonts.width(FONT, text)).abs() < 0.1);

        // The last letter stands on the left.
        let text = "אבג ד";
        let runs = fonts.letters(Font { rtl: true, ..FONT }, text);
        let letters = &runs[0].1;
        assert_eq!(&text[letters[0].text.clone()], "ד");
        assert_eq!(&text[letters[4].text.clone()], "א");
        // A mark that is a glyph of its own belongs to its letter.
        let runs = fonts.letters(FONT, "x\u{323}\u{302}y");
        let all: Vec<_> = runs.iter().flat_map(|run| &run.1).collect();
        let shown: usize = all.iter().map(|letter| letter.text.len()).sum();
        assert_eq!(shown, "x\u{323}\u{302}y".len());
        assert_eq!(all[0].text, 0..5);
    }

    #[test]
    fn makes_small_fonts() {
        let fonts = Fonts::new();
        let (face, letters) = fonts.letters(FONT, "Ağaç é").remove(0);
        let glyphs: Vec<u32> = letters.iter().map(|letter| letter.glyph).collect();
        let small = face.subset(&glyphs).unwrap();
        assert!(small.len() < 60_000, "{}", small.len());
        assert_eq!(sum(&small), 0xb1b0_afba);
        let source = crate::face::Source::new(small.into(), 0).unwrap();
        let new = Typeface(Rc::new(Face::new(&source, source.style(400, false))));
        for (at, glyph) in glyphs.iter().enumerate() {
            let at = at as u32 + 1;
            assert_eq!(new.outline(at), face.outline(*glyph));
            assert_eq!(new.width(at), face.width(*glyph));
        }
        assert!(new.outline(2).len() > 4);
        assert!(!face.name().is_empty());
    }

    #[test]
    fn broken_fonts_give_nothing_or_something_small() {
        assert!(parts(&[]).is_empty());
        assert!(parts(&[0xff; 9]).is_empty());
        // Every part says that another one follows.
        assert!(parts(&[0xff; 1000]).len() < 100);
        let fonts = Fonts::new();
        let (face, _) = fonts.letters(FONT, "a").remove(0);
        let small = face.subset(&[u32::MAX, 70_000]).unwrap();
        assert!(small.len() < 60_000);
    }
}
