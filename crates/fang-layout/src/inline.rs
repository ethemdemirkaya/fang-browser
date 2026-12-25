//! Lines of text and of boxes that sit between words.

use crate::decor::close_count;
use crate::flow::{
    Elem, Flow, Kind, Mark, across, align, ends, fade, fill_count, font, margins, sides,
};
use crate::{End, Item, Paint, Rect, Shape};
use fang_css::{Color, Display, Float, LineKind, Overflow, OverflowWrap, Style, VerticalAlign};
use fang_dom::NodeId;
use fang_text::{Font, bidi, lines};

/// Space between a list marker and the text.
const MARKER_GAP: f32 = 8.0;
/// Words wider than the window are cut, because the page cannot be scrolled sideways. Boxes
/// narrower than this many em would show one letter per line, so there the word sticks out.
const MIN_CUT: f32 = 3.0;
/// Rounding must not break a line that was measured to fit exactly.
pub(crate) const SLACK: f32 = 0.01;
/// A tab leads to the next multiple of this many spaces.
pub(crate) const TAB: &str = "        ";
pub(crate) const SOFT_HYPHEN: char = '\u{ad}';

/// The number or bullet of a list item, waiting for the first line of the item.
pub(crate) struct Marker<'a> {
    pub text: String,
    pub style: &'a Style,
    /// The edge of the list item where its lines begin.
    pub x: f32,
}

enum Part<'a> {
    Text(&'a str),
    /// A space that disappears at the end of a line.
    Space,
    /// Margin, border and padding at the start or the end of an element.
    Gap {
        start: bool,
    },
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
    /// The inline element around it, see [`Flow::notes`].
    owner: Option<NodeId>,
    /// How far `vertical-align` lifts it above the baseline of the line.
    raise: f32,
    /// Direction, see [`bidi::levels`].
    level: u8,
}

/// Neighbouring pieces that look the same.
struct Chunk<'a> {
    /// Place in a line without any text from right to left.
    from: f32,
    /// Final place on the page.
    x: f32,
    width: f32,
    text: String,
    atom: Option<Box<Atom>>,
    gap: bool,
    style: &'a Style,
    link: Option<NodeId>,
    owner: Option<NodeId>,
    raise: f32,
    level: u8,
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
    space: Option<(&'a Style, Option<NodeId>, u8)>,
    /// The line was broken at an invisible hyphen, which now gets visible.
    hyphen: bool,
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

    fn ends_with_space(&self) -> bool {
        let last = self.pieces.last().map(|piece| &piece.part);
        self.space.is_some() || matches!(last, Some(Part::Space))
    }
}

impl<'a> Flow<'a> {
    /// Text, an inline element, or a box inside a line.
    pub fn inline(&mut self, elem: Elem<'a>) {
        if elem.is_text() {
            return self.children(elem);
        }
        let style = elem.style;
        if elem.name == "br" {
            self.first_letter = None;
            if self.cx.line.is_empty() {
                self.push(Part::Text(""), 0.0, self.base_level(), style);
            }
            self.end_line();
            return self.clear(style.clear);
        }
        if elem.name == "wbr" {
            return self.allow_cut();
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
        self.laid += 1;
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
        let (margin, sides) = (ends(margin, style.rtl), ends(sides, style.rtl));
        self.gap(margin.0, true, style);
        // Boxes that are nested too deeply come here as well, but nothing closes their groups.
        let decorated = fill_count(style) > 0 && close_count(style) == 0;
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
        let owner = self.owner;
        if self.has_box(elem) {
            self.owner = Some(elem.id);
        }
        self.gap(sides.0, true, style);
        self.children(elem);
        self.gap(sides.1, false, style);
        self.owner = owner;
        if decorated && let Some(mut span) = self.cx.line.open.pop() {
            span.to = self.cx.line.width;
            self.cx.line.spans.push(span);
        }
        self.gap(margin.1, false, style);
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
            // Boxes in the line that these were inside of have nothing left to move.
            for piece in &mut self.cx.line.pieces {
                if let Part::Box(atom) = &mut piece.part {
                    atom.from.waiting = atom.from.waiting.min(waiting);
                    atom.to.waiting = atom.to.waiting.min(waiting);
                }
            }
        }
    }

    /// Horizontal margin, border and padding of inline elements.
    fn gap(&mut self, width: f32, start: bool, style: &'a Style) {
        if width != 0.0 {
            self.flush_space();
            self.push(Part::Gap { start }, width, 0, style);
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
        self.first_letter = None;
        let placed = self.boxed(elem, margin.left, margin.top, width, None);
        let height = placed.rect.height + margin.top + margin.bottom;
        // A box without text, or one that hides text, stands on its bottom edge.
        let baseline = placed
            .last_baseline
            .filter(|_| elem.overflow() <= Overflow::Clip)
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
            self.level_of(elem),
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

    /// Text of an element, or of a text node inside it.
    pub fn text(&mut self, text: &'a str, style: &'a Style) {
        let text = self.letter(text);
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
                    self.push(Part::Text(""), 0.0, self.base_level(), style);
                }
                self.end_line();
            }
        }
    }

    /// Lays out the first letter of a block, if it has a style of its own. Returns the rest.
    fn letter(&mut self, text: &'a str) -> &'a str {
        if self.first_letter.is_none() || text.trim().is_empty() {
            return text;
        }
        let Some((id, style)) = self.first_letter.take() else {
            return text;
        };
        // Quotes and similar around the letter belong to it.
        let text = text.trim_start();
        let is_sign = |c: char| !c.is_alphanumeric() && !c.is_whitespace();
        let signs = text.find(|c| !is_sign(c)).unwrap_or(0);
        let Some(first) = text[signs..].chars().next().filter(|c| c.is_alphanumeric()) else {
            return text;
        };
        // Arabic and similar letters are joined to the next one, which a box would cut.
        if matches!(first, '\u{600}'..='\u{8ff}' | '\u{1800}'..='\u{18af}') {
            return text;
        }
        let end = signs + first.len_utf8();
        let more = text[end..].find(|c| !is_sign(c) || matches!(c, '-' | '('));
        let (letter, rest) = text.split_at(end + more.unwrap_or(text.len() - end));
        let elem = Elem {
            id,
            kind: Kind::Letter,
            name: "",
            style,
            text: Some((letter, style)),
        };
        let current = std::mem::take(&mut self.current);
        if style.float != Float::None {
            self.float(elem);
        } else {
            self.inline(elem);
        }
        self.current = current;
        rest
    }

    /// Text that keeps its spaces.
    fn spaced(&mut self, line: &'a str, style: &'a Style) {
        let wraps = style.white_space.wraps();
        let ends = |char| char == '\t' || wraps && char == ' ';
        for part in line.split_inclusive(ends) {
            let word = part.trim_end_matches(ends);
            if wraps {
                self.word(word, style);
            } else {
                self.part(word, style);
            }
            let end = &part[word.len()..];
            if end.is_empty() {
                continue;
            }
            let level = self.level_at(end).0;
            let space = self.fonts.advance(font(style), ' ');
            if end == "\t" {
                let column = (self.cx.line.width / space.max(0.1)).max(0.0) as usize;
                let tab = &TAB[column % TAB.len()..];
                self.push(Part::Text(tab), space * tab.len() as f32, level, style);
            } else {
                self.push(Part::Space, space, level, style);
            }
            if wraps {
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
                let level = self.level_at(&word[word.len()..]).0;
                let space = &mut self.cx.line.space;
                space.get_or_insert((style, self.link, level));
            }
        }
    }

    /// Adds the waiting space to the line.
    fn flush_space(&mut self) {
        if let Some((style, link, level)) = self.cx.line.space.take() {
            let width = self.fonts.advance(font(style), ' ');
            let link = std::mem::replace(&mut self.link, link);
            self.push(Part::Space, width, level, style);
            self.link = link;
            if style.white_space.wraps() {
                self.cx.line.cut = self.cx.line.pieces.len();
            }
        }
    }

    fn word(&mut self, word: &'a str, style: &'a Style) {
        let spaced = self.cx.line.space.is_some();
        self.flush_space();
        if !style.white_space.wraps() {
            return self.part(word, style);
        }
        let how = style.text().word_break;
        if !spaced
            && let Some(before) = self.last_letter()
            && let Some(first) = word.chars().next()
            && lines::breaks_between(before, first, how)
        {
            self.allow_cut();
        }
        let mut parts = lines::parts(word, how).peekable();
        while let Some(part) = parts.next() {
            self.part(part, style);
            if parts.peek().is_none() {
                return;
            }
            if part.ends_with(SOFT_HYPHEN) {
                // There must also be room for the hyphen.
                let hyphen = self.fonts.advance(font(style), '-');
                if self.cx.line.width + hyphen > self.line_space().1 + SLACK {
                    continue;
                }
            }
            self.cx.line.cut = self.cx.line.pieces.len();
        }
    }

    /// The letter at the end of the line, if it can belong to the next word.
    fn last_letter(&self) -> Option<char> {
        match self.cx.line.pieces.last()?.part {
            Part::Text(text) => text.chars().next_back(),
            _ => None,
        }
    }

    /// Text that is only broken in an emergency.
    fn part(&mut self, text: &'a str, style: &'a Style) {
        let (level, length) = self.level_at(text);
        let single = length == text.len();
        let width = if single {
            self.fonts.width(leveled(style, level), text)
        } else {
            self.text_width(text, style)
        };
        if style.white_space.wraps() && width > self.cx.width + SLACK {
            let wide = width > self.window.width && self.cx.width >= MIN_CUT * style.font_size;
            if wide || style.text().overflow_wrap != OverflowWrap::Normal {
                return self.long_word(text, style);
            }
        }
        if !single {
            self.leveled(text, style);
        } else if !text.is_empty() {
            self.push(Part::Text(text), width, level, style);
        }
    }

    /// Adds text whose parts can have different directions.
    fn leveled(&mut self, mut text: &'a str, style: &'a Style) {
        while !text.is_empty() {
            let (level, length) = self.level_at(text);
            let (part, rest) = text.split_at(length);
            let width = self.fonts.width(leveled(style, level), part);
            self.push(Part::Text(part), width, level, style);
            text = rest;
        }
    }

    fn text_width(&self, mut text: &str, style: &Style) -> f32 {
        let mut width = 0.0;
        while !text.is_empty() {
            let (level, length) = self.level_at(text);
            width += self.fonts.width(leveled(style, level), &text[..length]);
            text = &text[length..];
        }
        width
    }

    /// Breaks a word that is too long for any line between its letters.
    fn long_word(&mut self, word: &'a str, style: &'a Style) {
        let font = leveled(style, self.level_at(word).0);
        let line = &self.cx.line;
        if !line.is_empty() && line.cut == line.pieces.len() {
            self.full_line();
        }
        let (mut start, mut at, mut width) = (0, 0, 0.0);
        for (end, advance) in self.fonts.clusters(font, word) {
            let used = self.cx.line.width + width;
            if used > 0.0 && used + advance > self.line_space().1 + SLACK {
                self.leveled(&word[start..at], style);
                self.full_line();
                (start, width) = (at, 0.0);
            }
            width += advance;
            at = end;
        }
        self.leveled(&word[start..], style);
    }

    fn push(&mut self, part: Part<'a>, width: f32, level: u8, style: &'a Style) {
        if self.cx.line.is_empty() && self.cx.indent != 0.0 {
            let indent = std::mem::take(&mut self.cx.indent);
            let block = self.cx.block;
            self.push(Part::Gap { start: true }, indent, 0, block);
        }
        let is_space = matches!(part, Part::Space);
        let line = &mut self.cx.line;
        line.pieces.push(Piece {
            x: line.width,
            width,
            part,
            style,
            link: self.link,
            owner: self.owner,
            raise: line.raise,
            level,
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
        line.hyphen = matches!(line.pieces.last(), Some(Piece { part: Part::Text(text), .. })
            if text.ends_with(SOFT_HYPHEN));
        let space = line.ends_with_space();
        let start = self.page.items.len();
        self.finish_line(true);
        self.note_end(start, space);
        self.place_late_floats();
        self.cx.line = next;
    }

    /// Ends a line whose text goes on in the next one.
    fn full_line(&mut self) {
        let (start, space) = (self.page.items.len(), self.cx.line.ends_with_space());
        self.end_line();
        self.note_end(start, space);
    }

    /// Notes on the last text of a full line how the text goes on. `start` is its first item.
    fn note_end(&mut self, start: usize, space: bool) {
        let mut texts = self.page.items[start..].iter_mut().rev();
        if let Some(end) = texts.find_map(|item| match item {
            Item::Text { end, .. } => Some(end),
            _ => None,
        }) {
            *end = if space { End::Space } else { End::Nothing };
        }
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
        self.finish_line(false);
        self.place_late_floats();
        self.cx.line = Line {
            open,
            raise,
            ..Line::default()
        };
    }

    /// Height above and below the baseline that a style asks for.
    fn extent(&self, style: &Style) -> (f32, f32) {
        crate::control::line(self.fonts, style)
    }

    /// `more` tells that the text goes on in another line.
    fn finish_line(&mut self, more: bool) {
        self.commit();
        let mut line = std::mem::take(&mut self.cx.line);
        let mut last = false;
        if let Some(lines) = &mut self.cx.lines {
            if *lines == 0 {
                for piece in &line.pieces {
                    if let Part::Box(atom) = &piece.part {
                        // To where the block cuts it off.
                        self.shift(atom.from, atom.to, 1e6, self.cx.y);
                    }
                }
                return;
            }
            *lines -= 1;
            last = *lines == 0 && more;
        }
        while let Some(Piece {
            part: Part::Space, ..
        }) = line.pieces.last()
        {
            line.width -= line.pieces.pop().map_or(0.0, |piece| piece.width);
        }
        if line.hyphen
            && let Some(last) = line.pieces.last()
        {
            let hyphen = Piece {
                x: line.width,
                width: self.fonts.advance(font(last.style), '-'),
                part: Part::Text("-"),
                ..*last
            };
            line.width += hyphen.width;
            line.pieces.push(hyphen);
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
        let top = self.cx.y;
        let baseline = top + above;
        self.cx.baseline.get_or_insert(baseline);
        self.cx.last_baseline = Some(baseline);
        self.draw_markers(0, baseline);
        let ordered = line.pieces.iter().all(|piece| piece.level == 0);
        let mut chunks = chunks(line.pieces);
        if !ordered || block.rtl {
            resolve_gaps(&mut chunks, u8::from(block.rtl));
            bidi::reorder(&mut chunks, |chunk| chunk.level);
        }
        let cut = block.ellipsis && block.overflow() != Overflow::Visible;
        if last || cut && line.width > room + SLACK {
            self.shorten(&mut chunks, room);
            line.width = chunks.iter().map(|chunk| chunk.width).sum();
        }
        let free = room - line.width;
        let start = left
            + if free > 0.0 {
                free * align(block)
            } else if block.rtl {
                // A line that is too long begins in its place and sticks out at the end.
                free
            } else {
                0.0
            };
        let mut x = start;
        for chunk in &mut chunks {
            chunk.x = x;
            x += chunk.width;
        }
        for span in &mut line.spans {
            if ordered && !block.rtl {
                let end = (start + span.to).min(x);
                self.draw_span(span, start + span.from, end, baseline);
            } else {
                for (from, to) in places(&chunks, span) {
                    self.draw_span(span, from, to, baseline);
                }
            }
        }
        // The page keeps the order for reading.
        if !ordered || block.rtl {
            chunks.sort_by(|a, b| a.from.total_cmp(&b.from));
        }
        for chunk in chunks {
            if let Some(atom) = chunk.atom {
                let up = match chunk.style.vertical_align {
                    VerticalAlign::Top => above,
                    VerticalAlign::Bottom => atom.height - below,
                    VerticalAlign::Middle => atom.height / 2.0 + middle,
                    VerticalAlign::Raise(px) => atom.baseline + px,
                    VerticalAlign::Baseline => atom.baseline,
                };
                let y = baseline - up - chunk.raise;
                self.shift(atom.from, atom.to, chunk.x, y);
            } else {
                self.put_chunk(chunk, top, height, baseline);
            }
        }
        self.cx.y += height;
    }

    /// Cuts a line that is too long and ends it with an ellipsis.
    fn shorten(&mut self, chunks: &mut Vec<Chunk<'a>>, room: f32) {
        let block = self.cx.block;
        let dots = self.fonts.advance(font(block), '…');
        // Text from right to left loses its left end.
        if block.rtl {
            chunks.reverse();
        }
        let mut left = (room - dots).max(0.0);
        let mut count = 0;
        let mut hidden = Vec::new();
        for chunk in chunks.iter_mut() {
            if chunk.width > left {
                if chunk.atom.is_none() && !chunk.gap {
                    let font = leveled(chunk.style, chunk.level);
                    let (end, width) = self.fonts.fit(font, &chunk.text, left);
                    chunk.text.truncate(end);
                    chunk.width = width;
                    count += 1;
                }
                break;
            }
            left -= chunk.width;
            count += 1;
        }
        hidden.extend(chunks.drain(count..).filter_map(|chunk| chunk.atom));
        for atom in hidden {
            // Boxes that do not fit go to where the block cuts them off.
            let away = if block.rtl { -1e6 } else { 1e6 };
            self.shift(atom.from, atom.to, away, self.cx.y);
        }
        chunks.push(Chunk {
            from: f32::MAX,
            x: 0.0,
            width: dots,
            text: "…".into(),
            atom: None,
            gap: false,
            style: block,
            link: None,
            owner: None,
            raise: 0.0,
            level: u8::from(block.rtl),
        });
        if block.rtl {
            chunks.reverse();
        }
    }

    fn put_chunk(&mut self, chunk: Chunk<'a>, top: f32, height: f32, baseline: f32) {
        let style = chunk.style;
        let area = Rect {
            x: chunk.x,
            y: top,
            width: chunk.width,
            height,
        };
        self.add_link(area, chunk.link);
        if let Some(owner) = chunk.owner {
            self.page.boxes.push((area, owner));
        }
        let baseline = baseline - chunk.raise;
        if !style.hidden && area.width > 0.0 && !chunk.text.is_empty() {
            let look = style.text();
            let thickness = look.line_width.unwrap_or(style.font_size / 16.0).max(1.0);
            let below = look.line_offset.unwrap_or(thickness);
            let ascent = self.fonts.metrics(font(style)).ascent;
            for (wanted, y) in [
                (style.underline, baseline + below),
                (style.overline, baseline - ascent),
                (style.line_through, baseline - style.font_size * 0.3),
            ] {
                if wanted {
                    let color = fade(style.line_color, style.opacity);
                    let rect = Rect {
                        y,
                        height: thickness,
                        ..area
                    };
                    self.page.items.push(match look.line_kind {
                        LineKind::Solid => Item::Fill { rect, color },
                        kind => Item::Shape(Box::new(Shape {
                            clip: Rect {
                                height: 3.0 * thickness,
                                ..rect
                            },
                            paint: Paint::Line { rect, color, kind },
                        })),
                    });
                }
            }
        }
        let font = leveled(style, chunk.level);
        self.put_text(area.x, baseline, chunk.text, font, style);
    }

    /// Draws the background and borders of an inline element on one line.
    fn draw_span(&mut self, span: &mut Span<'a>, from: f32, to: f32, baseline: f32) {
        let style = span.style;
        let metrics = self.fonts.metrics(font(style));
        let sides = sides(style, self.cx.width);
        let rect = Rect {
            x: from,
            y: baseline - span.raise - metrics.ascent - sides.top,
            width: to - from,
            height: metrics.ascent + metrics.descent + sides.top + sides.bottom,
        };
        if rect.width <= 0.0 {
            return;
        }
        let fills = match span.fills.take() {
            Some(fills) => fills,
            None => self.reserve(style),
        };
        self.fill_boxes(fills, style, rect);
    }

    fn put_text(&mut self, x: f32, baseline: f32, text: String, font: Font, style: &Style) {
        if !style.hidden && !text.trim().is_empty() {
            let look = style.text();
            for shadow in look.shadows.iter().rev() {
                let mut item = Item::Text {
                    x: x + shadow.x,
                    baseline: baseline + shadow.y,
                    text: text.as_str().into(),
                    font,
                    color: Color::BLACK,
                    end: End::Line,
                };
                let clip = item.bounds().grow(1.5 * shadow.blur);
                if let Item::Text {
                    x, baseline, text, ..
                } = item
                {
                    let paint = Paint::TextShadow {
                        x,
                        baseline,
                        text,
                        font,
                        color: fade(shadow.color, style.opacity),
                        blur: shadow.blur,
                    };
                    item = Item::Shape(Box::new(Shape { clip, paint }));
                }
                self.page.items.push(item);
            }
            self.page.items.push(Item::Text {
                x,
                baseline,
                text: text.into(),
                font,
                color: fade(look.fill.unwrap_or(style.color), style.opacity),
                end: End::Line,
            });
        }
    }

    fn draw_markers(&mut self, from: usize, baseline: f32) {
        for marker in self.cx.markers.split_off(from) {
            let font = font(marker.style);
            let width = self.fonts.width(font, &marker.text);
            let x = if marker.style.rtl {
                marker.x + MARKER_GAP
            } else {
                marker.x - MARKER_GAP - width
            };
            self.put_text(x, baseline, marker.text, font, marker.style);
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

/// The font for text of a level.
fn leveled(style: &Style, level: u8) -> Font {
    Font {
        rtl: level % 2 == 1,
        ..font(style)
    }
}

/// Joins neighbours with the same look, to save memory.
fn chunks(pieces: Vec<Piece>) -> Vec<Chunk> {
    let mut chunks: Vec<Chunk> = Vec::new();
    for piece in pieces {
        let (text, atom, gap) = match piece.part {
            Part::Text(text) => (text, None, None),
            Part::Space => (" ", None, None),
            Part::Gap { start } => ("", None, Some(start)),
            Part::Box(atom) => ("", Some(atom), None),
        };
        if atom.is_none()
            && gap.is_none()
            && let Some(last) = chunks.last_mut()
            && last.atom.is_none()
            && !last.gap
            && std::ptr::eq(last.style, piece.style)
            && last.link == piece.link
            && last.owner == piece.owner
            && last.raise == piece.raise
            && last.level == piece.level
        {
            last.text.push_str(text);
            last.width += piece.width;
            continue;
        }
        chunks.push(Chunk {
            from: piece.x,
            x: 0.0,
            width: piece.width,
            text: text.into(),
            atom,
            gap: gap.is_some(),
            style: piece.style,
            link: piece.link,
            owner: piece.owner,
            raise: piece.raise,
            // The start of an element belongs to what comes next.
            level: if gap == Some(true) { NEXT } else { piece.level },
        });
    }
    chunks
}

/// Stands for the level of the following chunk.
const NEXT: u8 = u8::MAX;

/// Gives gaps the direction of the text that they belong to.
fn resolve_gaps(chunks: &mut [Chunk], base: u8) {
    let mut level = base;
    for chunk in &mut *chunks {
        if chunk.gap && chunk.level != NEXT {
            chunk.level = level;
        } else {
            level = chunk.level;
        }
    }
    let mut level = base;
    for chunk in chunks.iter_mut().rev() {
        if chunk.level == NEXT {
            chunk.level = level;
        }
        level = chunk.level;
    }
}

/// Where the parts of an element are after sorting, from left to right.
fn places(chunks: &[Chunk], span: &Span) -> Vec<(f32, f32)> {
    let mut places: Vec<(f32, f32)> = Vec::new();
    for chunk in chunks {
        let (from, to) = (
            chunk.from.max(span.from),
            span.to.min(chunk.from + chunk.width),
        );
        if to - from <= SLACK {
            continue;
        }
        let end = chunk.x + chunk.width;
        match places.last_mut() {
            Some(last) if chunk.x - last.1 <= SLACK => last.1 = end,
            _ => places.push((chunk.x, end)),
        }
    }
    places
}
