//! Lines of text and of boxes that sit between words.

use crate::flow::{Elem, Flow, Mark, across, fade, font, margins, sides};
use crate::{Item, Rect};
use fang_css::{Align, Display, Edges, LineHeight, Overflow, Style, VerticalAlign};
use fang_dom::NodeId;

/// Space between a list marker and the text.
const MARKER_GAP: f32 = 8.0;
/// Words are only cut between letters if a line has room for at least this many em.
/// Narrower boxes would show one letter per line, so there the word sticks out instead.
const MIN_CUT: f32 = 3.0;
/// Rounding must not break a line that was measured to fit exactly.
pub(crate) const SLACK: f32 = 0.01;
const TAB: &str = "        ";

/// The number or bullet of a list item, waiting for the first line of the item.
pub(crate) struct Marker<'a> {
    pub text: String,
    pub style: &'a Style,
    /// Left edge of the list item.
    pub x: f32,
}

enum Part<'a> {
    Text(&'a str),
    /// A space that disappears at the end of a line.
    Space,
    Box(Box<Atom>),
}

/// A finished box inside a line. It was placed at the origin and moves with the line.
struct Atom {
    from: Mark,
    to: Mark,
    /// Height including margins.
    height: f32,
    /// Distance from the top margin edge to the baseline.
    baseline: f32,
}

struct Piece<'a> {
    x: f32,
    width: f32,
    part: Part<'a>,
    style: &'a Style,
    link: Option<NodeId>,
    /// How far `vertical-align` lifts it above the baseline of the line.
    raise: f32,
}

/// Background and borders behind part of a line, from an element such as `<code>`.
struct Span<'a> {
    style: &'a Style,
    from: f32,
    to: f32,
    raise: f32,
    /// Items reserved before the content of the element.
    fills: Option<usize>,
}

/// The line that is being filled.
#[derive(Default)]
pub(crate) struct Line<'a> {
    pieces: Vec<Piece<'a>>,
    width: f32,
    /// The last place where the line may be broken: index of the next piece.
    cut: usize,
    /// A collapsed space waits here until something follows it.
    space: Option<(&'a Style, Option<NodeId>)>,
    spans: Vec<Span<'a>>,
    /// Elements with a background that are not closed yet.
    open: Vec<Span<'a>>,
    raise: f32,
}

impl Line<'_> {
    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    pub fn width(&self) -> f32 {
        self.width
    }
}

fn is_wide(char: char) -> bool {
    // Chinese, Japanese and Korean text has no spaces between words.
    matches!(char, '\u{2e80}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}'
        | '\u{ff00}'..='\u{ffef}' | '\u{20000}'..='\u{3ffff}')
}

/// Length of the first part of a word that must stay together.
pub(crate) fn unbroken(word: &str) -> usize {
    let mut before = None;
    let mut last = None::<char>;
    for (at, char) in word.char_indices() {
        if let Some(last) = last {
            let after_hyphen = matches!(last, '-' | '‐' | '–' | '—' | '\u{200b}')
                && char.is_alphabetic()
                && before.is_some();
            let closing = matches!(
                char,
                '、' | '。' | '，' | '．' | '」' | '』' | '）' | '！' | '？'
            );
            let opening = matches!(last, '「' | '『' | '（');
            if after_hyphen || (is_wide(last) || is_wide(char)) && !closing && !opening {
                return at;
            }
        }
        before = last;
        last = Some(char);
    }
    word.len()
}

impl<'a> Flow<'a> {
    /// Text, an inline element, or a box inside a line.
    pub fn inline(&mut self, elem: Elem<'a>) {
        if elem.is_text() {
            return self.children(elem);
        }
        let style = elem.style;
        if elem.name == "br" {
            if self.cx.line.is_empty() {
                self.push(Part::Text(""), 0.0, style);
            }
            self.end_line();
            return self.clear(style.clear);
        }
        let link = self.enter_link(elem);
        if self.picture(elem).is_none() && (style.display == Display::Inline || self.is_deep()) {
            self.inline_element(elem);
        } else {
            self.atom(elem);
        }
        self.link = link;
    }

    fn inline_element(&mut self, elem: Elem<'a>) {
        let style = elem.style;
        let base = self.cx.width;
        let (margin, sides) = (margins(style, base), sides(style, base));
        let raise = self.cx.line.raise;
        if let VerticalAlign::Raise(px) = style.vertical_align {
            self.cx.line.raise += px;
        }
        self.cx.line.raise -= self.offset(style).1;
        let waiting = self.waiting.len();
        let start = self.cx.line.width;
        self.gap(margin.left, style);
        let decorated = style.background.a > 0 || style.border != Edges::all(0.0);
        if decorated {
            self.flush_space();
            let fills = Some(self.reserve(style));
            let line = &mut self.cx.line;
            line.open.push(Span {
                style,
                from: line.width,
                to: 0.0,
                raise: line.raise,
                fills,
            });
        }
        self.gap(sides.left, style);
        self.children(elem);
        self.gap(sides.right, style);
        if decorated && let Some(mut span) = self.cx.line.open.pop() {
            span.to = self.cx.line.width;
            self.cx.line.spans.push(span);
        }
        self.gap(margin.right, style);
        self.cx.line.raise = raise;
        if style.is_positioned() && self.waiting.len() > waiting {
            // The line is not finished, so this ignores centering and line breaks.
            let start = if start <= self.cx.line.width {
                start
            } else {
                0.0
            };
            let (above, below) = self.extent(style);
            let area = Rect {
                x: self.line_space().0 + start,
                y: self.cx.y + self.cx.margin,
                width: self.cx.line.width - start,
                height: above + below,
            };
            self.place_waiting(waiting, area, false);
        }
    }

    /// Horizontal margin, border and padding of inline elements.
    fn gap(&mut self, width: f32, style: &'a Style) {
        if width != 0.0 {
            self.flush_space();
            self.push(Part::Text(""), width, style);
        }
    }

    /// A box that stands in the line like a big letter.
    fn atom(&mut self, elem: Elem<'a>) {
        let style = elem.style;
        let base = self.cx.width;
        let margin = margins(style, base);
        let width = self.used_width(elem, base - across(margin), true);
        self.flush_space();
        self.allow_cut();
        let placed = self.boxed(elem, margin.left, margin.top, width, None);
        let height = placed.rect.height + margin.top + margin.bottom;
        // A box without text, or one that hides text, stands on its bottom edge.
        let baseline = placed
            .last_baseline
            .filter(|_| elem.overflow() == Overflow::Visible)
            .map_or(height, |line| margin.top + line);
        let atom = Atom {
            from: placed.from,
            to: placed.to,
            height,
            baseline,
        };
        self.push(
            Part::Box(Box::new(atom)),
            placed.rect.width + across(margin),
            style,
        );
        self.allow_cut();
    }

    /// Allows a line break before whatever comes next.
    fn allow_cut(&mut self) {
        if self.cx.block.white_space.wraps() {
            self.cx.line.cut = self.cx.line.pieces.len();
        }
    }

    pub fn text(&mut self, text: &'a str, style: &'a Style) {
        let space = style.white_space;
        if !space.keeps_lines() {
            return self.words(text, style);
        }
        let mut lines = text.split('\n').peekable();
        while let Some(line) = lines.next() {
            let line = line.trim_end_matches('\r');
            if !space.keeps_spaces() {
                self.words(line, style);
            } else {
                self.spaced(line, style);
            }
            if lines.peek().is_some() {
                if self.cx.line.is_empty() {
                    self.push(Part::Text(""), 0.0, style);
                }
                self.end_line();
            }
        }
    }

    /// Text that keeps its spaces.
    fn spaced(&mut self, line: &'a str, style: &'a Style) {
        let font = font(style);
        for part in line.split_inclusive([' ', '\t']) {
            let (word, end) = match part.strip_suffix('\t') {
                Some(word) => (word, TAB),
                None => (part, ""),
            };
            for text in [word, end] {
                if !text.is_empty() {
                    self.push(Part::Text(text), self.fonts.width(font, text), style);
                }
            }
            if style.white_space.wraps() {
                self.cx.line.cut = self.cx.line.pieces.len();
            }
        }
    }

    fn words(&mut self, text: &'a str, style: &'a Style) {
        // Split only at ASCII spaces: a non-breaking space must stay inside its word.
        let mut words = text.split(|c: char| c.is_ascii_whitespace()).peekable();
        while let Some(word) = words.next() {
            if !word.is_empty() {
                self.word(word, style);
            }
            if words.peek().is_some() && !self.cx.line.is_empty() {
                self.cx.line.space.get_or_insert((style, self.link));
            }
        }
    }

    /// Adds the waiting space to the line.
    fn flush_space(&mut self) {
        if let Some((style, link)) = self.cx.line.space.take() {
            let width = self.fonts.advance(font(style), ' ');
            let link = std::mem::replace(&mut self.link, link);
            self.push(Part::Space, width, style);
            self.link = link;
            if style.white_space.wraps() {
                self.cx.line.cut = self.cx.line.pieces.len();
            }
        }
    }

    fn word(&mut self, mut word: &'a str, style: &'a Style) {
        self.flush_space();
        let font = font(style);
        let wraps = style.white_space.wraps();
        while !word.is_empty() {
            let (part, rest) = word.split_at(if wraps { unbroken(word) } else { word.len() });
            let width = self.fonts.width(font, part);
            if wraps && width > self.cx.width + SLACK && self.cx.width >= MIN_CUT * font.size {
                self.long_word(part, style);
            } else {
                self.push(Part::Text(part), width, style);
            }
            if !rest.is_empty() {
                self.cx.line.cut = self.cx.line.pieces.len();
            }
            word = rest;
        }
    }

    /// Breaks a word that is too long for any line between its characters.
    fn long_word(&mut self, word: &'a str, style: &'a Style) {
        let font = font(style);
        let (mut start, mut width) = (0, 0.0);
        for (at, char) in word.char_indices() {
            let advance = self.fonts.advance(font, char);
            let used = self.cx.line.width + width;
            if used > 0.0 && used + advance > self.line_space().1 + SLACK {
                self.push(Part::Text(&word[start..at]), width, style);
                self.end_line();
                (start, width) = (at, 0.0);
            }
            width += advance;
        }
        self.push(Part::Text(&word[start..]), width, style);
    }

    fn push(&mut self, part: Part<'a>, width: f32, style: &'a Style) {
        let is_space = matches!(part, Part::Space);
        let line = &mut self.cx.line;
        line.pieces.push(Piece {
            x: line.width,
            width,
            part,
            style,
            link: self.link,
            raise: line.raise,
        });
        line.width += width;
        if is_space {
            return;
        }
        while self.cx.line.width > self.line_space().1 + SLACK {
            if self.cx.line.cut == 0 {
                return self.find_room(self.cx.line.width);
            }
            self.wrap();
        }
    }

    /// Ends the line at the last possible place. What comes after it moves down.
    fn wrap(&mut self) {
        let line = &mut self.cx.line;
        let tail = line.pieces.split_off(line.cut);
        line.cut = 0;
        let Some(start) = tail.first().map(|piece| piece.x) else {
            return;
        };
        let width = line.width - start;
        line.width = start;
        // Backgrounds may begin on this line and go on in the next one.
        let mut next = Line {
            pieces: tail,
            width,
            raise: line.raise,
            ..Line::default()
        };
        for piece in &mut next.pieces {
            piece.x -= start;
        }
        let spans = std::mem::take(&mut line.spans);
        for mut span in spans {
            if span.from >= start {
                span.from -= start;
                span.to -= start;
                next.spans.push(span);
            } else if span.to > start {
                next.spans.push(Span {
                    from: 0.0,
                    to: span.to - start,
                    fills: None,
                    ..span
                });
                span.to = start;
                line.spans.push(span);
            } else {
                line.spans.push(span);
            }
        }
        let mut open = std::mem::take(&mut line.open);
        for span in &mut open {
            if span.from >= start {
                span.from -= start;
            } else {
                line.spans.push(Span {
                    to: start,
                    fills: span.fills.take(),
                    ..*span
                });
                span.from = 0.0;
            }
        }
        next.open = open;
        self.finish_line();
        self.place_late_floats();
        self.cx.line = next;
    }

    /// Finishes the current line, if there is one.
    pub fn end_line(&mut self) {
        let line = &mut self.cx.line;
        line.space = None;
        if line.pieces.is_empty() {
            return;
        }
        let end = line.width;
        for span in &mut line.open {
            line.spans.push(Span {
                to: end,
                fills: span.fills.take(),
                ..*span
            });
            span.from = 0.0;
        }
        let open = std::mem::take(&mut line.open);
        let raise = line.raise;
        self.finish_line();
        self.place_late_floats();
        self.cx.line = Line {
            open,
            raise,
            ..Line::default()
        };
    }

    /// Height above and below the baseline that a style asks for.
    fn extent(&self, style: &Style) -> (f32, f32) {
        let metrics = self.fonts.metrics(font(style));
        let height = match style.line_height {
            LineHeight::Normal => metrics.height,
            LineHeight::Times(times) => times * style.font_size,
            LineHeight::Px(px) => px,
        };
        // Either side can be negative when the line height is small.
        let lead = (height - metrics.ascent - metrics.descent) / 2.0;
        (metrics.ascent + lead, metrics.descent + lead)
    }

    fn finish_line(&mut self) {
        self.commit();
        let mut line = std::mem::take(&mut self.cx.line);
        while let Some(Piece {
            part: Part::Space, ..
        }) = line.pieces.last()
        {
            line.width -= line.pieces.pop().map_or(0.0, |piece| piece.width);
        }
        let block = self.cx.block;
        // Every line is at least as high as an empty one in the style of the block.
        let (mut above, mut below) = self.extent(block);
        let middle = block.font_size * 0.25;
        let mut tallest = 0.0f32;
        for piece in &line.pieces {
            let (up, down) = match &piece.part {
                Part::Box(atom) => match piece.style.vertical_align {
                    VerticalAlign::Top | VerticalAlign::Bottom => {
                        tallest = tallest.max(atom.height);
                        continue;
                    }
                    VerticalAlign::Middle => {
                        (atom.height / 2.0 + middle, atom.height / 2.0 - middle)
                    }
                    VerticalAlign::Raise(px) => {
                        (atom.baseline + px, atom.height - atom.baseline - px)
                    }
                    VerticalAlign::Baseline => (atom.baseline, atom.height - atom.baseline),
                },
                _ => self.extent(piece.style),
            };
            above = above.max(up + piece.raise);
            below = below.max(down - piece.raise);
        }
        below = below.max(tallest - above);
        let height = (above + below).max(0.0);

        let (left, room) = self.line_space();
        let free = (room - line.width).max(0.0);
        let start = left
            + match block.align {
                Align::Left => 0.0,
                Align::Center => free / 2.0,
                Align::Right => free,
            };
        let top = self.cx.y;
        let baseline = top + above;
        self.cx.baseline.get_or_insert(baseline);
        self.cx.last_baseline = Some(baseline);
        self.draw_markers(0, baseline);
        for span in &line.spans {
            self.draw_span(span, start, baseline);
        }

        let mut pieces = line.pieces.into_iter().peekable();
        while let Some(piece) = pieces.next() {
            let x = start + piece.x;
            let first = match piece.part {
                Part::Box(atom) => {
                    let up = match piece.style.vertical_align {
                        VerticalAlign::Top => above,
                        VerticalAlign::Bottom => atom.height - below,
                        VerticalAlign::Middle => atom.height / 2.0 + middle,
                        VerticalAlign::Raise(px) => atom.baseline + px,
                        VerticalAlign::Baseline => atom.baseline,
                    };
                    let y = baseline - up - piece.raise;
                    self.shift(atom.from, atom.to, x, y);
                    continue;
                }
                Part::Space => " ",
                Part::Text(text) => text,
            };
            // Neighbours with the same look become one item, to save memory.
            let mut text = String::from(first);
            let mut width = piece.width;
            while let Some(next) = pieces.next_if(|next| {
                !matches!(next.part, Part::Box(_))
                    && std::ptr::eq(next.style, piece.style)
                    && next.link == piece.link
                    && next.raise == piece.raise
                    // Padding moves the text after it, so it cannot be merged.
                    && !(matches!(next.part, Part::Text("")) && next.width != 0.0)
                    && !(first.is_empty() && piece.width != 0.0)
            }) {
                text.push_str(match next.part {
                    Part::Text(text) => text,
                    _ => " ",
                });
                width += next.width;
            }
            let area = Rect {
                x,
                y: top,
                width,
                height,
            };
            self.put_piece(text, area, baseline - piece.raise, piece.style, piece.link);
        }
        self.cx.y += height;
    }

    fn put_piece(
        &mut self,
        text: String,
        area: Rect,
        baseline: f32,
        style: &Style,
        link: Option<NodeId>,
    ) {
        self.add_link(area, link);
        if style.underline && !style.hidden && area.width > 0.0 && !text.is_empty() {
            let thickness = (style.font_size / 16.0).max(1.0);
            self.page.items.push(Item::Fill {
                rect: Rect {
                    y: baseline + thickness,
                    height: thickness,
                    ..area
                },
                color: fade(style.color, style.opacity),
            });
        }
        self.put_text(area.x, baseline, text, style);
    }

    /// Draws the background and borders of an inline element on one line.
    fn draw_span(&mut self, span: &Span<'a>, start: f32, baseline: f32) {
        let style = span.style;
        let metrics = self.fonts.metrics(font(style));
        let sides = sides(style, self.cx.width);
        let rect = Rect {
            x: start + span.from,
            y: baseline - span.raise - metrics.ascent - sides.top,
            width: span.to - span.from,
            height: metrics.ascent + metrics.descent + sides.top + sides.bottom,
        };
        if rect.width <= 0.0 {
            return;
        }
        let fills = match span.fills {
            Some(fills) => fills,
            None => self.reserve(style),
        };
        self.fill_boxes(fills, style, rect);
    }

    fn put_text(&mut self, x: f32, baseline: f32, text: String, style: &Style) {
        if !style.hidden && !text.trim().is_empty() {
            self.page.items.push(Item::Text {
                x,
                baseline,
                text: text.into(),
                font: font(style),
                color: fade(style.color, style.opacity),
            });
        }
    }

    fn draw_markers(&mut self, from: usize, baseline: f32) {
        for marker in self.cx.markers.split_off(from) {
            let width = self.fonts.width(font(marker.style), &marker.text);
            let x = marker.x - MARKER_GAP - width;
            self.put_text(x, baseline, marker.text, marker.style);
        }
    }

    /// Gives list items without any text a line for their marker.
    pub fn draw_markers_from(&mut self, from: usize) {
        if let Some(marker) = self.cx.markers.get(from) {
            let (above, below) = self.extent(marker.style);
            self.commit();
            self.draw_markers(from, self.cx.y + above);
            self.cx.y += (above + below).max(0.0);
        }
    }
}
