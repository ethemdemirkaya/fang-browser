//! Fonts and text: finding fonts, choosing one for every letter, shaping words into
//! glyphs, breaking and ordering text, and drawing glyphs.

pub mod bidi;
mod color;
mod embed;
mod face;
mod installed;
mod library;
pub mod lines;
mod raster;
mod shape;
mod stack;
#[cfg(all(test, windows))]
mod tests;
mod web;

pub use embed::{Curve, Letter, Typeface};
use fang_css::{Color, Family, Lang};
pub use installed::{Data, Finder, FontFile, Query};
pub use library::{OpenFont, find_font};
use raster::Glyphs;
pub use raster::{Bitmap, Pixels};
use shape::{Shaper, next_word};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
pub use web::{WebFonts, is_font, unpack};

/// Letters of this size and above are placed on whole pixels. Nobody sees the difference.
const LARGE: f32 = 32.0;

/// How a text looks. Kept small, because every text on a page has one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Font {
    /// Pixels per em.
    pub size: f32,
    pub family: Family,
    /// From 1 to 1000, where 400 is normal and 700 is bold.
    pub weight: u16,
    pub lang: Lang,
    /// Extra space after every letter and every space, in 1/64 pixels.
    pub letter_spacing: i16,
    pub word_spacing: i16,
    pub italic: bool,
    /// The text runs from right to left.
    pub rtl: bool,
}

impl Font {
    pub const fn new(family: Family, size: f32) -> Self {
        Self {
            size,
            family,
            weight: 400,
            lang: Lang::NONE,
            letter_spacing: 0,
            word_spacing: 0,
            italic: false,
            rtl: false,
        }
    }

    /// The same font with everything larger.
    pub fn scaled(self, scale: f32) -> Self {
        let scaled = |space: i16| (f32::from(space) * scale).round() as i16;
        Self {
            size: self.size * scale,
            letter_spacing: scaled(self.letter_spacing),
            word_spacing: scaled(self.word_spacing),
            ..self
        }
    }

    /// Extra width in em if the word is a space.
    fn word_space(&self, word: &str) -> f32 {
        if self.word_spacing != 0 && matches!(word, " " | "\u{a0}") {
            f32::from(self.word_spacing) / 64.0 / self.size.max(1.0)
        } else {
            0.0
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub ascent: f32,
    pub descent: f32,
    /// Normal line height.
    pub height: f32,
}

struct Engine {
    shaper: Shaper,
    glyphs: Glyphs,
}

/// Measures and draws text. Font files and the list of fonts are opened when they are
/// needed for the first time.
#[derive(Clone)]
pub struct Fonts {
    engine: Rc<RefCell<Engine>>,
    web: Option<Arc<WebFonts>>,
}

impl Default for Fonts {
    fn default() -> Self {
        Self::new()
    }
}

impl Fonts {
    pub fn new() -> Self {
        Self::found_by(None)
    }

    /// For a process that cannot open files itself.
    pub fn asking(finder: Finder) -> Self {
        Self::found_by(Some(finder))
    }

    fn found_by(finder: Option<Finder>) -> Self {
        Self {
            engine: Rc::new(RefCell::new(Engine {
                shaper: Shaper::new(finder),
                glyphs: Glyphs::default(),
            })),
            web: None,
        }
    }

    /// The same fonts together with those of a page.
    pub fn with(&self, web: &Arc<WebFonts>) -> Self {
        Self {
            engine: self.engine.clone(),
            web: (!web.rules().is_empty()).then(|| web.clone()),
        }
    }

    pub fn width(&self, font: Font, text: &str) -> f32 {
        let shaper = &mut self.engine.borrow_mut().shaper;
        shaper.width(font, text, self.web.as_ref())
    }

    /// Width of a single letter.
    pub fn advance(&self, font: Font, char: char) -> f32 {
        self.width(font, char.encode_utf8(&mut [0; 4]))
    }

    /// The parts of a text that must not be cut, with the position of their end and their
    /// width, in the order of the text.
    pub fn clusters(&self, font: Font, text: &str) -> Vec<(usize, f32)> {
        let shaper = &mut self.engine.borrow_mut().shaper;
        shaper.clusters(font, text, self.web.as_ref())
    }

    /// Place of a part of a text, from the left end of the text. Letters that are drawn
    /// together count as a whole.
    pub fn place(&self, font: Font, text: &str, part: Range<usize>) -> Range<f32> {
        let (mut before, mut inside, mut after) = (0.0, 0.0, 0.0);
        let mut start = 0;
        for (end, width) in self.clusters(font, text) {
            if end <= part.start {
                before += width;
            } else if start < part.end {
                inside += width;
            } else {
                after += width;
            }
            start = end;
        }
        let left = if font.rtl { after } else { before };
        left..left + inside
    }

    /// Length and width of the beginning of `text` that fits into `room`.
    pub fn fit(&self, font: Font, text: &str, room: f32) -> (usize, f32) {
        let mut fits = (0, 0.0);
        for (end, width) in self.clusters(font, text) {
            if fits.1 + width > room {
                break;
            }
            fits = (end, fits.1 + width);
        }
        fits
    }

    /// Closes the fonts if there are many of them. Some pages have a few words in every script
    /// of the world, and after layout most of them are never seen again. Those that are
    /// visible open their fonts quickly.
    pub fn release(&self) {
        let shaper = &mut self.engine.borrow_mut().shaper;
        if shaper.installed.has_many_faces() {
            shaper.release();
        }
    }

    /// Frees everything that can be made again, for a page in the background.
    pub fn rest(&self) {
        let engine = &mut *self.engine.borrow_mut();
        engine.shaper.release();
        engine.glyphs = Glyphs::default();
    }

    pub fn metrics(&self, font: Font) -> Metrics {
        let shaper = &mut self.engine.borrow_mut().shaper;
        let (ascent, descent, gap) = shaper.line(font, self.web.as_ref());
        // Whole pixels, like other browsers, so that lines have the same distance.
        let ascent = (ascent * font.size).round();
        let descent = (descent * font.size).round();
        Metrics {
            ascent,
            descent,
            height: ascent + descent + (gap * font.size).round(),
        }
    }

    /// The glyphs of a text from left to right, for files that draw them on their own. Those
    /// from the same font are together.
    pub fn letters(&self, font: Font, text: &str) -> Vec<(Typeface, Vec<Letter>)> {
        let engine = &mut *self.engine.borrow_mut();
        let web = self.web.as_ref();
        let stack = engine.shaper.style(font, web);
        let mut runs: Vec<(Typeface, Vec<Letter>)> = Vec::new();
        let mut rest = text;
        let mut pen = 0.0;
        while let Some(word) = next_word(&mut rest, font.rtl) {
            let from = pen;
            // The width of the whole word is what the layout has used.
            pen += engine.shaper.word_width(font, stack, word, web) * font.size;
            engine.shaper.shape(font, stack, word, web);
            let start = match font.rtl {
                true => rest.len(),
                false => text.len() - rest.len() - word.len(),
            };
            embed::add(
                &mut runs,
                &engine.shaper.shaped,
                font,
                (start, word.len()),
                from,
            );
        }
        runs
    }

    /// Draws text that starts at `x`, with the baseline at `y`. Calls `paint` with the place
    /// and the pixels of each glyph. Words outside `area` are left out.
    pub fn draw(
        &self,
        font: Font,
        text: &str,
        (x, y): (f32, f32),
        color: Color,
        area: Range<f32>,
        mut paint: impl FnMut(i32, i32, &Bitmap),
    ) {
        let engine = &mut *self.engine.borrow_mut();
        let web = self.web.as_ref();
        let stack = engine.shaper.style(font, web);
        let mut rest = text;
        let mut pen = x;
        // Letters may stick out of their place.
        let area = area.start - font.size..area.end + font.size;
        while let Some(word) = next_word(&mut rest, font.rtl) {
            let from = pen;
            pen += engine.shaper.word_width(font, stack, word, web) * font.size;
            if from > area.end {
                break;
            }
            if pen < area.start || word == " " {
                continue;
            }
            engine.shaper.shape(font, stack, word, web);
            let shaped = &engine.shaper.shaped;
            let mut pen = from;
            for run in &shaped.runs {
                for glyph in &shaped.glyphs[run.glyphs.clone()] {
                    let (left, shift) = place(pen + glyph.dx * font.size, font.size);
                    // Halves go down everywhere, also above the first row.
                    let top = (y - glyph.dy * font.size + 0.5).floor() as i32;
                    let bitmap = engine
                        .glyphs
                        .get(&run.face, glyph.id, font.size, shift, color);
                    if bitmap.width > 0 && area.contains(&pen) {
                        paint(
                            left.saturating_add(bitmap.left),
                            top.saturating_add(bitmap.top),
                            bitmap,
                        );
                    }
                    pen += glyph.advance * font.size;
                }
            }
        }
    }
}

/// Whole pixel and quarters of a pixel. Without the quarters, the space between small
/// letters would look uneven.
fn place(x: f32, size: f32) -> (i32, u8) {
    if size >= LARGE {
        return (x.round() as i32, 0);
    }
    let quarters = (x * 4.0).round() as i64;
    (quarters.div_euclid(4) as i32, quarters.rem_euclid(4) as u8)
}
