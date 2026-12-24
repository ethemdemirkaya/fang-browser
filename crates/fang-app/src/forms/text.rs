//! Where the letters of a text field are.

use fang_layout::Rect;
use fang_text::{Font, Fonts};
use std::borrow::Cow;
use std::ops::Range;

/// Shown for every character of a password.
const DOT: char = '•';
/// A tab moves on to the next multiple of so many spaces.
const TAB: f32 = 8.0;

/// Text of a field as it looks.
pub struct Text<'a> {
    pub text: Cow<'a, str>,
    pub secret: bool,
    pub font: Font,
    pub fonts: &'a Fonts,
}

impl Text<'_> {
    fn advance(&self, char: char, x: f32) -> f32 {
        if self.secret {
            return self.fonts.advance(self.font, DOT);
        }
        if char == '\t' {
            let tab = TAB * self.fonts.advance(self.font, ' ');
            return if tab > 0.0 { tab - x % tab } else { 0.0 };
        }
        self.fonts.advance(self.font, char)
    }

    /// Width of a part that begins at the start of a line.
    pub fn width(&self, range: Range<usize>) -> f32 {
        let part = &self.text[range];
        if self.secret {
            return part.chars().fold(0.0, |x, char| x + self.advance(char, x));
        }
        let mut parts = part.split('\t');
        // Letters can be narrower next to each other than alone.
        let first = parts.next().map_or(0.0, |part| self.piece(part));
        parts.fold(first, |x, part| {
            x + self.advance('\t', x) + self.piece(part)
        })
    }

    fn piece(&self, part: &str) -> f32 {
        self.fonts.width(self.font, part)
    }

    /// The parts of a line that belong together, each with its end and its width.
    fn steps(&self, line: Range<usize>) -> Vec<(usize, f32)> {
        let (mut steps, mut x) = (Vec::new(), 0.0);
        let mut start = line.start;
        if self.secret {
            let dot = self.fonts.advance(self.font, DOT);
            for char in self.text[line].chars() {
                start += char.len_utf8();
                steps.push((start, dot));
            }
            return steps;
        }
        for part in self.text[line].split_inclusive('\t') {
            let text = part.trim_end_matches('\t');
            for (end, width) in self.fonts.clusters(self.font, text) {
                steps.push((start + end, width));
                x += width;
            }
            start += part.len();
            if text.len() < part.len() {
                let width = self.advance('\t', x);
                steps.push((start, width));
                x += width;
            }
        }
        steps
    }

    /// The position in `line` that is nearest to `x`.
    pub fn at(&self, line: Range<usize>, x: f32) -> usize {
        let (mut start, mut left) = (line.start, 0.0);
        for (end, width) in self.steps(line.clone()) {
            if x < left + width / 2.0 {
                return start;
            }
            left += width;
            start = end;
        }
        line.end
    }

    /// What to draw for a part of a line, without tabs.
    pub fn shown(&self, range: Range<usize>) -> Cow<'_, str> {
        let part = &self.text[range];
        if self.secret {
            return part.chars().map(|_| DOT).collect::<String>().into();
        }
        Cow::Borrowed(part)
    }

    /// Breaks the text into lines, at line breaks and, if `width` is set, where they are full.
    /// Spaces at the end of a line stay in it.
    pub fn lines(&self, width: Option<f32>) -> Vec<Range<usize>> {
        let mut lines = Vec::new();
        let (mut start, mut x) = (0, 0.0);
        // The last place where the line can be broken, and the width up to there.
        let mut cut = None;
        for (at, char) in self.text.char_indices() {
            if char == '\n' {
                lines.push(start..at);
                (start, x, cut) = (at + 1, 0.0, None);
                continue;
            }
            let advance = self.advance(char, x);
            let is_space = matches!(char, ' ' | '\t');
            if let Some(width) = width
                && x + advance > width
                && x > 0.0
                && !is_space
            {
                let (end, before) = cut.take().unwrap_or((at, x));
                lines.push(start..end);
                (start, x) = (end, x - before);
            }
            x += advance;
            if is_space {
                cut = Some((at + 1, x));
            }
        }
        lines.push(start..self.text.len());
        lines
    }
}

/// The number of the line with this position. At a soft break it is the later line.
pub fn line_of(lines: &[Range<usize>], at: usize) -> usize {
    lines
        .partition_point(|line| line.start <= at)
        .saturating_sub(1)
}

/// How far to scroll so that `from..to` is inside a window of the size `room`.
pub fn follow(scroll: f32, from: f32, to: f32, room: f32, end: f32) -> f32 {
    let scroll = if from < scroll {
        from
    } else if to > scroll + room {
        to - room
    } else {
        scroll
    };
    scroll.min(end - room).max(0.0)
}

/// Makes a rectangle larger on all sides.
pub fn grown(rect: Rect, by: f32) -> Rect {
    Rect {
        x: rect.x - by,
        y: rect.y - by,
        width: rect.width + 2.0 * by,
        height: rect.height + 2.0 * by,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fang_css::Family;

    fn check(text: &str, secret: bool, test: impl Fn(&Text)) {
        let fonts = Fonts::new();
        test(&Text {
            text: text.into(),
            secret,
            font: Font::new(Family::Mono, 20.0),
            fonts: &fonts,
        });
    }

    #[test]
    fn breaks_lines() {
        check("ab cd efghij\n\nk ", false, |text| {
            let one = text.width(0..1);
            let lines = text.lines(Some(one * 5.5));
            let shown: Vec<_> = lines.iter().map(|line| &text.text[line.clone()]).collect();
            assert_eq!(shown, ["ab cd ", "efghi", "j", "", "k "]);
            assert_eq!(text.lines(None).len(), 3);
            assert_eq!((line_of(&lines, 5), line_of(&lines, 6)), (0, 1));
            assert_eq!((line_of(&lines, 13), line_of(&lines, 99)), (3, 4));
            // Even without any room, every line has a letter.
            assert_eq!(text.lines(Some(0.0)).len(), 12);
        });
        check("", false, |text| assert_eq!(text.lines(Some(5.0)).len(), 1));
    }

    #[test]
    fn finds_letters() {
        check("aığ", true, |text| {
            let one = text.width(0..1);
            assert_eq!(text.shown(0..3), "••");
            assert_eq!((text.at(0..5, one * 1.6), text.at(0..5, one * 0.4)), (3, 0));
            assert_eq!(text.at(0..5, 1000.0), 5);
        });
        check("a\tb", false, |text| {
            let one = text.width(0..1);
            assert!((text.width(0..2) - one * 8.0).abs() < 0.01);
        });
    }

    #[test]
    fn follows_the_cursor() {
        assert_eq!(follow(0.0, 50.0, 51.0, 40.0, 100.0), 11.0);
        assert_eq!(follow(30.0, 20.0, 21.0, 40.0, 100.0), 20.0);
        assert_eq!(follow(90.0, 95.0, 96.0, 40.0, 100.0), 60.0);
        assert_eq!(follow(9.0, 5.0, 6.0, 40.0, 10.0), 0.0);
    }
}
