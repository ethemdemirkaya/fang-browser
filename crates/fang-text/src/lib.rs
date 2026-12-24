//! Fonts installed with Windows. Files are memory mapped, so only the used parts
//! take up RAM, and that memory can be dropped by the system at any time.

use ab_glyph::{Font as _, FontRef, Glyph, GlyphId, point};
use fang_css::Family;
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;

/// A font choice with its size in pixels per em.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Font {
    pub family: Family,
    pub bold: bool,
    pub italic: bool,
    pub size: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub ascent: f32,
    pub descent: f32,
    /// Normal line height.
    pub height: f32,
}

/// Coverage mask of one glyph, placed relative to the pen position on the baseline.
#[derive(Debug, PartialEq)]
pub struct Bitmap {
    pub left: i32,
    pub top: i32,
    pub width: usize,
    pub coverage: Vec<u8>,
}

const FILES: [&str; 14] = [
    "segoeui.ttf",
    "segoeuib.ttf",
    "segoeuii.ttf",
    "segoeuiz.ttf",
    "times.ttf",
    "timesbd.ttf",
    "timesi.ttf",
    "timesbi.ttf",
    "consola.ttf",
    "consolab.ttf",
    "consolai.ttf",
    "consolaz.ttf",
    // Used when the wanted font lacks a character.
    "seguisym.ttf",
    "arial.ttf",
];
const FALLBACK: [usize; 3] = [0, 12, 13];
const MAX_CACHED_GLYPHS: usize = 2048;

type Face = Option<FontRef<'static>>;
/// Face that has the character, its glyph, and its advance in em.
type Shape = (usize, GlyphId, f32);
/// Face, glyph and size in 1/64 pixels.
type GlyphKey = (usize, u16, u32);

pub struct Fonts {
    folder: PathBuf,
    faces: [OnceCell<Face>; FILES.len()],
    /// By wanted face and character.
    chars: RefCell<HashMap<(usize, char), Shape>>,
    glyphs: RefCell<HashMap<GlyphKey, Bitmap>>,
}

impl Default for Fonts {
    fn default() -> Self {
        Self::new()
    }
}

fn open(path: &std::path::Path) -> Face {
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: system fonts are protected files that are not changed while mapped.
    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    // Each font is opened once and used until the program ends.
    let bytes: &'static [u8] = Box::leak(Box::new(map));
    FontRef::try_from_slice(bytes).ok()
}

impl Fonts {
    pub fn new() -> Self {
        let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        Self {
            folder: PathBuf::from(windows).join("Fonts"),
            faces: Default::default(),
            chars: RefCell::default(),
            glyphs: RefCell::default(),
        }
    }

    /// Opens all files now. A page process cannot open any later.
    pub fn open_all(&self) {
        for index in 0..FILES.len() {
            self.face(index);
        }
    }

    fn face(&self, index: usize) -> Option<&FontRef<'static>> {
        self.faces[index]
            .get_or_init(|| open(&self.folder.join(FILES[index])))
            .as_ref()
    }

    fn index(font: Font) -> usize {
        let family = match font.family {
            Family::Sans => 0,
            Family::Serif => 4,
            Family::Mono => 8,
        };
        family + usize::from(font.bold) + 2 * usize::from(font.italic)
    }

    fn lookup(&self, font: Font, char: char) -> Shape {
        let wanted = Self::index(font);
        *self
            .chars
            .borrow_mut()
            .entry((wanted, char))
            .or_insert_with(|| {
                let (index, glyph) = std::iter::once(wanted)
                    .chain(FALLBACK)
                    .filter_map(|index| Some((index, self.face(index)?.glyph_id(char))))
                    .find(|(_, glyph)| glyph.0 != 0)
                    .unwrap_or((wanted, GlyphId(0)));
                let advance = self.face(index).map_or(0.5, |face| {
                    face.h_advance_unscaled(glyph) / face.units_per_em().unwrap_or(1000.0)
                });
                (index, glyph, advance)
            })
    }

    pub fn advance(&self, font: Font, char: char) -> f32 {
        if is_invisible(char) {
            return 0.0;
        }
        self.lookup(font, char).2 * font.size
    }

    pub fn width(&self, font: Font, text: &str) -> f32 {
        text.chars().map(|char| self.advance(font, char)).sum()
    }

    pub fn metrics(&self, font: Font) -> Metrics {
        let (ascent, descent, gap) = self
            .face(Self::index(font))
            .and_then(|face| {
                let em = face.units_per_em()?;
                Some((
                    face.ascent_unscaled() / em,
                    -face.descent_unscaled() / em,
                    face.line_gap_unscaled() / em,
                ))
            })
            .unwrap_or((0.8, 0.2, 0.0));
        Metrics {
            ascent: ascent * font.size,
            descent: descent * font.size,
            height: (ascent + descent + gap) * font.size,
        }
    }

    /// Calls `draw` with the mask of `char`. Characters without a shape are skipped.
    pub fn draw(&self, font: Font, char: char, draw: impl FnOnce(&Bitmap)) {
        if char.is_whitespace() || is_invisible(char) {
            return;
        }
        let (index, glyph, _) = self.lookup(font, char);
        let key = (index, glyph.0, (font.size * 64.0) as u32);
        let mut glyphs = self.glyphs.borrow_mut();
        if glyphs.len() >= MAX_CACHED_GLYPHS && !glyphs.contains_key(&key) {
            glyphs.clear();
        }
        draw(
            glyphs
                .entry(key)
                .or_insert_with(|| self.render(index, glyph, font.size)),
        );
    }

    fn render(&self, index: usize, id: GlyphId, size: f32) -> Bitmap {
        let outlined = self.face(index).and_then(|face| {
            // The library scales by ascent + descent, CSS by em.
            let scale = size * face.height_unscaled() / face.units_per_em()?;
            face.outline_glyph(Glyph {
                id,
                scale: scale.into(),
                position: point(0.0, 0.0),
            })
        });
        let Some(outlined) = outlined else {
            return Bitmap {
                left: 0,
                top: 0,
                width: 0,
                coverage: Vec::new(),
            };
        };
        let bounds = outlined.px_bounds();
        let (width, height) = (bounds.width() as usize, bounds.height() as usize);
        let mut coverage = vec![0; width * height];
        outlined.draw(|x, y, amount| {
            if let Some(pixel) = coverage.get_mut(y as usize * width + x as usize) {
                *pixel = (amount.clamp(0.0, 1.0) * 255.0) as u8;
            }
        });
        Bitmap {
            left: bounds.min.x as i32,
            top: bounds.min.y as i32,
            width,
            coverage,
        }
    }
}

/// Soft hyphen, zero width characters, and direction marks.
fn is_invisible(char: char) -> bool {
    char.is_control()
        || matches!(char, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{feff}')
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    const FONT: Font = Font {
        family: Family::Sans,
        bold: false,
        italic: false,
        size: 16.0,
    };

    #[test]
    fn measures_text() {
        let fonts = Fonts::new();
        let width = fonts.width(FONT, "Hello");
        assert!((20.0..60.0).contains(&width), "{width}");
        let double = fonts.width(Font { size: 32.0, ..FONT }, "Hello");
        assert!((double - 2.0 * width).abs() < 0.01);
        assert_eq!(fonts.width(FONT, "\u{ad}\u{200b}"), 0.0);
        let metrics = fonts.metrics(FONT);
        assert!(metrics.ascent > 10.0 && metrics.height < 30.0);
    }

    #[test]
    fn draws_turkish_letters() {
        let fonts = Fonts::new();
        for char in "ğĞıİşŞçÇöÖüÜ".chars() {
            assert_ne!(fonts.lookup(FONT, char).1.0, 0, "{char}");
            fonts.draw(FONT, char, |mask| {
                assert!(mask.coverage.iter().any(|c| *c > 128), "{char}");
                assert!(mask.top < 0);
            });
        }
        fonts.draw(FONT, ' ', |_| panic!("space has no shape"));
    }
}
