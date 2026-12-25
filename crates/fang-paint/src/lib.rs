//! Draws a laid out page into a buffer of `0x00RRGGBB` pixels.

mod blur;
mod flat;
mod gradient;
mod painter;
mod shape;
#[cfg(test)]
mod tests;

use fang_css::Color;
use fang_dom::NodeId;
use fang_image::Image;
use fang_layout::{Page, Rect};
use fang_text::{Font, Fonts, Pixels, bidi};
pub use flat::Flat;
use painter::{Painter, View};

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

    /// The same for a picture behind a box.
    fn background(&self, url: &str, size: (u32, u32)) -> Option<Arc<Image>> {
        let _ = (url, size);
        None
    }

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
/// of the rows gets the same pixels as in the whole picture, unless something on the page stays
/// in the window, see [`Page::moves_with_view`].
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
    let view = View {
        scale,
        shift: (0.0, 0.0),
        corner: (0.0, first_row(scroll, scale)),
        window: first_row(scroll, scale),
        clip: painter::EVERYWHERE,
    };
    let painter = Painter::new(page, fonts, pictures, canvas);
    painter.items(0..page.items.len(), None, view, canvas, 0);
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
        let edge = |at: f32| nearest(at).clamp(-1e9, 1e9) as i64;
        let (clip_left, clip_right) = (edge(clip.x), edge(clip.x + clip.width));
        let (clip_top, clip_bottom) = (edge(clip.y), edge(clip.y + clip.height));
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
        let left = left.min(right);
        for y in top..bottom {
            let row = &mut self.pixels[y * self.width..][left..right];
            if color.a == 255 {
                row.fill(u32::from_be_bytes([0, color.r, color.g, color.b]));
            } else {
                row.iter_mut().for_each(|pixel| blend(pixel, color, 255));
            }
        }
    }

    /// Draws text of any direction, starting at the left.
    pub fn text(&mut self, fonts: &Fonts, x: f32, y: f32, text: &str, font: Font, color: Color) {
        let mut pen = x;
        for (part, rtl) in bidi::runs(text) {
            let font = Font { rtl, ..font };
            self.run(fonts, (pen, y), part, font, color, self.whole());
            pen += fonts.width(font, part);
        }
    }

    /// Draws the text of a page item, but only the part inside `area`.
    pub fn part_of_text(
        &mut self,
        fonts: &Fonts,
        (x, y): (f32, f32),
        text: &str,
        font: Font,
        color: Color,
        area: Rect,
    ) {
        let area = self.pixels_in(area);
        self.run(fonts, (x, y), text, font, color, area);
    }

    /// All columns and rows.
    fn whole(&self) -> (Range<usize>, Range<usize>) {
        (0..self.width, 0..self.height)
    }

    /// The columns and rows of an area.
    fn pixels_in(&self, area: Rect) -> (Range<usize>, Range<usize>) {
        let range = |start: f32, size: f32, end: usize| {
            let from = (nearest(start) as usize).min(end);
            from..(nearest(start + size) as usize).clamp(from, end)
        };
        (
            range(area.x, area.width, self.width),
            range(area.y, area.height, self.height),
        )
    }

    /// Draws text that has a single direction.
    fn run(
        &mut self,
        fonts: &Fonts,
        (x, y): (f32, f32),
        text: &str,
        font: Font,
        color: Color,
        (columns, rows): (Range<usize>, Range<usize>),
    ) {
        let table = contrast(color);
        let area = columns.start as f32..columns.end as f32;
        fonts.draw(font, text, (x, y), color, area, |left, top, bitmap| {
            let width = self.width as i64;
            let rows = rows.start as i64..rows.end as i64;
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
                if !rows.contains(&y) || from == to {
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
