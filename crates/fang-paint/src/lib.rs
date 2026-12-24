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
    fn fill(&mut self, rect: Rect, color: Color) {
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

    fn text(&mut self, fonts: &Fonts, x: f32, y: f32, text: &str, font: Font, color: Color) {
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
