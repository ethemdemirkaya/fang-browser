//! Draws a laid out page into a buffer of `0x00RRGGBB` pixels.

use fang_css::Color;
use fang_layout::{Item, Page, Rect};
use fang_text::{Font, Fonts};

pub struct Canvas<'a> {
    pub pixels: &'a mut [u32],
    pub width: usize,
    pub height: usize,
}

/// Paints the part of `page` that starts at `scroll`. `scale` is pixels per CSS pixel.
pub fn paint(page: &Page, fonts: &Fonts, scroll: f32, scale: f32, canvas: &mut Canvas) {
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
    let view = canvas.height as f32 / scale;
    for item in &page.items {
        match item {
            Item::Fill { rect, color } => {
                if rect.y < scroll + view && rect.y + rect.height > scroll {
                    let rect = Rect {
                        x: rect.x * scale,
                        y: (rect.y - scroll) * scale,
                        width: rect.width * scale,
                        height: rect.height * scale,
                    };
                    canvas.fill(rect, *color);
                }
            }
            Item::Text {
                x,
                baseline,
                text,
                font,
                color,
            } => {
                let y = baseline - scroll;
                if y > -font.size && y < view + 2.0 * font.size {
                    let font = Font {
                        size: font.size * scale,
                        ..*font
                    };
                    canvas.text(fonts, x * scale, y * scale, text, font, *color);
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
    /// Fills a shape given by its signed distance: negative inside, in pixels.
    fn shape(&mut self, bounds: Rect, color: Color, distance: impl Fn(f32, f32) -> f32) {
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

    /// Draws a circle outline. `gap` leaves out the part from straight up to the right.
    pub fn ring(&mut self, center: (f32, f32), radius: f32, width: f32, gap: bool, color: Color) {
        let half = width / 2.0;
        let bounds = Rect {
            x: center.0 - radius - half - 1.0,
            y: center.1 - radius - half - 1.0,
            width: 2.0 * (radius + half + 1.0),
            height: 2.0 * (radius + half + 1.0),
        };
        self.shape(bounds, color, |x, y| {
            let (dx, dy) = (x - center.0, y - center.1);
            if gap && dx > 0.0 && dy < 0.0 && -dy > dx * 0.4 {
                return f32::MAX;
            }
            (dx.hypot(dy) - radius).abs() - half
        });
    }

    pub fn fill(&mut self, rect: Rect, color: Color) {
        if color.a == 0 {
            return;
        }
        // Casts from float to integer clamp, so huge and negative values are fine.
        let left = (rect.x.round() as usize).min(self.width);
        let right = ((rect.x + rect.width).round() as usize).min(self.width);
        let top = (rect.y.round() as usize).min(self.height);
        let mut bottom = ((rect.y + rect.height).round() as usize).min(self.height);
        // Thin lines must not disappear.
        if rect.height > 0.0 && rect.y >= 0.0 && bottom == top {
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

    pub fn text(&mut self, fonts: &Fonts, x: f32, y: f32, text: &str, font: Font, color: Color) {
        let mut pen = x;
        let baseline = y.round() as i64;
        for char in text.chars() {
            if pen > self.width as f32 {
                break;
            }
            fonts.draw(font, char, |mask| {
                let left = pen.round() as i64 + i64::from(mask.left);
                let top = baseline + i64::from(mask.top);
                for (at, coverage) in mask.coverage.iter().enumerate() {
                    let px = left + (at % mask.width) as i64;
                    let py = top + (at / mask.width) as i64;
                    let inside = (0..self.width as i64).contains(&px)
                        && (0..self.height as i64).contains(&py);
                    if inside && *coverage > 0 {
                        let index = py as usize * self.width + px as usize;
                        blend(&mut self.pixels[index], color, *coverage);
                    }
                }
            });
            pen += fonts.advance(font, char);
        }
    }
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
        paint(page, &Fonts::new(), scroll, 1.0, &mut canvas);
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
        canvas.ring((10.0, 10.0), 50.0, 1.0, true, Color::WHITE);
        assert_eq!((pixels[2 * 20 + 2], pixels[7 * 20 + 7]), (0, 0xffffff));
        assert_eq!((pixels[7 * 20 + 2], pixels[7 * 20 + 1]), (0xffffff, 0));
    }

    #[test]
    fn clips_everything_outside() {
        let text = |x, baseline| Item::Text {
            x,
            baseline,
            text: "Wğ".into(),
            font: Font {
                family: Family::Sans,
                bold: false,
                italic: false,
                size: 30.0,
            },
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
