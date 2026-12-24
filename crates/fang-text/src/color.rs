//! Glyphs with several colours, such as emoji.

use crate::face::Face;
use crate::raster::{Bitmap, Pixels};
use fang_css::Color;
use read_fonts::model::Font;
use read_fonts::model::glyph::color::{
    Brush, ColorStop, CompositeMode, Extend, PaintSink, Palettes,
};
use read_fonts::model::glyph::outline::{DrawMemory, DrawOptions, PathSink};
use read_fonts::types::{BoundingBox, GlyphId, Matrix, Point};
use tiny_skia::{
    BlendMode, FillRule, GradientStop, LinearGradient, Mask, Paint, Path, PathBuilder, Pixmap,
    PixmapPaint, RadialGradient, Rect, Shader, SpreadMode, SweepGradient, Transform,
};

/// Larger pictures are not drawn.
const MAX_SIDE: f32 = 1024.0;
/// Layers that are mixed as a whole. Emoji need one or two.
const MAX_LAYERS: usize = 8;
/// Pixels that may be painted for one glyph. The rest of a hostile one is left out.
const MAX_WORK: usize = 64 << 20;
/// This number in a palette stands for the colour of the text.
const TEXT_COLOR: u16 = 0xffff;

/// Draws a glyph with colours. Returns `None` if it has none.
pub(crate) fn render(face: &Face, id: GlyphId, size: f32, color: Color) -> Option<Bitmap> {
    let glyph = face.font.color_glyphs().get(id)?;
    let scale = size / f32::from(face.font.units_per_em());
    let bounds = glyph.extents().ok()?;
    let left = (bounds.x_bearing * scale).floor();
    let top = (-bounds.y_bearing * scale).floor();
    let width = ((bounds.x_bearing + bounds.width) * scale).ceil() - left;
    let height = ((bounds.height - bounds.y_bearing) * scale).ceil() - top;
    if !(width >= 1.0 && height >= 1.0 && width <= MAX_SIDE && height <= MAX_SIDE) {
        return Some(Bitmap::default());
    }
    let mut painter = Painter {
        font: &face.font,
        palettes: face.font.palettes(),
        color,
        transforms: vec![Transform::from_row(scale, 0.0, 0.0, -scale, -left, -top)],
        clips: Vec::new(),
        layers: vec![Pixmap::new(width as u32, height as u32)?],
        skipped: 0,
        work: 0,
    };
    // What was drawn before an error is better than nothing.
    let _ = glyph.paint(&mut painter);
    while painter.layers.len() > 1 {
        painter.pop_layer_with_mode(CompositeMode::SrcOver);
    }
    Some(Bitmap {
        left: left as i32,
        top: top as i32,
        width: width as usize,
        pixels: Pixels::Color(painter.layers.pop()?.take()),
    })
}

struct Painter<'a> {
    font: &'a Font,
    palettes: Palettes<'a>,
    /// Of the text.
    color: Color,
    transforms: Vec<Transform>,
    /// `None` hides everything.
    clips: Vec<Option<Mask>>,
    layers: Vec<Pixmap>,
    /// Layers beyond the limit, which are painted into the last one.
    skipped: usize,
    work: usize,
}

impl Painter<'_> {
    fn transform(&self) -> Transform {
        self.transforms.last().copied().unwrap_or_default()
    }

    /// Counts a pass over the whole picture. Returns `false` if there were too many.
    fn may_work(&mut self) -> bool {
        self.work += self.layers[0].data().len() / 4;
        self.work <= MAX_WORK
    }

    fn outline(&self, glyph: GlyphId) -> Option<Path> {
        let mut outline = Outline(PathBuilder::new());
        let glyph = self.font.outline_glyphs().get(glyph)?;
        glyph
            .draw(&DrawOptions::new(), DrawMemory::Scratch, &mut outline)
            .ok()?;
        outline.0.finish()
    }

    fn clip(&mut self, path: Option<Path>) {
        let mask = path.filter(|_| self.may_work()).and_then(|path| {
            let transform = self.transform();
            let mut mask = match self.clips.last() {
                Some(outer) => outer.clone()?,
                None => {
                    let mut mask = Mask::new(self.layers[0].width(), self.layers[0].height())?;
                    mask.invert();
                    mask
                }
            };
            mask.intersect_path(&path, FillRule::Winding, true, transform);
            Some(mask)
        });
        self.clips.push(mask);
    }

    fn palette(&self, index: u16, alpha: f32) -> tiny_skia::Color {
        let mut color = self.color;
        if index != TEXT_COLOR {
            let palette = self.palettes.get(0);
            let found =
                palette.and_then(|palette| palette.colors().get(usize::from(index)).copied());
            color = found.map_or(Color::TRANSPARENT, |found| Color {
                r: found.red,
                g: found.green,
                b: found.blue,
                a: found.alpha,
            });
        }
        let mut color = tiny_skia::Color::from_rgba8(color.r, color.g, color.b, color.a);
        color.apply_opacity(alpha.clamp(0.0, 1.0));
        color
    }

    fn shader(&self, brush: &Brush, transform: Transform) -> Option<Shader<'static>> {
        let stops = |stops: &[ColorStop]| -> Vec<GradientStop> {
            let stop = |stop: &ColorStop| {
                GradientStop::new(stop.offset, self.palette(stop.palette_index, stop.alpha))
            };
            stops.iter().map(stop).collect()
        };
        let place = |point: &Point<f32>| tiny_skia::Point::from_xy(point.x, point.y);
        let spread = |extend: &Extend| match extend {
            Extend::Repeat => SpreadMode::Repeat,
            Extend::Reflect => SpreadMode::Reflect,
            _ => SpreadMode::Pad,
        };
        let (shader, first) = match brush {
            Brush::Solid {
                palette_index,
                alpha,
            } => return Some(Shader::SolidColor(self.palette(*palette_index, *alpha))),
            Brush::LinearGradient {
                p0,
                p1,
                color_stops,
                extend,
            } => (
                LinearGradient::new(
                    place(p0),
                    place(p1),
                    stops(color_stops),
                    spread(extend),
                    transform,
                ),
                color_stops.last(),
            ),
            Brush::RadialGradient {
                c0,
                r0,
                c1,
                r1,
                color_stops,
                extend,
            } => (
                RadialGradient::new(
                    place(c0),
                    r0.max(0.0),
                    place(c1),
                    r1.max(0.0),
                    stops(color_stops),
                    spread(extend),
                    transform,
                ),
                color_stops.last(),
            ),
            Brush::SweepGradient {
                c0,
                start_angle,
                end_angle,
                color_stops,
                extend,
            } => (
                SweepGradient::new(
                    place(c0),
                    *start_angle,
                    *end_angle,
                    stops(color_stops),
                    spread(extend),
                    transform,
                ),
                color_stops.last(),
            ),
        };
        // Without any length, only one colour is left.
        shader.or_else(|| {
            first.map(|stop| Shader::SolidColor(self.palette(stop.palette_index, stop.alpha)))
        })
    }

    fn fill_path(
        &mut self,
        path: &Path,
        transform: Transform,
        brush: &Brush,
        brush_transform: Transform,
    ) {
        if !self.may_work() {
            return;
        }
        let clip = match self.clips.last() {
            Some(None) => return,
            Some(Some(mask)) => Some(mask),
            None => None,
        };
        let Some(shader) = self.shader(brush, brush_transform) else {
            return;
        };
        let paint = Paint {
            shader,
            ..Paint::default()
        };
        if let Some(layer) = self.layers.last_mut() {
            layer.fill_path(path, &paint, FillRule::Winding, transform, clip);
        }
    }
}

fn matrix(matrix: Matrix<f32>) -> Transform {
    Transform::from_row(
        matrix.xx, matrix.yx, matrix.xy, matrix.yy, matrix.dx, matrix.dy,
    )
}

impl PaintSink for Painter<'_> {
    fn push_transform(&mut self, transform: Matrix<f32>) {
        let next = self.transform().pre_concat(matrix(transform));
        self.transforms.push(next);
    }

    fn pop_transform(&mut self) {
        self.transforms.pop();
    }

    fn push_clip_glyph(&mut self, glyph: GlyphId) {
        let path = self.outline(glyph);
        self.clip(path);
    }

    fn push_clip_box(&mut self, clip: BoundingBox<f32>) {
        let rect = Rect::from_ltrb(clip.x_min, clip.y_min, clip.x_max, clip.y_max);
        self.clip(rect.map(PathBuilder::from_rect));
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn fill(&mut self, brush: Brush<'_>) {
        let (width, height) = (self.layers[0].width(), self.layers[0].height());
        if let Some(all) = Rect::from_xywh(0.0, 0.0, width as f32, height as f32) {
            let path = PathBuilder::from_rect(all);
            self.fill_path(&path, Transform::identity(), &brush, self.transform());
        }
    }

    fn fill_glyph(&mut self, glyph: GlyphId, own: Option<Matrix<f32>>, brush: Brush<'_>) {
        if let Some(path) = self.outline(glyph) {
            let transform = self.transform();
            // The library also applies the transform of the path to the brush.
            let inner = own.map_or(Transform::identity(), matrix);
            self.fill_path(&path, transform, &brush, inner);
        }
    }

    fn push_layer(&mut self, _: CompositeMode) {
        let size = &self.layers[0];
        match Pixmap::new(size.width(), size.height()) {
            Some(layer) if self.layers.len() < MAX_LAYERS && self.skipped == 0 => {
                self.layers.push(layer);
            }
            _ => self.skipped += 1,
        }
    }

    fn pop_layer_with_mode(&mut self, mode: CompositeMode) {
        if self.skipped > 0 {
            self.skipped -= 1;
            return;
        }
        if self.layers.len() < 2 || !self.may_work() {
            return;
        }
        let paint = PixmapPaint {
            blend_mode: blend_mode(mode),
            ..PixmapPaint::default()
        };
        if let Some(top) = self.layers.pop()
            && let Some(below) = self.layers.last_mut()
        {
            below.draw_pixmap(0, 0, top.as_ref(), &paint, Transform::identity(), None);
        }
    }
}

struct Outline(PathBuilder);

impl PathSink for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.0.quad_to(cx0, cy0, x, y);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.0.cubic_to(cx0, cy0, cx1, cy1, x, y);
    }

    fn close(&mut self) {
        self.0.close();
    }
}

fn blend_mode(mode: CompositeMode) -> BlendMode {
    match mode {
        CompositeMode::Clear => BlendMode::Clear,
        CompositeMode::Src => BlendMode::Source,
        CompositeMode::Dest => BlendMode::Destination,
        CompositeMode::DestOver => BlendMode::DestinationOver,
        CompositeMode::SrcIn => BlendMode::SourceIn,
        CompositeMode::DestIn => BlendMode::DestinationIn,
        CompositeMode::SrcOut => BlendMode::SourceOut,
        CompositeMode::DestOut => BlendMode::DestinationOut,
        CompositeMode::SrcAtop => BlendMode::SourceAtop,
        CompositeMode::DestAtop => BlendMode::DestinationAtop,
        CompositeMode::Xor => BlendMode::Xor,
        CompositeMode::Plus => BlendMode::Plus,
        CompositeMode::Screen => BlendMode::Screen,
        CompositeMode::Overlay => BlendMode::Overlay,
        CompositeMode::Darken => BlendMode::Darken,
        CompositeMode::Lighten => BlendMode::Lighten,
        CompositeMode::ColorDodge => BlendMode::ColorDodge,
        CompositeMode::ColorBurn => BlendMode::ColorBurn,
        CompositeMode::HardLight => BlendMode::HardLight,
        CompositeMode::SoftLight => BlendMode::SoftLight,
        CompositeMode::Difference => BlendMode::Difference,
        CompositeMode::Exclusion => BlendMode::Exclusion,
        CompositeMode::Multiply => BlendMode::Multiply,
        CompositeMode::HslHue => BlendMode::Hue,
        CompositeMode::HslSaturation => BlendMode::Saturation,
        CompositeMode::HslColor => BlendMode::Color,
        CompositeMode::HslLuminosity => BlendMode::Luminosity,
        _ => BlendMode::SourceOver,
    }
}
