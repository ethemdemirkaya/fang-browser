//! Pages about a problem, like a server that does not answer. The browser process draws them
//! itself, so they also work when no page process does.

use crate::page::{Loaded, Problem};
use crate::strings::strings;
use fang_css::{Color, Family};
use fang_layout::Rect;
use fang_paint::Canvas;
use fang_text::{Font, Fonts};

const BACKGROUND: Color = Color::rgb(0xffffff);
const TEXT: Color = Color::rgb(0x202020);
const DIM: Color = Color::rgb(0x555555);
const BUTTON: Color = Color::rgb(0x2b5bd7);
const OTHER_BUTTON: Color = Color::rgb(0x5f6368);
const WARNING: Color = Color::rgb(0xb3261e);
const BUTTON_HEIGHT: f32 = 36.0;

pub struct Notice<'a> {
    pub title: &'a str,
    pub lines: Vec<String>,
    /// The first one is what most people want.
    pub buttons: Vec<&'a str>,
}

pub fn font(size: f32, bold: bool) -> Font {
    Font {
        weight: if bold { 700 } else { 400 },
        ..Font::new(Family::System, size)
    }
}

/// Breaks a text into lines. Words that are too long, like addresses, are cut.
pub fn wrap(fonts: &Fonts, font: Font, text: &str, width: f32) -> Vec<String> {
    let (mut lines, mut line, mut used) = (Vec::new(), String::new(), 0.0);
    for word in text.split_inclusive(' ') {
        let word_width = fonts.width(font, word.trim_end());
        if !line.is_empty() && used + word_width > width {
            lines.push(std::mem::take(&mut line));
            used = 0.0;
        }
        let mut start = 0;
        for (end, advance) in fonts.clusters(font, word) {
            let part = &word[start..end];
            if !line.is_empty() && used + advance > width && part != " " {
                lines.push(std::mem::take(&mut line));
                used = 0.0;
            }
            line.push_str(part);
            start = end;
            used += advance;
        }
    }
    lines.push(line);
    lines
}

impl Notice<'static> {
    /// What to show instead of a page, or over a page that hangs.
    pub fn of(page: &Loaded) -> Option<Self> {
        let text = strings();
        let detail = |text: &str| text.to_owned();
        let (title, detail) = match &page.problem {
            Some(Problem::Load(why)) => (text.load_failed, detail(why)),
            Some(Problem::Insecure(_)) => (text.insecure, detail(text.insecure_detail)),
            Some(Problem::Unsupported(kind)) => {
                (text.unsupported, format!("{} {kind}", text.file_type))
            }
            Some(Problem::Crashed) => (text.crashed, detail(text.crashed_detail)),
            Some(Problem::Sandbox(why)) => {
                (text.no_sandbox, format!("{} {why}", text.no_sandbox_detail))
            }
            Some(Problem::Resend(true)) => (text.resend, detail(text.resend_detail)),
            Some(Problem::Resend(false)) => (text.resend, detail(text.resend_forgotten)),
            None if page.is_hung() => (text.hung, detail(text.hung_detail)),
            None => return None,
        };
        let (url, buttons) = match &page.problem {
            Some(Problem::Insecure(url)) => (url, vec![text.go_back, text.continue_insecure]),
            Some(Problem::Resend(true)) => (&page.url, vec![text.send_again]),
            Some(_) => (&page.url, vec![text.reload]),
            None => (&page.url, vec![text.stop_page]),
        };
        Some(Self {
            title,
            lines: vec![url.as_str().to_owned(), detail],
            buttons,
        })
    }
}

impl Notice<'_> {
    /// The lines with their font and baseline, and the buttons. In logical pixels.
    fn place(&self, fonts: &Fonts, (width, height): (f32, f32)) -> (Vec<Line>, Vec<Rect>) {
        let left = (width * 0.2).min(200.0);
        let room = (width - 2.0 * left).max(50.0);
        let mut y = height * 0.15;
        let mut placed = Vec::new();
        let mut add = |text: &str, font: Font, color: Color| {
            for text in wrap(fonts, font, text, room).into_iter().take(6) {
                y += font.size * 1.5;
                placed.push((text, left, y, font, color));
            }
            y += 10.0;
        };
        add(self.title, font(26.0, true), TEXT);
        for line in &self.lines {
            add(line, font(15.0, false), DIM);
        }
        let (mut x, mut y) = (left, y + 14.0);
        let buttons = self.buttons.iter().map(|button| {
            let width = fonts.width(font(15.0, false), button) + 36.0;
            // Below each other in a narrow window.
            if x > left && x + width > left + room {
                (x, y) = (left, y + BUTTON_HEIGHT + 10.0);
            }
            let area = Rect {
                x,
                y,
                width,
                height: BUTTON_HEIGHT,
            };
            x += width + 12.0;
            area
        });
        (placed, buttons.collect())
    }

    /// The number of the button at a position.
    pub fn over_button(
        &self,
        fonts: &Fonts,
        size: (f32, f32),
        (x, y): (f32, f32),
    ) -> Option<usize> {
        let (_, buttons) = self.place(fonts, size);
        buttons.iter().position(|button| button.contains(x, y))
    }

    pub fn draw(&self, fonts: &Fonts, canvas: &mut Canvas, scale: f32) {
        canvas.pixels.fill(0x00ff_ffff);
        let size = (canvas.width as f32 / scale, canvas.height as f32 / scale);
        let (lines, buttons) = self.place(fonts, size);
        for (text, x, y, font, color) in lines {
            draw_text(fonts, canvas, scale, (&text, x, y, font, color));
        }
        for (index, (label, button)) in self.buttons.iter().zip(buttons).enumerate() {
            let area = Rect {
                x: button.x * scale,
                y: button.y * scale,
                width: button.width * scale,
                height: button.height * scale,
            };
            let color = if index == 0 { BUTTON } else { OTHER_BUTTON };
            canvas.rounded(area, 6.0 * scale, color);
            let place = (button.x + 18.0, button.y + 23.5);
            let label = (*label, place.0, place.1, font(15.0, false), BACKGROUND);
            draw_text(fonts, canvas, scale, label);
        }
    }
}

type Line = (String, f32, f32, Font, Color);

fn draw_text(
    fonts: &Fonts,
    canvas: &mut Canvas,
    scale: f32,
    (text, x, y, mut font, color): (&str, f32, f32, Font, Color),
) {
    font.size *= scale;
    canvas.text(fonts, x * scale, y * scale, text, font, color);
}

/// A red line at the bottom of the page area.
pub fn warn(text: &str, fonts: &Fonts, canvas: &mut Canvas, scale: f32) {
    let (width, height) = (canvas.width as f32, canvas.height as f32);
    let bar = Rect {
        x: 0.0,
        y: height - 26.0 * scale,
        width,
        height: 26.0 * scale,
    };
    canvas.fill(bar, WARNING);
    let line = (
        text,
        12.0,
        height / scale - 8.0,
        font(13.0, true),
        BACKGROUND,
    );
    draw_text(fonts, canvas, scale, line);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breaks_long_texts() {
        let fonts = Fonts::new();
        let font = font(15.0, false);
        let text = format!("one two three {}", "x".repeat(100));
        let lines = wrap(&fonts, font, &text, 100.0);
        assert!(lines.len() > 5);
        assert_eq!(lines.concat(), text);
        for line in &lines {
            assert!(fonts.width(font, line.trim_end()) <= 100.0, "{line}");
        }
    }

    #[test]
    fn has_a_button_that_fits() {
        let notice = Notice {
            title: "Problem",
            lines: vec!["https://a.test/".into()],
            buttons: vec!["Back", "Go on"],
        };
        let fonts = Fonts::new();
        for size in [(1100.0, 700.0), (100.0, 50.0)] {
            let (_, buttons) = notice.place(&fonts, size);
            for (index, button) in buttons.into_iter().enumerate() {
                let middle = (button.x + 5.0, button.y + 5.0);
                assert_eq!(notice.over_button(&fonts, size, middle), Some(index));
            }
            assert_eq!(notice.over_button(&fonts, size, (0.0, 0.0)), None);
        }
    }
}
