//! Draws a laid out page into a buffer of `0x00RRGGBB` pixels.

mod flat;

use fang_css::Color;
use fang_dom::NodeId;
use fang_image::Image;
use fang_layout::{Item, Page, Rect};
use fang_text::{Font, Fonts, Pixels, bidi};
pub use flat::Flat;

use std::ops::Range;
use std::sync::Arc;

pub struct Canvas<'a> {
    pub pixels: &'a mut [u32],
    pub width: usize,
    pub height: usize,
}

/// Gives out the pictures of a page.
pub trait Pictures {
    /// The pixels for drawing at about this size in device pixels, if they are available.
    fn get(&self, node: NodeId, size: (u32, u32)) -> Option<Arc<Image>>;

    /// Draws the inside of a control, if this is one. Returns whether it is. The places are in
    /// device pixels, with `scale` of them per CSS pixel.
    fn draw(&self, node: NodeId, place: Place, canvas: &mut Canvas) -> bool {
        let _ = (node, place, canvas);
        false
    }
}

/// Where a control is, and which part of it can be seen.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    pub rect: Rect,
    pub clip: Rect,
    pub scale: f32,
}

pub struct NoPictures;

impl Pictures for NoPictures {
    fn get(&self, _: NodeId, _: (u32, u32)) -> Option<Arc<Image>> {
        None
    }
}

/// The first row of the picture when `scroll` is at its top. Whole rows, so that a picture can
/// be moved instead of being painted again.
pub fn first_row(scroll: f32, scale: f32) -> f32 {
    nearest(scroll * scale)
}

/// Rounds halves up. `round` turns them away from zero, so things would jump by one row on
/// their way out of the picture.
fn nearest(at: f32) -> f32 {
    (at + 0.5).floor()
}

/// Paints the part of `page` that starts at `scroll`. `scale` is pixels per CSS pixel. A part
/// of the rows gets the same pixels as in the whole picture.
pub fn paint(
    page: &Page,
    fonts: &Fonts,
    pictures: &dyn Pictures,
    scroll: f32,
    scale: f32,
    canvas: &mut Canvas,
) {
    canvas.pixels.fill(0x00ff_ffff);
    canvas.fill(
        Rect {
            x: 0.0,
            y: 0.0,
            width: canvas.width as f32,
            height: canvas.height as f32,
        },
        page.background,
    );
    let first = first_row(scroll, scale);
    // One row more on both sides, because places are rounded.
    let (above, below) = (
        (first - 1.0) / scale,
        (first + canvas.height as f32 + 1.0) / scale,
    );
    for item in &page.items {
        match item {
            Item::Fill { rect, color } => {
                if rect.y < below && rect.y + rect.height > above {
                    let rect = Rect {
                        x: rect.x * scale,
                        y: rect.y * scale - first,
                        width: rect.width * scale,
                        height: rect.height * scale,
                    };
                    canvas.fill(rect, *color);
                }
            }
            Item::Image { rect, clip, node } => {
                if clip.y < below && clip.y + clip.height > above {
                    let scaled = |rect: &Rect| Rect {
                        x: rect.x * scale,
                        y: rect.y * scale - first,
                        width: rect.width * scale,
                        height: rect.height * scale,
                    };
                    let (rect, clip) = (scaled(rect), scaled(clip));
                    if pictures.draw(*node, Place { rect, clip, scale }, canvas) {
                        continue;
                    }
                    let size = (rect.width.ceil() as u32, rect.height.ceil() as u32);
                    if size.0 > 0
                        && size.1 > 0
                        && let Some(image) = pictures.get(*node, size)
                    {
                        canvas.picture(rect, clip, &image);
                    }
                }
            }
            Item::Text {
                x,
                baseline,
                text,
                font,
                color,
            } => {
                if *baseline > above - font.size && *baseline < below + 2.0 * font.size {
                    let place = (x * scale, baseline * scale - first);
                    let font = font.scaled(scale);
                    canvas.run(fonts, place, text, font, *color, canvas.columns());
                }
            }
        }
    }
}

fn blend(pixel: &mut u32, color: Color, coverage: u8) {
    let alpha = u32::from(color.a) * u32::from(coverage) / 255;
    let mix = |shift: u32, new: u8| {
        let old = (*pixel >> shift) & 0xff;
        ((old * (255 - alpha) + u32::from(new) * alpha + 127) / 255) << shift
    };
    *pixel = mix(16, color.r) | mix(8, color.g) | mix(0, color.b);
}

impl Canvas<'_> {
    /// Mixes what was here before into the pixels: at 0 only `old` is seen, at 1 none of it.
    /// `old` has the same rows, beginning with `top`.
    pub fn fade_from(&mut self, old: &[u32], top: usize, part: f32) {
        let new = (part.clamp(0.0, 1.0) * 256.0) as u32;
        let from = (top * self.width).min(self.pixels.len());
        for (pixel, old) in self.pixels[from..].iter_mut().zip(old) {
            // Red and blue at once, because there is room between them.
            let mix = |now: u32, old: u32| {
                ((now & 0xff_00ff) * new + (old & 0xff_00ff) * (256 - new)) >> 8
            };
            let green = mix(*pixel >> 8, old >> 8) & 0xff;
            *pixel = (mix(*pixel, *old) & 0xff_00ff) | green << 8;
        }
    }

    /// Draws only inside `clip`. `draw` gets a smaller canvas and the place of its corner.
    pub fn inside(&mut self, clip: Rect, draw: impl FnOnce(&mut Canvas, (f32, f32))) {
        let left = (clip.x.floor() as usize).min(self.width);
        let right = ((clip.x + clip.width).ceil() as usize).clamp(left, self.width);
        let top = (clip.y.floor() as usize).min(self.height);
        let bottom = ((clip.y + clip.height).ceil() as usize).clamp(top, self.height);
        if left == right || top == bottom {
            return;
        }
        let row = |y: usize| y * self.width + left..y * self.width + right;
        let mut part = Vec::with_capacity((right - left) * (bottom - top));
        for y in top..bottom {
            part.extend_from_slice(&self.pixels[row(y)]);
        }
        let mut canvas = Canvas {
            pixels: &mut part,
            width: right - left,
            height: bottom - top,
        };
        draw(&mut canvas, (left as f32, top as f32));
        for (y, pixels) in (top..bottom).zip(part.chunks_exact(right - left)) {
            self.pixels[row(y)].copy_from_slice(pixels);
        }
    }

    /// Fills a shape given by its signed distance: negative inside, in pixels.
    fn shape(&mut self, bounds: Rect, color: Color, distance: impl Fn(f32, f32) -> f32) {
        if color.a == 0 {
            return;
        }
        let left = (bounds.x.floor() as usize).min(self.width);
        let right = ((bounds.x + bounds.width).ceil() as usize).min(self.width);
        let top = (bounds.y.floor() as usize).min(self.height);
        let bottom = ((bounds.y + bounds.height).ceil() as usize).min(self.height);
        for y in top..bottom {
            for x in left..right {
                let inside = 0.5 - distance(x as f32 + 0.5, y as f32 + 0.5);
                if inside > 0.0 {
                    let coverage = (inside.min(1.0) * 255.0) as u8;
                    blend(&mut self.pixels[y * self.width + x], color, coverage);
                }
            }
        }
    }

    /// Fills a rectangle with round corners and smooth edges.
    pub fn rounded(&mut self, rect: Rect, radius: f32, color: Color) {
        let (half_w, half_h) = (rect.width / 2.0, rect.height / 2.0);
        let (cx, cy) = (rect.x + half_w, rect.y + half_h);
        let radius = radius.min(half_w).min(half_h);
        self.shape(rect, color, |x, y| {
            let dx = (x - cx).abs() - half_w + radius;
            let dy = (y - cy).abs() - half_h + radius;
            dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius
        });
    }

    /// Draws a line with round ends.
    pub fn line(&mut self, from: (f32, f32), to: (f32, f32), width: f32, color: Color) {
        let half = width / 2.0;
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let length = (dx * dx + dy * dy).max(f32::EPSILON);
        let bounds = Rect {
            x: from.0.min(to.0) - half - 1.0,
            y: from.1.min(to.1) - half - 1.0,
            width: dx.abs() + width + 2.0,
            height: dy.abs() + width + 2.0,
        };
        self.shape(bounds, color, |x, y| {
            let along = ((x - from.0) * dx + (y - from.1) * dy) / length;
            let along = along.clamp(0.0, 1.0);
            (x - from.0 - along * dx).hypot(y - from.1 - along * dy) - half
        });
    }

    /// Draws a circle outline, or only the part that starts at the first angle and is as long as
    /// the second one. 0 is right, a quarter turn is down.
    pub fn ring(
        &mut self,
        center: (f32, f32),
        radius: f32,
        width: f32,
        part: Option<(f32, f32)>,
        color: Color,
    ) {
        let half = width / 2.0;
        let bounds = Rect {
            x: center.0 - radius - half - 1.0,
            y: center.1 - radius - half - 1.0,
            width: 2.0 * (radius + half + 1.0),
            height: 2.0 * (radius + half + 1.0),
        };
        self.shape(bounds, color, |x, y| {
            let (dx, dy) = (x - center.0, y - center.1);
            if let Some((start, length)) = part
                && (dy.atan2(dx) - start).rem_euclid(std::f32::consts::TAU) > length
            {
                // Round ends.
                let to_end = |angle: f32| {
                    (dx - radius * angle.cos()).hypot(dy - radius * angle.sin()) - half
                };
                return to_end(start).min(to_end(start + length));
            }
            (dx.hypot(dy) - radius).abs() - half
        });
    }

    /// Fills closed outlines around `center`, with `scale` pixels per unit.
    /// Areas inside an even number of outlines stay empty.
    pub fn outlines(
        &mut self,
        outlines: &[&[(i8, i8)]],
        center: (f32, f32),
        scale: f32,
        color: Color,
    ) {
        const ROWS: usize = 5;
        let place = |(x, y): (i8, i8)| {
            let (x, y) = (f32::from(x), f32::from(y));
            (center.0 + x * scale, center.1 + y * scale)
        };
        let reach = 128.0 * scale;
        let left = ((center.0 - reach).floor() as usize).min(self.width);
        let right = ((center.0 + reach).ceil() as usize).min(self.width);
        let top = ((center.1 - reach).floor() as usize).min(self.height);
        let bottom = ((center.1 + reach).ceil() as usize).min(self.height);
        let mut coverage = vec![0.0f32; right - left];
        let mut crossings = Vec::new();
        for y in top..bottom {
            coverage.fill(0.0);
            for row in 0..ROWS {
                let at = y as f32 + (row as f32 + 0.5) / ROWS as f32;
                crossings.clear();
                for outline in outlines {
                    let next = outline.iter().cycle().skip(1);
                    for (from, to) in outline.iter().zip(next) {
                        let (from, to) = (place(*from), place(*to));
                        if (from.1 <= at) != (to.1 <= at) {
                            let part = (at - from.1) / (to.1 - from.1);
                            crossings.push(from.0 + part * (to.0 - from.0) - left as f32);
                        }
                    }
                }
                crossings.sort_unstable_by(f32::total_cmp);
                for span in crossings.as_chunks::<2>().0 {
                    let end = (span[1].ceil() as usize).min(coverage.len());
                    let start = (span[0] as usize).min(end);
                    for (x, covered) in coverage[start..end].iter_mut().enumerate() {
                        let x = (start + x) as f32;
                        *covered += (span[1].min(x + 1.0) - span[0].max(x)).max(0.0);
                    }
                }
            }
            let pixels = &mut self.pixels[y * self.width + left..];
            for (pixel, covered) in pixels.iter_mut().zip(&coverage) {
                if *covered > 0.0 {
                    let covered = (covered / ROWS as f32).min(1.0);
                    blend(pixel, color, (covered * 255.0).round() as u8);
                }
            }
        }
    }

    /// Stretches a picture to `rect` and draws the part inside `clip`.
    pub fn picture(&mut self, rect: Rect, clip: Rect, image: &Image) {
        // Pages can ask for any size, so keep the numbers small enough to calculate with.
        let edges = |start: f32, size: f32| {
            let start = nearest(start).clamp(-1e9, 1e9) as i64;
            (start, start + size.round().clamp(1.0, 1e9) as i64)
        };
        let (left, right) = edges(rect.x, rect.width);
        let (top, bottom) = edges(rect.y, rect.height);
        let (clip_left, clip_right) = edges(clip.x, clip.width);
        let (clip_top, clip_bottom) = edges(clip.y, clip.height);
        let visible = |from: i64, to: i64, size: usize| {
            let from = from.clamp(0, size as i64);
            from..to.clamp(from, size as i64)
        };
        let columns = visible(left.max(clip_left), right.min(clip_right), self.width);
        let rows = visible(top.max(clip_top), bottom.min(clip_bottom), self.height);
        let (width, height) = (i64::from(image.width), i64::from(image.height));
        // Place in the picture in 1/256 pixels, from the middle of a screen pixel.
        let place = |at: i64, start: i64, end: i64, size: i64| {
            let place = ((at - start) * 2 + 1) * size * 128 / (end - start) - 128;
            let place = place.clamp(0, (size - 1) * 256);
            let first = place / 256;
            (first, (first + 1).min(size - 1), (place % 256) as u32)
        };
        for y in rows {
            let (y0, y1, down) = place(y, top, bottom, height);
            for x in columns.clone() {
                let (x0, x1, across) = place(x, left, right, width);
                let corner = |x: i64, y: i64| &image.pixels[((y * width + x) * 4) as usize..][..4];
                let corners = [
                    corner(x0, y0),
                    corner(x1, y0),
                    corner(x0, y1),
                    corner(x1, y1),
                ];
                let mixed: [u32; 4] = std::array::from_fn(|channel| {
                    let row = |a: &[u8], b: &[u8]| {
                        u32::from(a[channel]) * (256 - across) + u32::from(b[channel]) * across
                    };
                    let (upper, lower) = (row(corners[0], corners[1]), row(corners[2], corners[3]));
                    (upper * (256 - down) + lower * down + (1 << 15)) >> 16
                });
                let pixel = &mut self.pixels[y as usize * self.width + x as usize];
                let over = |channel: usize, shift: u32| {
                    let old = (*pixel >> shift) & 0xff;
                    let new = mixed[channel] + (old * (255 - mixed[3]) + 127) / 255;
                    new.min(255) << shift
                };
                *pixel = over(0, 16) | over(1, 8) | over(2, 0);
            }
        }
    }

    pub fn fill(&mut self, rect: Rect, color: Color) {
        if color.a == 0 {
            return;
        }
        // Casts from float to integer clamp, so huge and negative values are fine.
        let left = (rect.x.round() as usize).min(self.width);
        let right = ((rect.x + rect.width).round() as usize).min(self.width);
        let top = (nearest(rect.y) as usize).min(self.height);
        let mut bottom = (nearest(rect.y + rect.height) as usize).min(self.height);
        // Thin lines must not disappear.
        if rect.height > 0.0 && nearest(rect.y) >= 0.0 && bottom == top {
            bottom = (top + 1).min(self.height);
        }
        for y in top..bottom {
            let row = y * self.width;
            for pixel in self.pixels[row..][..self.width][..right]
                .iter_mut()
                .skip(left)
            {
                blend(pixel, color, 255);
            }
        }
    }

    /// Draws text of any direction, starting at the left.
    pub fn text(&mut self, fonts: &Fonts, x: f32, y: f32, text: &str, font: Font, color: Color) {
        let mut pen = x;
        for (part, rtl) in bidi::runs(text) {
            let font = Font { rtl, ..font };
            self.run(fonts, (pen, y), part, font, color, self.columns());
            pen += fonts.width(font, part);
        }
    }

    /// Draws the text of a page item, but only between two columns.
    pub fn part_of_text(
        &mut self,
        fonts: &Fonts,
        (x, y): (f32, f32),
        text: &str,
        font: Font,
        color: Color,
        columns: Range<f32>,
    ) {
        let all = self.columns();
        let from = (columns.start.round() as usize).min(all.end);
        let to = (columns.end.round() as usize).clamp(from, all.end);
        self.run(fonts, (x, y), text, font, color, from..to);
    }

    fn columns(&self) -> Range<usize> {
        0..self.width
    }

    /// Draws text that has a single direction.
    fn run(
        &mut self,
        fonts: &Fonts,
        (x, y): (f32, f32),
        text: &str,
        font: Font,
        color: Color,
        columns: Range<usize>,
    ) {
        let table = contrast(color);
        let area = columns.start as f32..columns.end as f32;
        fonts.draw(font, text, (x, y), color, area, |left, top, bitmap| {
            let (width, height) = (self.width as i64, self.height as i64);
            let (left, top) = (i64::from(left), i64::from(top));
            let bytes = match &bitmap.pixels {
                Pixels::Mask(_) => 1,
                Pixels::Color(_) => 4,
            };
            let (Pixels::Mask(data) | Pixels::Color(data)) = &bitmap.pixels;
            // Columns of the glyph that are wanted.
            let inside = |column: usize, least: usize| {
                (column as i64 - left).clamp(least as i64, bitmap.width as i64) as usize
            };
            let from = inside(columns.start, 0);
            let to = inside(columns.end, from);
            for (row, line) in data.chunks_exact(bitmap.width * bytes).enumerate() {
                let y = top + row as i64;
                if !(0..height).contains(&y) || from == to {
                    continue;
                }
                let start = (y * width + left + from as i64) as usize;
                let pixels = &mut self.pixels[start..][..to - from];
                let line = &line[from * bytes..to * bytes];
                if bytes == 1 {
                    for (pixel, coverage) in pixels.iter_mut().zip(line) {
                        if *coverage > 0 {
                            blend(pixel, color, table[usize::from(*coverage)]);
                        }
                    }
                } else {
                    for (pixel, [r, g, b, a]) in pixels.iter_mut().zip(line.as_chunks().0) {
                        let over = |shift: u32, new: u8| {
                            let old = (*pixel >> shift) & 0xff;
                            let new = u32::from(new) + (old * (255 - u32::from(*a)) + 127) / 255;
                            new.min(255) << shift
                        };
                        *pixel = over(16, *r) | over(8, *g) | over(0, *b);
                    }
                }
            }
        });
    }
}

/// How strongly a partly covered pixel is painted. Equal steps of colour values are not equal
/// steps for the eye, so bright text needs more than dark text. The formulas and numbers are
/// those of DirectWrite, for a gamma of 1.8 and a contrast of 1.
fn contrast(color: Color) -> [u8; 256] {
    let (r, g, b) = (f32::from(color.r), f32::from(color.g), f32::from(color.b));
    let light = (0.3 * r + 0.59 * g + 0.11 * b) / 255.0;
    let contrast = (3.0 - 4.0 * light).clamp(0.0, 1.0);
    std::array::from_fn(|at| {
        let alpha = at as f32 / 255.0;
        let alpha = alpha * (contrast + 1.0) / (alpha * contrast + 1.0);
        let bend = (0.1469 * light - 0.8911) * alpha + 1.4644 * light - 0.3234;
        let alpha = alpha + alpha * (1.0 - alpha) * bend;
        (alpha.clamp(0.0, 1.0) * 255.0).round() as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fang_css::Family;

    fn page(items: Vec<Item>) -> Page {
        Page {
            height: 100.0,
            background: Color::WHITE,
            items,
            links: Vec::new(),
        }
    }

    fn render(page: &Page, scroll: f32) -> Vec<u32> {
        let mut pixels = vec![0; 40 * 20];
        let mut canvas = Canvas {
            pixels: &mut pixels,
            width: 40,
            height: 20,
        };
        paint(page, &Fonts::new(), &NoPictures, scroll, 1.0, &mut canvas);
        pixels
    }

    fn fill(x: f32, y: f32, width: f32, height: f32, color: Color) -> Item {
        Item::Fill {
            rect: Rect {
                x,
                y,
                width,
                height,
            },
            color,
        }
    }

    #[test]
    fn fills_blends_and_scrolls() {
        let red = Color::rgb(0xff0000);
        let found = render(&page(vec![fill(1.0, 12.0, 2.0, 1.0, red)]), 10.0);
        assert_eq!(&found[80..84], [0xffffff, 0xff0000, 0xff0000, 0xffffff]);
        assert_eq!(found.iter().filter(|pixel| **pixel != 0xffffff).count(), 2);
        let half = Color {
            a: 128,
            ..Color::BLACK
        };
        assert_eq!(
            render(&page(vec![fill(0.0, 0.0, 1.0, 1.0, half)]), 0.0)[0],
            0x7f7f7f
        );
    }

    #[test]
    fn draws_smooth_shapes() {
        let mut pixels = vec![0; 400];
        let mut canvas = Canvas {
            pixels: &mut pixels,
            width: 20,
            height: 20,
        };
        let square = Rect {
            x: 2.0,
            y: 2.0,
            width: 10.0,
            height: 10.0,
        };
        canvas.rounded(square, 4.0, Color::WHITE);
        canvas.line((-5.0, 15.0), (50.0, 15.0), 1.0, Color::WHITE);
        canvas.ring((10.0, 10.0), 50.0, 1.0, Some((0.0, 1.0)), Color::WHITE);
        assert_eq!((pixels[2 * 20 + 2], pixels[7 * 20 + 7]), (0, 0xffffff));
        assert_eq!((pixels[7 * 20 + 2], pixels[7 * 20 + 1]), (0xffffff, 0));
    }

    #[test]
    fn draws_only_inside() {
        let mut pixels = vec![0; 100];
        let mut canvas = Canvas {
            pixels: &mut pixels,
            width: 10,
            height: 10,
        };
        let clip = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        let all = clip(-100.0, -100.0, 200.0, 200.0);
        canvas.inside(clip(2.0, -3.0, 3.0, 5.0), |canvas, corner| {
            assert_eq!((canvas.width, canvas.height, corner), (3, 2, (2.0, 0.0)));
            canvas.fill(all, Color::WHITE);
        });
        for area in [clip(20.0, 0.0, 5.0, 5.0), clip(f32::NAN, 0.0, -5.0, 5.0)] {
            canvas.inside(area, |_, _| panic!("nothing to draw"));
        }
        assert_eq!(pixels.iter().filter(|pixel| **pixel != 0).count(), 6);
        assert_eq!((pixels[2], pixels[14], pixels[15]), (0xffffff, 0xffffff, 0));
    }

    #[test]
    fn fades_from_what_was_there() {
        let mut pixels = [0xff_8040, 0, 0x10_2030, 0xffffff];
        let mut canvas = Canvas {
            pixels: &mut pixels,
            width: 1,
            height: 4,
        };
        let old = [0xffffff, 0x10_2030, 0];
        canvas.fade_from(&old, 1, 0.0);
        assert_eq!(canvas.pixels, [0xff_8040, 0xffffff, 0x10_2030, 0]);
        canvas.fade_from(&[0xffffff; 3], 1, 1.0);
        assert_eq!(canvas.pixels, [0xff_8040, 0xffffff, 0x10_2030, 0]);
        canvas.fade_from(&[0, 0, 0xff_0080], 1, 0.5);
        assert_eq!(canvas.pixels, [0xff_8040, 0x7f_7f7f, 0x08_1018, 0x7f_0040]);
    }

    #[test]
    fn draws_a_part_of_a_ring() {
        let ring = |part| {
            let mut pixels = vec![0; 21 * 21];
            let mut canvas = Canvas {
                pixels: &mut pixels,
                width: 21,
                height: 21,
            };
            canvas.ring((10.5, 10.5), 8.0, 3.0, part, Color::WHITE);
            // Right, bottom, left, top.
            [(18, 10), (10, 18), (2, 10), (10, 2)].map(|(x, y)| pixels[y * 21 + x] != 0)
        };
        use std::f32::consts::PI;
        assert_eq!(ring(None), [true; 4]);
        // Three quarters, each time starting after another one.
        assert_eq!(ring(Some((PI * 0.25, PI * 1.5))), [false, true, true, true]);
        assert_eq!(ring(Some((PI * 0.75, PI * 1.5))), [true, false, true, true]);
        assert_eq!(ring(Some((PI * 1.25, PI * 1.5))), [true, true, false, true]);
    }

    #[test]
    fn draws_pictures() {
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        let draw = |place: Rect, clip: Rect, pixels: &[u8]| {
            let mut out = vec![0xffffff; 16];
            let image = Image {
                width: 2,
                height: 1,
                pixels: pixels.into(),
                complete: true,
            };
            let mut canvas = Canvas {
                pixels: &mut out,
                width: 8,
                height: 2,
            };
            canvas.picture(place, clip, &image);
            out
        };
        // Red, and half transparent black.
        let pixels = [255, 0, 0, 255, 0, 0, 0, 128];
        let place = rect(1.0, 0.0, 2.0, 1.0);
        assert_eq!(
            draw(place, place, &pixels)[..4],
            [0xffffff, 0xff0000, 0x7f7f7f, 0xffffff]
        );
        // Stretched pictures get smooth, and the clip cuts them.
        let place = rect(-2.0, 0.0, 8.0, 5.0);
        let found = draw(
            place,
            rect(0.0, 1.0, 4.0, 1.0),
            &[0, 0, 0, 255, 255, 255, 255, 255],
        );
        assert_eq!(found[..8], [0xffffff; 8]);
        assert!(found[8] < found[9] && found[9] < found[10] && found[10] < found[11]);
        assert_eq!(found[12], 0xffffff);
        let huge = rect(-1e30, -1e30, 3e30, 3e30);
        draw(huge, huge, &pixels);
    }

    #[test]
    fn fills_outlines_with_holes() {
        let mut pixels = vec![0; 400];
        let mut canvas = Canvas {
            pixels: &mut pixels,
            width: 20,
            height: 20,
        };
        let outside: &[_] = &[(-60, -60), (60, -60), (60, 60), (-60, 60)];
        let hole: &[_] = &[(-20, -20), (-20, 20), (20, 20), (20, -20)];
        canvas.outlines(&[outside, hole], (10.0, 10.0), 0.1, Color::WHITE);
        let at = |x: usize, y: usize| pixels[y * 20 + x];
        assert_eq!((at(3, 10), at(4, 10), at(7, 10)), (0, 0xffffff, 0xffffff));
        assert_eq!((at(8, 10), at(11, 10), at(12, 10)), (0, 0, 0xffffff));
        assert_eq!((at(10, 3), at(10, 4), at(15, 15)), (0, 0xffffff, 0xffffff));

        let mut canvas = Canvas {
            pixels: &mut pixels,
            width: 20,
            height: 20,
        };
        canvas.outlines(&[outside], (10.25, 10.0), 0.1, Color::WHITE);
        assert_eq!(pixels[10 * 20 + 16], 0x404040);
    }

    #[test]
    fn clips_everything_outside() {
        let mut pixels = vec![0; 400];
        let mut canvas = Canvas {
            pixels: &mut pixels,
            width: 20,
            height: 20,
        };
        let square: &[_] = &[(-100, -100), (100, -100), (100, 100), (-100, 100)];
        for center in [(-50.0, 5.0), (0.0, 0.0), (20.0, 20.0), (90.0, 90.0)] {
            canvas.outlines(&[square], center, 0.2, Color::WHITE);
        }
        assert_eq!((pixels[0], pixels[399]), (0xffffff, 0xffffff));

        let text = |x, baseline| Item::Text {
            x,
            baseline,
            text: "Wğ".into(),
            font: Font::new(Family::Sans, 30.0),
            color: Color::BLACK,
        };
        let huge = 1e30;
        render(
            &page(vec![
                fill(-huge, -huge, 3.0 * huge, 3.0 * huge, Color::BLACK),
                fill(f32::NAN, 0.0, f32::INFINITY, 5.0, Color::BLACK),
                fill(50.0, 0.0, 5.0, 5.0, Color::BLACK),
                text(-10.0, 5.0),
                text(35.0, 25.0),
            ]),
            0.0,
        );
    }
}
