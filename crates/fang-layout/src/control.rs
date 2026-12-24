//! Controls of forms: boxes whose content somebody else paints. Buttons with content of
//! their own are normal boxes that stay as small as possible.

use crate::flow::{Elem, Flow, Kind, Mark, Placed, fill_count, font};
use crate::{Item, Rect};
use fang_css::{Display, LineHeight, Size, Style};
use fang_dom::NodeId;
use fang_text::Fonts;

/// The natural content size of a control.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Control {
    pub width: f32,
    pub height: f32,
    /// One line of text in the middle, which lines up with the text around the control.
    pub is_line: bool,
}

/// Height of a line above and below its baseline.
pub fn line(fonts: &Fonts, style: &Style) -> (f32, f32) {
    let metrics = fonts.metrics(font(style));
    let height = match style.line_height {
        LineHeight::Normal => metrics.height,
        LineHeight::Times(times) => times * style.font_size,
        LineHeight::Px(px) => px,
    };
    // Either side can be negative when the line height is small.
    let lead = (height - metrics.ascent - metrics.descent) / 2.0;
    (metrics.ascent + lead, metrics.descent + lead)
}

impl<'a> Flow<'a> {
    pub fn control(&self, elem: Elem<'a>) -> Option<Control> {
        if !matches!(elem.name, "input" | "textarea" | "select") {
            return None;
        }
        if let Some(known) = self.controls.borrow().get(&elem.id) {
            return *known;
        }
        let found = self.images.control(elem.id, elem.style, self.fonts);
        self.controls.borrow_mut().insert(elem.id, found);
        found
    }

    /// Pictures keep their height when other boxes are stretched.
    pub fn is_rigid(&self, elem: Elem<'a>) -> bool {
        self.picture(elem).is_some() && self.control(elem).is_none()
    }

    /// Like `used_width`, but controls fill the free width too, unless `shrink` is set.
    pub fn item_width(&mut self, elem: Elem<'a>, free: f32, shrink: bool) -> f32 {
        let style = elem.style;
        let fills = elem.name == "button" || self.control(elem).is_some();
        if shrink || !fills || style.width != Size::Auto {
            return self.used_width(elem, free, shrink);
        }
        let base = self.cx.width;
        let max = self.css_width(elem, style.max_width, base, free);
        let min = self.css_width(elem, style.min_width, base, free);
        free.min(max.unwrap_or(f32::INFINITY))
            .max(min.unwrap_or(0.0))
    }

    /// Distance from the top of the border box to the text of a control with one line.
    pub fn control_baseline(&self, elem: Elem<'a>, top: f32, content: f32) -> Option<f32> {
        self.control(elem).filter(|control| control.is_line)?;
        let (above, below) = line(self.fonts, elem.style);
        Some(top + (content - above - below) / 2.0 + above)
    }

    /// Whether a click anywhere on this element does something.
    pub fn is_target(&self, elem: Elem<'a>) -> bool {
        match elem.name {
            "a" => (self.doc.element(elem.id)).is_some_and(|link| link.attr("href").is_some()),
            "button" | "label" | "summary" | "input" | "textarea" | "select" => true,
            _ => false,
        }
    }

    /// Keeps a place for the clickable area of a whole box, below that of its content.
    pub fn reserve_area(&mut self, elem: Elem<'a>) -> Option<usize> {
        if elem.style.hidden || !self.is_target(elem) || self.picture(elem).is_some() {
            return None;
        }
        self.page.links.push((Rect::default(), elem.id));
        Some(self.page.links.len() - 1)
    }

    pub fn set_area(&mut self, area: Option<usize>, rect: Rect) {
        if let Some(area) = area {
            self.page.links[area].0 = rect;
        }
    }

    pub fn has_box(&self, elem: Elem<'a>) -> bool {
        self.notes && elem.kind == Kind::Element && !elem.style.hidden
    }

    /// Notes an element before its content, so that what comes later lies above it.
    pub fn reserve_box(&mut self, elem: Elem<'a>) {
        if self.has_box(elem) {
            self.page.boxes.push((Rect::default(), elem.id));
        }
    }

    /// `from` is where [`Flow::reserve_box`] was called.
    pub fn set_box(&mut self, elem: Elem<'a>, from: Mark, rect: Rect) {
        if self.has_box(elem) {
            self.page.boxes[from.boxes].0 = rect;
        }
    }

    /// Makes an area do what `link` does.
    pub fn add_link(&mut self, area: Rect, link: Option<NodeId>) {
        self.page.links.extend(link.map(|link| (area, link)));
    }

    /// Moves the content of a finished button down, for example into its middle.
    pub fn lower(&mut self, elem: Elem<'a>, from: Mark, to: Mark, fills: usize, down: f32) {
        let content = Mark {
            items: fills + fill_count(elem.style),
            links: from.links + usize::from(!elem.style.hidden),
            waiting: from.waiting,
            boxes: (from.boxes + usize::from(self.has_box(elem))).min(to.boxes),
        };
        self.shift(content, to, 0.0, down);
    }

    /// Whether the content of a button is in the middle of its height.
    pub fn is_centered(&self, elem: Elem<'a>) -> bool {
        elem.name == "button"
            && !matches!(
                elem.style.display,
                Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
            )
    }

    /// Adapts what is inside a control that became higher.
    pub fn grow_control(&mut self, placed: &mut Placed<'a>, extra: f32) {
        let elem = placed.elem;
        if self.is_centered(elem) {
            self.lower(elem, placed.from, placed.to, placed.fills, extra / 2.0);
        } else if self.control(elem).is_some()
            && let Some(Item::Image { rect, clip, .. }) = self.page.items[placed.fills..]
                .iter_mut()
                .find(|item| matches!(item, Item::Image { .. }))
        {
            rect.height += extra;
            clip.height += extra;
        } else {
            return;
        }
        for line in [&mut placed.baseline, &mut placed.last_baseline] {
            *line = line.map(|line| line + extra / 2.0);
        }
        if let Some((area, _)) = self.page.links.get_mut(placed.from.links)
            && !elem.style.hidden
        {
            area.height += extra;
        }
    }
}
