//! Boxes that are placed by `position` instead of the normal flow.

use crate::Rect;
use crate::decor::{close_count, groups, holds_absolute, matrix, moved};
use crate::flow::{Context, Elem, Flow, Mark, Waiting, across, along, fill_count, margins};
use crate::order::Layer;
use fang_css::{Edges, Float, Position, Size, Style};

/// Position of a box in the stack. Normal content is below 0, and floats are at 0.
fn level(style: &Style) -> Option<i32> {
    if style.is_positioned() {
        let z = style.rare().z_index.unwrap_or(0);
        return Some(if z < 0 { z } else { z.saturating_add(1) });
    }
    let (mixed, round) = groups(style);
    if mixed || !style.decor().transform.is_empty() {
        return Some(style.rare().z_index.unwrap_or(0).max(0).saturating_add(1));
    }
    (round || style.float != Float::None).then_some(0)
}

impl<'a> Flow<'a> {
    /// Remembers an absolutely positioned box until its containing block is finished.
    pub fn absolute(&mut self, elem: Elem<'a>) {
        let used = self.cx.line.width();
        let x = match (self.cx.line.is_empty(), self.cx.block.rtl) {
            (true, false) => self.cx.left,
            (true, true) => self.cx.left + self.cx.width,
            (false, false) => self.line_space().0 + used,
            (false, true) => self.line_space().0 + self.line_space().1 - used,
        };
        self.waiting.push(Waiting {
            elem,
            link: self.link,
            x,
            share: (f32::from(u8::from(self.cx.block.rtl)), 0.0),
            y: self.cx.y + self.cx.margin,
        });
    }

    /// How far `position: relative` moves a box.
    pub fn offset(&self, style: &Style) -> (f32, f32) {
        if style.position != Position::Relative {
            return (0.0, 0.0);
        }
        let inset = style.rare().inset;
        let side = |start: Size, end: Size, base: Option<f32>| {
            let resolve = |size: Size| match base {
                Some(base) => size.resolve(base),
                None => size.px(),
            };
            resolve(start)
                .or_else(|| resolve(end).map(|end| -end))
                .unwrap_or(0.0)
        };
        (
            side(inset.left, inset.right, Some(self.cx.width)),
            side(inset.top, inset.bottom, self.cx.height),
        )
    }

    /// Last step for a box whose size is known: places the absolute boxes inside it,
    /// moves it if it is relative, and puts it above its neighbours if needed.
    pub fn finish_box(&mut self, elem: Elem<'a>, from: Mark, fills: usize, rect: Rect) {
        let style = elem.style;
        let content = self.content_end.take();
        let moves = !style.decor().transform.is_empty();
        if holds_absolute(style) && self.waiting.len() > from.waiting {
            let border = style.border;
            let area = Rect {
                x: rect.x + border.left,
                y: rect.y + border.top,
                width: (rect.width - across(border)).max(0.0),
                height: (rect.height - along(border)).max(0.0),
            };
            // Fixed boxes move together with a box that is transformed.
            self.place_waiting(from.waiting, area, moves);
        }
        if moves {
            self.hold_fixed(from);
        }
        self.cut_box(elem, from, fills, rect, content);
        self.close(style);
        if let Some(matrix) = matrix(style, rect) {
            for (area, _) in &mut self.page.links[from.links..] {
                *area = matrix.bounds(*area);
            }
            for (area, _) in &mut self.page.boxes[from.boxes..] {
                *area = matrix.bounds(*area);
            }
            self.turn_panes(from, matrix);
        }
        self.stick_box(elem, from, rect);
        let ((dx, dy), moved) = (self.offset(style), moved(style, rect));
        self.shift(from, self.mark(), dx + moved.0, dy + moved.1);
        let end = self.page.items.len();
        if let Some(level) = level(style)
            && end > from.items
        {
            self.layers.push(Layer {
                start: from.items,
                end,
                head: fill_count(style),
                tail: close_count(style),
                level,
            });
        }
    }

    /// Places the boxes that waited for a containing block with this padding box.
    /// `fixed` boxes wait for the window, so only `last` places them.
    pub fn place_waiting(&mut self, from: usize, area: Rect, last: bool) {
        for waiting in self.waiting.split_off(from) {
            if last {
                self.place_with_fixed(waiting, area);
            } else if waiting.elem.style.position == Position::Fixed {
                self.waiting.push(waiting);
            } else {
                self.place_absolute(waiting, area);
            }
        }
    }

    /// Places a box and then the fixed boxes inside of it, which waited too.
    fn place_with_fixed(&mut self, waiting: Waiting<'a>, area: Rect) {
        let (from, start) = (self.waiting.len(), self.page.items.len());
        self.place_absolute(waiting, area);
        let end = self.page.items.len();
        if self.waiting.len() == from || self.is_deep() {
            self.waiting.truncate(from);
            return;
        }
        let outer = self
            .layers
            .iter()
            .rposition(|layer| layer.start == start && layer.end == end && layer.tail == 0);
        self.nesting += 1;
        self.place_waiting(from, area, true);
        self.nesting -= 1;
        // They are above the box, but not above everything that the box is below of.
        if let Some(outer) = outer {
            self.layers[outer].end = self.page.items.len();
        }
    }

    fn place_absolute(&mut self, waiting: Waiting<'a>, area: Rect) {
        let elem = waiting.elem;
        let style = elem.style;
        // Percentages refer to the containing block.
        let context = Context::new(
            area.x,
            area.y,
            area.width,
            Some(area.height),
            elem.line_style(),
        );
        let outer = std::mem::replace(&mut self.cx, context);
        let link = std::mem::replace(&mut self.link, waiting.link);
        self.enter_link(elem);

        let inset = style.rare().inset;
        let inset = Edges {
            top: inset.top.resolve(area.height),
            right: inset.right.resolve(area.width),
            bottom: inset.bottom.resolve(area.height),
            left: inset.left.resolve(area.width),
        };
        let margin = margins(style, area.width);
        let free = area.width - inset.left.unwrap_or(0.0) - inset.right.unwrap_or(0.0);
        let free = free - across(margin);
        let shrink = inset.left.is_none() || inset.right.is_none();
        let width = self.used_width(elem, free, shrink);
        let x = match (inset.left, inset.right) {
            (Some(left), right) => {
                let rest = if right.is_some() { free - width } else { 0.0 };
                let push = match (style.margin.left, style.margin.right) {
                    (Size::Auto, Size::Auto) => rest.max(0.0) / 2.0,
                    (Size::Auto, _) => rest.max(0.0),
                    _ => 0.0,
                };
                area.x + left + margin.left + push
            }
            (None, Some(right)) => area.x + area.width - right - margin.right - width,
            (None, None) => waiting.x + margin.left - waiting.share.0 * (width + across(margin)),
        };

        let room = inset
            .top
            .zip(inset.bottom)
            .map(|(top, bottom)| (area.height - top - bottom - along(margin)).max(0.0));
        let height = room.filter(|_| style.height == Size::Auto && !self.is_rigid(elem));
        let mut placed = self.boxed(elem, x, 0.0, width, height);
        let y = match (inset.top, inset.bottom) {
            (Some(top), _) => {
                let rest = room.map_or(0.0, |room| (room - placed.rect.height).max(0.0));
                let center = style.margin.top == Size::Auto && style.margin.bottom == Size::Auto;
                area.y + top + margin.top + if center { rest / 2.0 } else { 0.0 }
            }
            (None, Some(bottom)) => {
                area.y + area.height - bottom - margin.bottom - placed.rect.height
            }
            (None, None) => {
                let outer = placed.rect.height + along(margin);
                waiting.y + margin.top - waiting.share.1 * outer
            }
        };
        self.move_box(&mut placed, 0.0, y);
        self.link = link;
        self.cx = outer;
    }
}
