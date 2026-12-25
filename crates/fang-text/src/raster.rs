//! Turns glyphs into pixels and remembers them for a while.

use crate::color;
use crate::face::{Face, FaceStyle};
use ab_glyph_rasterizer::{Point, Rasterizer, point};
use fang_css::Color;
use read_fonts::model::glyph::outline::{DrawMemory, DrawOptions, PathSink};
use read_fonts::types::GlyphId;
use std::collections::HashMap;

/// Bytes of finished glyphs that are kept.
const LIMIT: usize = 1 << 20;
/// Larger glyphs are not drawn. No screen has room for them.
const MAX_SIDE: f32 = 4096.0;
/// Sideways shift per height of letters that are slanted by us.
pub(crate) const SLANT: f32 = 0.2;

/// Pixels of one glyph, placed relative to the pen position on the baseline.
#[derive(Debug, Default, PartialEq)]
pub struct Bitmap {
    pub left: i32,
    pub top: i32,
    pub width: usize,
    pub pixels: Pixels,
}

#[derive(Debug, PartialEq)]
pub enum Pixels {
    /// How much of each pixel is covered.
    Mask(Vec<u8>),
    /// Red, green, blue and alpha, with colours already multiplied by alpha.
    Color(Vec<u8>),
}

impl Default for Pixels {
    fn default() -> Self {
        Self::Mask(Vec::new())
    }
}

impl Bitmap {
    fn size(&self) -> usize {
        let (Pixels::Mask(data) | Pixels::Color(data)) = &self.pixels;
        data.len() + 64
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    face: (u32, FaceStyle),
    glyph: u32,
    /// In 1/64 pixels.
    size: u32,
    /// Position between two pixels, in quarters.
    shift: u8,
    /// Of the text, for glyphs with several colours.
    color: u32,
}

/// Glyphs that were drawn lately. When there are too many, those that were not used since
/// the last time are dropped.
#[derive(Default)]
pub(crate) struct Glyphs {
    new: HashMap<Key, Bitmap>,
    old: HashMap<Key, Bitmap>,
    /// Size of the new ones.
    bytes: usize,
}

impl Glyphs {
    /// `shift` moves the glyph to the right by quarters of a pixel.
    pub fn get(&mut self, face: &Face, glyph: u32, size: f32, shift: u8, color: Color) -> &Bitmap {
        let colored = face.has_color;
        let key = Key {
            face: face.id,
            glyph,
            size: (size * 64.0) as u32,
            shift,
            color: if colored {
                u32::from_be_bytes([color.r, color.g, color.b, color.a])
            } else {
                0
            },
        };
        if !self.new.contains_key(&key) {
            let bitmap = self.old.remove(&key).unwrap_or_else(|| {
                let id = GlyphId::new(glyph);
                let picture = colored
                    .then(|| color::render(face, id, size, color))
                    .flatten();
                picture.unwrap_or_else(|| render(face, id, size, f32::from(shift) / 4.0))
            });
            self.bytes += bitmap.size();
            if self.bytes > LIMIT / 2 {
                self.old = std::mem::take(&mut self.new);
                self.bytes = bitmap.size();
            }
            self.new.insert(key, bitmap);
        }
        &self.new[&key]
    }
}

enum Segment {
    Line([Point; 2]),
    Quad([Point; 3]),
    Cubic([Point; 4]),
}

/// Collects an outline in pixels, with y pointing down.
struct Outline {
    segments: Vec<Segment>,
    start: Point,
    pen: Point,
    min: Point,
    max: Point,
    slant: f32,
    shift: f32,
}

impl Outline {
    fn place(&mut self, x: f32, y: f32) -> Point {
        let limit = |value: f32| {
            if value.is_finite() {
                value.clamp(-1e5, 1e5)
            } else {
                0.0
            }
        };
        let (x, y) = (limit(x + self.slant * y + self.shift), limit(-y));
        self.min = point(self.min.x.min(x), self.min.y.min(y));
        self.max = point(self.max.x.max(x), self.max.y.max(y));
        point(x, y)
    }
}

impl PathSink for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.close();
        self.start = self.place(x, y);
        self.pen = self.start;
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let end = self.place(x, y);
        self.segments.push(Segment::Line([self.pen, end]));
        self.pen = end;
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (control, end) = (self.place(cx0, cy0), self.place(x, y));
        self.segments.push(Segment::Quad([self.pen, control, end]));
        self.pen = end;
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let controls = (self.place(cx0, cy0), self.place(cx1, cy1));
        let end = self.place(x, y);
        let points = [self.pen, controls.0, controls.1, end];
        self.segments.push(Segment::Cubic(points));
        self.pen = end;
    }

    fn close(&mut self) {
        if self.pen != self.start {
            self.segments.push(Segment::Line([self.pen, self.start]));
            self.pen = self.start;
        }
    }
}

fn render(face: &Face, glyph: GlyphId, size: f32, shift: f32) -> Bitmap {
    let glyphs = face.font.outline_glyphs();
    let Some(glyph) = glyphs.get(glyph) else {
        return Bitmap::default();
    };
    let mut outline = Outline {
        segments: Vec::new(),
        start: point(0.0, 0.0),
        pen: point(0.0, 0.0),
        min: point(f32::MAX, f32::MAX),
        max: point(f32::MIN, f32::MIN),
        slant: if face.slanted() { SLANT } else { 0.0 },
        shift,
    };
    let options = DrawOptions::new().with_ppem(Some(size));
    if glyph
        .draw(&options, DrawMemory::Scratch, &mut outline)
        .is_err()
    {
        return Bitmap::default();
    }
    outline.close();
    // Thicker letters are drawn twice, a bit apart. The gap must be thinner than a line.
    let extra = if face.bold() { size / 24.0 } else { 0.0 };
    let (left, top) = (outline.min.x.floor(), outline.min.y.floor());
    let width = (outline.max.x + extra).ceil() - left;
    let height = outline.max.y.ceil() - top;
    if outline.segments.is_empty() || !(width <= MAX_SIDE && height <= MAX_SIDE) {
        return Bitmap::default();
    }
    let (width, height) = (width as usize + 1, height as usize);
    let mut raster = Rasterizer::new(width, height);
    let shifts = [0.0, extra];
    for shift in &shifts[..if extra > 0.0 { 2 } else { 1 }] {
        let at = |place: Point| point(place.x - left + shift, place.y - top);
        for segment in &outline.segments {
            match *segment {
                Segment::Line([a, b]) => raster.draw_line(at(a), at(b)),
                Segment::Quad([a, b, c]) => raster.draw_quad(at(a), at(b), at(c)),
                Segment::Cubic([a, b, c, d]) => {
                    raster.draw_cubic(at(a), at(b), at(c), at(d));
                }
            }
        }
    }
    let mut mask = vec![0; width * height];
    raster.for_each_pixel(|at, amount| {
        if let Some(pixel) = mask.get_mut(at) {
            *pixel = (amount.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    });
    Bitmap {
        left: left as i32,
        top: top as i32,
        width,
        pixels: Pixels::Mask(mask),
    }
}
