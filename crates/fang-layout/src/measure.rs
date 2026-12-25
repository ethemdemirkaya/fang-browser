//! How narrow and how wide the content of a box can be.

use crate::flow::{Elem, Flow, Kind, across, font, margins, sides};
use crate::inline::{SOFT_HYPHEN, TAB};
use fang_css::{Display, Float, OverflowWrap, Size, Style, WordBreak};
use fang_text::lines;

/// Width of a box in its narrowest useful form, and without any line breaks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Widths {
    pub min: f32,
    pub max: f32,
}

impl Widths {
    pub fn add(self, extra: f32) -> Self {
        Self {
            min: (self.min + extra).max(0.0),
            max: (self.max + extra).max(0.0),
        }
    }

    fn widen(&mut self, other: Self) {
        self.min = self.min.max(other.min);
        self.max = self.max.max(other.max);
    }
}

/// Collects the widths of lines and blocks.
#[derive(Default)]
struct Meter {
    all: Widths,
    /// Width of the current line, and of its last part that cannot be broken.
    line: f32,
    run: f32,
    /// A space that waits for the next word, and whether the line may break there. The
    /// text of the space decides that, not the word after it.
    space: Option<(f32, bool)>,
    /// The last letter, if it can belong to the next word.
    last: Option<char>,
}

impl Meter {
    fn cut(&mut self) {
        self.all.min = self.all.min.max(self.run);
        self.run = 0.0;
    }

    fn add(&mut self, width: f32) {
        self.line += width;
        self.run += width;
    }

    fn flush_space(&mut self) {
        match self.space.take() {
            Some((width, true)) => {
                self.last = None;
                self.cut();
                self.line += width;
            }
            Some((width, false)) => self.add(width),
            None => {}
        }
    }

    fn end_line(&mut self) {
        self.cut();
        self.all.max = self.all.max.max(self.line);
        self.line = 0.0;
        self.space = None;
        self.last = None;
    }
}

impl<'a> Flow<'a> {
    /// Widths of the border box, ignoring the `width` properties.
    pub fn content_widths(&mut self, elem: Elem<'a>) -> Widths {
        let key = (elem.id, elem.kind);
        if let Some(found) = self.measured.get(&key) {
            return *found;
        }
        if let Some(picture) = self.picture(elem) {
            let (width, _) = self.picture_size(elem, picture, None, None);
            // A picture with a relative size can become as small as needed.
            let flexible = elem.style.width.is_relative() || elem.style.max_width.is_relative();
            return Widths {
                min: if flexible { 0.0 } else { width },
                max: width,
            };
        }
        let sides = across(sides(elem.style, 0.0));
        self.nesting += 1;
        let widths = match elem.style.display {
            // See `MAX_NESTING`.
            _ if self.is_deep() => self.block_widths(elem).add(sides),
            // The columns already include the edges of the table.
            Display::Table | Display::InlineTable => self.table_widths(elem),
            Display::Flex | Display::InlineFlex => self.flex_widths(elem).add(sides),
            Display::Grid | Display::InlineGrid => self.grid_widths(elem).add(sides),
            _ => self.block_widths(elem).add(sides),
        };
        self.nesting -= 1;
        self.measured.insert(key, widths);
        widths
    }

    fn block_widths(&mut self, elem: Elem<'a>) -> Widths {
        let mut meter = Meter::default();
        // The indent of the first line.
        meter.add(elem.line_style().text().indent.px().unwrap_or(0.0));
        self.measure(elem, &mut meter);
        meter.end_line();
        meter.all
    }

    /// Widths of the border box that its container has to plan for.
    pub fn outer_widths(&mut self, elem: Elem<'a>) -> Widths {
        let style = elem.style;
        let sides = across(sides(style, 0.0));
        let fixed = |size: Size| size.px().map(|px| border_box(style, px, sides));
        let mut widths = match fixed(style.width) {
            Some(width) if elem.style.display != Display::Table => Widths {
                min: width,
                max: width,
            },
            width => {
                let widths = self.content_widths(elem);
                Widths {
                    min: widths.min,
                    max: width.unwrap_or(widths.max).max(widths.min),
                }
            }
        };
        if style.max_width.is_relative() && self.picture(elem).is_some() {
            widths.min = 0.0;
        }
        if let Some(max) = fixed(style.max_width) {
            widths.min = widths.min.min(max);
            widths.max = widths.max.min(max);
        }
        if let Some(min) = fixed(style.min_width) {
            widths.min = widths.min.max(min);
            widths.max = widths.max.max(min);
        }
        widths
    }

    fn measure(&mut self, elem: Elem<'a>, meter: &mut Meter) {
        if let Some((text, style)) = elem.text {
            return self.measure_text(text, style, meter);
        }
        if let Some(alt) = self.alt(elem) {
            return self.measure_text(alt, elem.style, meter);
        }
        for kid in self.boxes(elem) {
            self.measure_kid(kid, meter);
        }
    }

    fn measure_kid(&mut self, elem: Elem<'a>, meter: &mut Meter) {
        let style = elem.style;
        if elem.kind == Kind::Text {
            return self.measure(elem, meter);
        }
        if elem.name == "br" {
            return meter.end_line();
        }
        if elem.name == "wbr" {
            return meter.cut();
        }
        if style.is_absolute() {
            return;
        }
        let margin = across(margins(style, 0.0));
        if style.float != Float::None {
            let widths = self.outer_widths(elem).add(margin);
            meter.all.min = meter.all.min.max(widths.min);
            meter.line += widths.max;
            return;
        }
        if style.display == Display::Inline && self.picture(elem).is_none() {
            let extra = (margin + across(sides(style, 0.0))) / 2.0;
            meter.add(extra);
            self.measure(elem, meter);
            meter.add(extra);
        } else if style.display.is_inline() {
            // Boxes and pictures between words.
            let widths = self.outer_widths(elem).add(margin);
            meter.flush_space();
            meter.cut();
            meter.last = None;
            meter.line += widths.max;
            meter.all.min = meter.all.min.max(widths.min);
        } else {
            let widths = self.outer_widths(elem).add(margin);
            meter.end_line();
            meter.all.widen(widths);
        }
    }

    fn measure_text(&mut self, text: &str, style: &Style, meter: &mut Meter) {
        let white = style.white_space;
        let space = self.fonts.advance(font(style), ' ');
        for (at, line) in text.split('\n').enumerate() {
            if at > 0 {
                if white.keeps_lines() {
                    meter.end_line();
                } else if meter.line > 0.0 {
                    meter.space = Some((space, white.wraps()));
                }
            }
            if white.keeps_spaces() {
                let ends = |char| matches!(char, ' ' | '\t');
                for part in line.split_inclusive(ends) {
                    let word = part.trim_end_matches(ends);
                    self.measure_word(word, style, meter);
                    if part.ends_with('\t') {
                        let column = (meter.line / space.max(0.1)).max(0.0) as usize;
                        meter.add(space * (TAB.len() - column % TAB.len()) as f32);
                    } else if part.len() > word.len() {
                        meter.add(space);
                    }
                    if white.wraps() {
                        meter.cut();
                    }
                }
                continue;
            }
            for (at, word) in line.split(|c: char| c.is_ascii_whitespace()).enumerate() {
                if at > 0 && meter.line > 0.0 {
                    meter.space = Some((space, white.wraps()));
                }
                if !word.is_empty() {
                    meter.flush_space();
                    self.measure_word(word, style, meter);
                }
            }
        }
    }

    fn measure_word(&mut self, word: &str, style: &Style, meter: &mut Meter) {
        let font = font(style);
        if !style.white_space.wraps() {
            return meter.add(self.fonts.width(font, word));
        }
        let text = style.text();
        if let (Some(before), Some(first)) = (meter.last, word.chars().next())
            && lines::breaks_between(before, first, text.word_break)
        {
            meter.cut();
        }
        if text.overflow_wrap == OverflowWrap::Anywhere || text.word_break == WordBreak::BreakAll {
            for (_, width) in self.fonts.clusters(font, word) {
                meter.add(width);
                meter.cut();
            }
        } else {
            for (at, part) in lines::parts(word, text.word_break).enumerate() {
                if at > 0 {
                    meter.cut();
                }
                meter.add(self.fonts.width(font, part));
                if part.ends_with(SOFT_HYPHEN) {
                    let hyphen = self.fonts.advance(font, '-');
                    meter.all.min = meter.all.min.max(meter.run + hyphen);
                }
            }
        }
        meter.last = word.chars().next_back();
    }

    /// Border box width of a box in a container with the given free width. `shrink` makes
    /// it only as wide as its content, otherwise it fills the container.
    pub fn used_width(&mut self, elem: Elem<'a>, free: f32, shrink: bool) -> f32 {
        let style = elem.style;
        let base = self.cx.width;
        if let Some(picture) = self.picture(elem) {
            return self.picture_size(elem, picture, Some(base), None).0;
        }
        let sides = across(sides(style, base));
        let table = matches!(style.display, Display::Table | Display::InlineTable);
        let mut width = match self.css_width(elem, style.width, base, free) {
            Some(width) => width,
            None if shrink || table || elem.name == "button" => self.fit(elem, free),
            None => free,
        };
        if let Some(max) = self.css_width(elem, style.max_width, base, free) {
            width = width.min(max);
        }
        if let Some(min) = self.css_width(elem, style.min_width, base, free) {
            width = width.max(min);
        }
        if table {
            // A table is never narrower than its columns.
            width = width.max(self.content_widths(elem).min);
        }
        width.max(sides)
    }

    /// Shrinks a box to its content, but not below the longest word.
    fn fit(&mut self, elem: Elem<'a>, free: f32) -> f32 {
        let widths = self.content_widths(elem);
        widths.max.min(free).max(widths.min)
    }

    /// Border box width for a value of `width` and similar, or `None` for `auto`.
    pub fn css_width(&mut self, elem: Elem<'a>, size: Size, base: f32, free: f32) -> Option<f32> {
        match size {
            Size::Auto => None,
            Size::MinContent => Some(self.content_widths(elem).min),
            Size::MaxContent => Some(self.content_widths(elem).max),
            Size::FitContent => Some(self.fit(elem, free)),
            _ => {
                let sides = across(sides(elem.style, base));
                Some(border_box(elem.style, size.resolve(base)?, sides))
            }
        }
    }
}

/// Turns a CSS length into the size of the border box.
pub(crate) fn border_box(style: &Style, size: f32, sides: f32) -> f32 {
    if style.border_box {
        size.max(sides)
    } else {
        size.max(0.0) + sides
    }
}
