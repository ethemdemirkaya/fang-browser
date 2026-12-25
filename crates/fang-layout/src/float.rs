//! Floating boxes and the space that they leave for lines.

use crate::Rect;
use crate::flow::{Elem, Flow, across, along, margins};
use crate::inline::SLACK;
use fang_css::{Clear, Float};
use fang_dom::NodeId;
use std::cell::Cell;

/// More floats than this in one block are laid out as normal blocks. Every new float is
/// compared with the ones before it, so the time grows with the square of their number.
const MAX_FLOATS: usize = 2000;

/// The floats of one block formatting context.
pub(crate) struct Floats {
    /// Margin boxes, and whether they are on the left side.
    list: Vec<(bool, Rect)>,
    /// No later float may be placed higher than the last one.
    top: f32,
    bottom_left: f32,
    bottom_right: f32,
    /// The last answer of `edges` with its height and number of floats. It is asked for
    /// every word.
    known: Cell<Option<(f32, usize, f32, f32)>>,
}

impl Default for Floats {
    fn default() -> Self {
        Self {
            list: Vec::new(),
            top: f32::NEG_INFINITY,
            bottom_left: f32::NEG_INFINITY,
            bottom_right: f32::NEG_INFINITY,
            known: Cell::new(None),
        }
    }
}

impl Floats {
    /// Inner edges of the left and right floats at the given height.
    fn edges(&self, y: f32) -> (f32, f32) {
        if self.list.is_empty() {
            return (f32::NEG_INFINITY, f32::INFINITY);
        }
        if let Some((at, count, left, right)) = self.known.get()
            && at == y
            && count == self.list.len()
        {
            return (left, right);
        }
        let (mut left, mut right) = (f32::NEG_INFINITY, f32::INFINITY);
        for (is_left, rect) in &self.list {
            if rect.y <= y && y < rect.y + rect.height {
                if *is_left {
                    left = left.max(rect.x + rect.width);
                } else {
                    right = right.min(rect.x);
                }
            }
        }
        self.known.set(Some((y, self.list.len(), left, right)));
        (left, right)
    }

    /// The next height below `y` where a float ends.
    fn next_end(&self, y: f32) -> Option<f32> {
        self.list
            .iter()
            .filter(|(_, rect)| rect.y <= y)
            .map(|(_, rect)| rect.y + rect.height)
            .filter(|end| *end > y)
            .reduce(f32::min)
    }

    fn end(&self, clear: Clear) -> f32 {
        match clear {
            Clear::None => f32::NEG_INFINITY,
            Clear::Left => self.bottom_left,
            Clear::Right => self.bottom_right,
            Clear::Both => self.bottom(),
        }
    }

    /// Lowest edge of all floats. Below every number if there are none.
    pub fn bottom(&self) -> f32 {
        self.bottom_left.max(self.bottom_right)
    }

    fn add(&mut self, is_left: bool, rect: Rect) {
        self.top = self.top.max(rect.y);
        let bottom = rect.y + rect.height;
        if is_left {
            self.bottom_left = self.bottom_left.max(bottom);
        } else {
            self.bottom_right = self.bottom_right.max(bottom);
        }
        if rect.width > 0.0 && rect.height > 0.0 {
            self.list.push((is_left, rect));
        }
    }
}

impl<'a> Flow<'a> {
    /// Left edge and width that lines and independent blocks can use at height `y`.
    fn space_at(&self, y: f32) -> (f32, f32) {
        let (left, right) = self.cx.floats.edges(y);
        let start = self.cx.left.max(left);
        let end = (self.cx.left + self.cx.width).min(right);
        (start, (end - start).max(0.0))
    }

    /// Left edge and width of the current line.
    pub fn line_space(&self) -> (f32, f32) {
        if self.cx.floats.list.is_empty() {
            return (self.cx.left, self.cx.width);
        }
        self.space_at(self.cx.y + self.cx.margin)
    }

    /// Moves the current position below floats until a line of this width fits.
    pub fn find_room(&mut self, width: f32) {
        if self.cx.floats.list.is_empty() || width <= self.line_space().1 + SLACK {
            return;
        }
        self.commit();
        while width > self.line_space().1 + SLACK {
            match self.cx.floats.next_end(self.cx.y) {
                Some(end) => self.cx.y = end,
                None => return,
            }
        }
    }

    /// Moves the current position below earlier floats, for `clear`.
    pub fn clear(&mut self, clear: Clear) {
        let end = self.cx.floats.end(clear);
        if clear != Clear::None && self.cx.y + self.cx.margin < end {
            self.commit();
            self.cx.y = end;
        }
    }

    /// Handles a floating element. It waits if the current line has no room for it.
    pub fn float(&mut self, elem: Elem<'a>) {
        if self.cx.floats.list.len() >= MAX_FLOATS || self.is_deep() {
            self.end_line();
            return self.block(elem);
        }
        if !self.cx.line.is_empty() {
            let margin = across(margins(elem.style, self.cx.width));
            let width = self.used_width(elem, self.cx.width - margin, true) + margin;
            let room = self.line_space().1 - self.cx.line.width();
            if width > room + SLACK || !self.cx.late_floats.is_empty() {
                self.cx.late_floats.push((elem, self.link));
                return;
            }
        }
        self.place_float(elem);
    }

    /// Places the floats that had to wait for the end of a line.
    pub fn place_late_floats(&mut self) {
        // This can happen in the middle of a text.
        let current = self.current.clone();
        for (elem, link) in std::mem::take(&mut self.cx.late_floats) {
            let outer = std::mem::replace(&mut self.link, link);
            self.place_float(elem);
            self.link = outer;
        }
        self.current = current;
    }

    fn place_float(&mut self, elem: Elem<'a>) {
        let style = elem.style;
        let margin = margins(style, self.cx.width);
        let width = self.used_width(elem, self.cx.width - across(margin), true);
        let outer = width + across(margin);
        let floats = &self.cx.floats;
        let mut y = self.cx.y + self.cx.margin;
        y = y.max(floats.top).max(floats.end(style.clear));
        while outer > self.space_at(y).1 + SLACK {
            match self.cx.floats.next_end(y) {
                Some(end) => y = end,
                None => break,
            }
        }
        let (start, room) = self.space_at(y);
        let is_left = style.float == Float::Left;
        let x = if is_left { start } else { start + room - outer };
        let link = self.enter_link(elem);
        let placed = self.boxed(elem, x + margin.left, y + margin.top, width, None);
        self.link = link;
        let rect = Rect {
            x,
            y,
            width: outer,
            height: placed.rect.height + along(margin),
        };
        self.cx.floats.add(is_left, rect);
    }

    /// Finds a place and width for a block that must not overlap floats. Returns its left
    /// edge and its width.
    pub fn beside_floats(&mut self, elem: Elem<'a>) -> (f32, f32) {
        let style = elem.style;
        let margin = margins(style, self.cx.width);
        let (left, right) = (
            self.cx.left + margin.left,
            self.cx.left + self.cx.width - margin.right,
        );
        // Measuring can be slow, so give up and go below all floats after some steps.
        for step in 0.. {
            let (start, room) = self.space_at(self.cx.y);
            let (left, right) = (left.max(start), right.min(start + room));
            let width = self.used_width(elem, (right - left).max(0.0), false);
            let end = if step < 32 {
                self.cx.floats.next_end(self.cx.y)
            } else {
                Some(self.cx.floats.bottom()).filter(|end| *end > self.cx.y)
            };
            match end {
                Some(end) if width > right - left + SLACK => self.cx.y = end,
                _ => {
                    let x = self.cx.left + self.block_x(style, width);
                    return (x.min(right - width).max(left), width);
                }
            }
        }
        (left, right - left)
    }

    pub fn has_floats(&self) -> bool {
        !self.cx.floats.list.is_empty()
    }
}

/// Floating elements that wait for the end of a line, with the link around them.
pub(crate) type LateFloats<'a> = Vec<(Elem<'a>, Option<NodeId>)>;
