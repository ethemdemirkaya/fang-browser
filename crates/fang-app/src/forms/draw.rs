//! Paints what is inside controls, and what is open above the page.

use super::text::{follow, grown, line_of};
use super::{BUTTON_EDGE, EDGE, Forms, View, areas, is_list, kind, label, named, rows};
use crate::pictures::Pictures;
use fang_css::{Align, Color, Style};
use fang_dom::NodeId;
use fang_forms::{Kind, is_disabled};
use fang_image::Image;
use fang_layout::{Page, Rect, font, line};
use fang_paint::{Canvas, Place};
use fang_text::{Font, Fonts};
use std::sync::Arc;

const ACCENT: Color = Color::rgb(0x0075ff);
const LINE: Color = Color::rgb(0x767676);
const GRAY: Color = Color::rgb(0xb0b0b0);
const FACE: Color = Color::rgb(0xefefef);
const TEXT: Color = Color::rgb(0x202020);
const DIM: Color = Color::rgb(0x6d6d6d);
const RING: Color = Color::rgb(0x1a5fd0);
const WARNING: Color = Color::rgb(0xf08000);
/// Lies behind selected text of any color.
const SELECTED: Color = Color {
    a: 90,
    ..Color::rgb(0x2080ff)
};

/// Draws with CSS pixels on a part of the page area.
struct Pen<'a, 'b> {
    canvas: &'a mut Canvas<'b>,
    fonts: &'a Fonts,
    /// The corner of the canvas in device pixels.
    corner: (f32, f32),
    scale: f32,
}

impl Pen<'_, '_> {
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        let (left, top) = self.corner;
        (x * self.scale - left, y * self.scale - top)
    }

    fn rect(&self, rect: Rect) -> Rect {
        let (x, y) = self.at(rect.x, rect.y);
        Rect {
            x,
            y,
            width: rect.width * self.scale,
            height: rect.height * self.scale,
        }
    }

    fn fill(&mut self, rect: Rect, color: Color) {
        self.canvas.fill(self.rect(rect), color);
    }

    fn rounded(&mut self, rect: Rect, radius: f32, color: Color) {
        let radius = radius * self.scale;
        self.canvas.rounded(self.rect(rect), radius, color);
    }

    fn line(&mut self, points: &[(f32, f32)], width: f32, color: Color) {
        for pair in points.windows(2) {
            let (from, to) = (self.at(pair[0].0, pair[0].1), self.at(pair[1].0, pair[1].1));
            self.canvas.line(from, to, width * self.scale, color);
        }
    }

    fn text(&mut self, x: f32, baseline: f32, text: &str, font: Font, color: Color) {
        let (x, y) = self.at(x, baseline);
        let font = font.scaled(self.scale);
        self.canvas.text(self.fonts, x, y, text, font, color);
    }

    /// A line around a rectangle, `width` wide.
    fn frame(&mut self, rect: Rect, width: f32, color: Color) {
        let inner = rect.height - 2.0 * width;
        let (right, bottom) = (rect.x + rect.width - width, rect.y + rect.height - width);
        let sides = [
            Rect {
                height: width,
                ..rect
            },
            Rect {
                y: bottom,
                height: width,
                ..rect
            },
            Rect {
                y: rect.y + width,
                width,
                height: inner,
                ..rect
            },
            Rect {
                x: right,
                y: rect.y + width,
                width,
                height: inner,
            },
        ];
        for side in sides {
            self.fill(side, color);
        }
    }

    fn arrow(&mut self, x: f32, y: f32, color: Color) {
        self.line(
            &[(x - 4.0, y - 2.0), (x, y + 2.0), (x + 4.0, y - 2.0)],
            1.6,
            color,
        );
    }
}

fn faded(color: Color, part: f32) -> Color {
    Color {
        a: (f32::from(color.a) * part) as u8,
        ..color
    }
}

/// Free space on the left of a line that is narrower than its box.
pub fn indent(style: &Style, free: f32) -> f32 {
    free.max(0.0)
        * match (style.align, style.rtl) {
            (Align::Left, _) | (Align::Start, false) | (Align::End, true) => 0.0,
            (Align::Center, _) => 0.5,
            (Align::Right, _) | (Align::End, false) | (Align::Start, true) => 1.0,
        }
}

impl fang_paint::Pictures for View<'_> {
    fn get(&self, node: NodeId, size: (u32, u32)) -> Option<Arc<Image>> {
        <Pictures as fang_paint::Pictures>::get(self.pictures, node, size)
    }

    fn background(&self, url: &str, size: (u32, u32)) -> Option<Arc<Image>> {
        <Pictures as fang_paint::Pictures>::background(self.pictures, url, size)
    }

    fn draw(&self, node: NodeId, place: Place, canvas: &mut Canvas) -> bool {
        if named(self.doc, node, "svg") {
            let size = |size: f32| size.round().max(1.0) as u32;
            let size = (size(place.rect.width), size(place.rect.height));
            let pictures = self.pictures;
            if let Some(image) = pictures.drawing(self.doc, self.styles, node, size, place.scale) {
                canvas.picture(place.rect, place.clip, &image);
            }
            return true;
        }
        let Some(kind) = kind(self.doc, node) else {
            return false;
        };
        if matches!(kind, Kind::Image | Kind::Hidden) {
            return false;
        }
        // Pages lay these over controls that they draw themselves. They still take clicks.
        if self.styles.get(node).opacity < 0.01 {
            return true;
        }
        let scale = place.scale;
        let rect = Rect {
            x: place.rect.x / scale,
            y: place.rect.y / scale,
            width: place.rect.width / scale,
            height: place.rect.height / scale,
        };
        canvas.inside(place.clip, |canvas, corner| {
            let mut pen = Pen {
                canvas,
                fonts: self.fonts,
                corner,
                scale,
            };
            self.control(node, kind, rect, &mut pen);
        });
        true
    }
}

impl View<'_> {
    fn control(&self, node: NodeId, kind: Kind, rect: Rect, pen: &mut Pen) {
        let style = self.styles.get(node);
        let plain = style.rare().plain;
        let own = font(style);
        let color = faded(style.color, style.opacity);
        let (above, below) = line(self.fonts, style);
        // Of a single line in the middle.
        let baseline = rect.y + (rect.height - above - below) / 2.0 + above;
        match kind {
            Kind::Text(_) | Kind::Area => self.field(node, kind, rect, pen),
            Kind::Check | Kind::Radio if plain => {}
            Kind::Check | Kind::Radio => self.mark(node, kind == Kind::Radio, rect, pen),
            Kind::Submit | Kind::Reset | Kind::Button => {
                let text = label(self.doc, node);
                let free = rect.width - self.fonts.width(own, text);
                let x = rect.x + indent(style, free);
                pen.text(x, baseline, text, own, color);
            }
            Kind::File => {
                let text = self.file_button(node);
                let width = self.fonts.width(own, text) + 2.0 * BUTTON_EDGE;
                let button = Rect { width, ..rect };
                pen.rounded(button, 3.0, LINE);
                pen.rounded(grown(button, -1.0), 2.0, FACE);
                let disabled = is_disabled(self.doc, node);
                let face = if disabled { GRAY } else { TEXT };
                pen.text(rect.x + BUTTON_EDGE, baseline, text, own, face);
                pen.text(
                    rect.x + width + 6.0,
                    baseline,
                    &self.files(node),
                    own,
                    color,
                );
            }
            Kind::Select if is_list(self.doc, node) => self.list(node, rect, pen),
            Kind::Select => {
                let chosen = self.forms.controls.chosen(self.doc, node);
                if let Some(option) = chosen.first() {
                    let text = fang_forms::option_text(self.doc, *option);
                    let arrow = if plain { 0.0 } else { super::ARROW };
                    let free = rect.width - arrow - self.fonts.width(own, &text);
                    pen.text(rect.x + indent(style, free), baseline, &text, own, color);
                }
                if !plain {
                    let x = rect.x + rect.width - 8.0;
                    pen.arrow(x, rect.y + rect.height / 2.0, color);
                }
            }
            Kind::Image | Kind::Hidden => {}
        }
    }

    fn mark(&self, node: NodeId, round: bool, rect: Rect, pen: &mut Pen) {
        // Always square, also if the page stretches it.
        let size = rect.width.min(rect.height);
        let area = Rect {
            x: rect.x + (rect.width - size) / 2.0,
            y: rect.y + (rect.height - size) / 2.0,
            width: size,
            height: size,
        };
        let disabled = is_disabled(self.doc, node);
        let checked = self.forms.controls.is_checked(self.doc, node);
        let (color, border) = match (disabled, checked) {
            (true, _) => (GRAY, GRAY),
            (false, true) => (ACCENT, ACCENT),
            (false, false) => (ACCENT, LINE),
        };
        let radius = if round { size / 2.0 } else { size * 0.18 };
        let width = (size / BOX).max(1.0);
        pen.rounded(area, radius, border);
        match (round, checked) {
            (false, true) => {
                let at = |x: f32, y: f32| (area.x + x * size, area.y + y * size);
                let tick = [at(0.23, 0.52), at(0.42, 0.71), at(0.77, 0.3)];
                pen.line(&tick, size * 0.13, Color::WHITE);
            }
            (true, true) => {
                pen.rounded(grown(area, -width * 1.5), size, Color::WHITE);
                pen.rounded(grown(area, -size * 0.25), size, color);
            }
            (_, false) => pen.rounded(grown(area, -width), radius - width, Color::WHITE),
        }
    }

    /// Text that can be edited, with its cursor and what is selected.
    fn field(&self, node: NodeId, kind: Kind, rect: Rect, pen: &mut Pen) {
        let style = self.styles.get(node);
        let color = faded(style.color, style.opacity);
        let own = font(style);
        let (above, below) = line(self.fonts, style);
        let height = above + below;
        let text = self.text(node);
        let element = self.doc.element(node);
        let placeholder = element.and_then(|field| field.attr("placeholder"));
        let hint = super::Text {
            text: match placeholder.filter(|_| text.text.is_empty()) {
                Some(placeholder) if kind == Kind::Area => placeholder.replace("\r\n", "\n").into(),
                Some(placeholder) => placeholder.replace(['\n', '\r'], "").into(),
                None => "".into(),
            },
            secret: false,
            ..self.text(node)
        };
        let scroll = self.forms.scrolls.get(&node).copied().unwrap_or(0.0);
        let focused = self.forms.focus == Some(node) && self.forms.is_active;
        let editor = self.forms.controls.editor(node).filter(|_| focused);
        let selection = editor.map_or(0..0, |editor| editor.selection());
        let cursor = editor.map(|editor| editor.cursor());
        let area = kind == Kind::Area;
        let lines = self.lines(node, &text, rect.width);
        let top = if area {
            rect.y - scroll
        } else {
            rect.y + (rect.height - height) / 2.0
        };
        let left = |line: &std::ops::Range<usize>, width: f32| {
            let _ = line;
            let shift = if area { 0.0 } else { scroll };
            rect.x + indent(style, rect.width - width) - shift
        };
        for (number, line) in self.lines(node, &hint, rect.width).iter().enumerate() {
            if !hint.text.is_empty() {
                let y = top + number as f32 * height + above;
                let x = left(line, hint.width(line.clone()));
                pen.text(x, y, &hint.shown(line.clone()), own, faded(color, 0.54));
            }
        }
        // Only what can be seen, because a long text has many lines.
        let first = ((rect.y - top) / height).floor().max(0.0) as usize;
        let count = (rect.height / height).ceil() as usize + 1;
        for (number, line) in lines.iter().enumerate().skip(first).take(count) {
            let y = top + number as f32 * height;
            let start = left(line, text.width(line.clone()));
            let (from, to) = (selection.start.max(line.start), selection.end.min(line.end));
            // A selected line break is shown as a narrow part.
            let goes_on = selection.start <= line.end && selection.end > line.end;
            if from < to || (goes_on && !selection.is_empty()) {
                let x = start + text.width(line.start..from.max(line.start));
                let end = start + text.width(line.start..to.max(line.start));
                let width = end - x + if goes_on { own.size * 0.3 } else { 0.0 };
                let part = Rect {
                    x,
                    y,
                    width,
                    height,
                };
                pen.fill(part, SELECTED);
            }
            // Tabs only move what comes after them.
            let mut at = line.start;
            for part in text.text[line.clone()].split('\t') {
                let x = start + text.width(line.start..at);
                pen.text(x, y + above, &text.shown(at..at + part.len()), own, color);
                at += part.len() + 1;
            }
        }
        if let Some(cursor) = cursor
            && !super::has(self.doc, node, "readonly")
        {
            let number = line_of(&lines, cursor);
            let line = lines[number].clone();
            let x = left(&line, text.width(line.clone())) + text.width(line.start..cursor);
            let bar = Rect {
                x: x.min(rect.x + rect.width - 1.0),
                y: top + number as f32 * height,
                width: 1.0,
                height,
            };
            pen.fill(bar, color);
        }
        if area {
            self.thumb(lines.len() as f32 * height, scroll, rect, color, pen);
        }
    }

    /// Shows on the right that there is more, and where.
    fn thumb(&self, content: f32, scroll: f32, rect: Rect, color: Color, pen: &mut Pen) {
        if content <= rect.height + 1.0 {
            return;
        }
        let height = (rect.height * rect.height / content).max(12.0);
        let part = (scroll / (content - rect.height)).clamp(0.0, 1.0);
        let thumb = Rect {
            x: rect.x + rect.width - 5.0,
            y: rect.y + part * (rect.height - height),
            width: 4.0,
            height,
        };
        pen.rounded(thumb, 2.0, faded(color, 0.35));
    }

    fn list(&self, node: NodeId, rect: Rect, pen: &mut Pen) {
        let style = self.styles.get(node);
        let color = faded(style.color, style.opacity);
        let (above, _) = line(self.fonts, style);
        let height = self.row_height(node);
        let scroll = self.forms.scrolls.get(&node).copied().unwrap_or(0.0);
        let chosen = self.forms.controls.chosen(self.doc, node);
        let rows = self.rows(node);
        for (number, row) in rows.iter().enumerate() {
            let y = rect.y + number as f32 * height - scroll;
            if y + height < rect.y || y > rect.y + rect.height {
                continue;
            }
            let area = Rect { y, height, ..rect };
            let mut color = color;
            if row.option.is_some_and(|option| chosen.contains(&option)) {
                pen.fill(area, ACCENT);
                color = Color::WHITE;
            } else if row.option.is_some() && !row.enabled {
                color = faded(color, 0.5);
            }
            pen.text(rect.x + EDGE, y + above, &row.text, font(style), color);
        }
        self.thumb(rows.len() as f32 * height, scroll, rect, color, pen);
    }

    /// Paints what lies above the page: the focus, an open list, and a message.
    /// `corner` is where the canvas begins in the window, in device pixels.
    pub fn draw_above(
        &self,
        layout: &Page,
        scroll: f32,
        scale: f32,
        corner: (f32, f32),
        canvas: &mut Canvas,
    ) {
        let size = (canvas.width as f32 / scale, canvas.height as f32 / scale);
        let mut pen = Pen {
            canvas,
            fonts: self.fonts,
            corner,
            scale,
        };
        self.focus_ring(layout, scroll, &mut pen);
        if let Some(popup) = &self.forms.popup
            && let Some(place) = self.popup_place(popup, layout, scroll, size)
        {
            let area = place.area;
            pen.fill(area, LINE);
            pen.fill(grown(area, -1.0), Color::WHITE);
            for (number, index) in place.shown.clone().enumerate() {
                let row = &popup.rows[index];
                let line = Rect {
                    x: area.x + 1.0,
                    y: area.y + 1.0 + number as f32 * place.row,
                    width: area.width - 2.0,
                    height: place.row,
                };
                let color = match (&row.option, row.enabled) {
                    _ if popup.marked == Some(index) => {
                        pen.fill(line, ACCENT);
                        Color::WHITE
                    }
                    (Some(_), false) => GRAY,
                    (None, _) => DIM,
                    _ => TEXT,
                };
                let baseline = line.y + place.row / 2.0 + place.font.size * 0.36;
                pen.text(line.x + 2.0 * EDGE, baseline, &row.text, place.font, color);
            }
            let content = popup.rows.len() as f32 * place.row;
            let scrolled = place.shown.start as f32 * place.row;
            self.thumb(content, scrolled, grown(area, -1.0), TEXT, &mut pen);
        }
        if let Some((node, text)) = &self.forms.bubble
            && let Some((area, font, lines)) = self.bubble_place(*node, text, layout, scroll, size)
        {
            pen.rounded(area, 5.0, LINE);
            pen.rounded(grown(area, -1.0), 4.0, Color::WHITE);
            let sign = Rect {
                x: area.x + 9.0,
                y: area.y + 9.0,
                width: 18.0,
                height: 18.0,
            };
            pen.rounded(sign, 3.0, WARNING);
            pen.text(sign.x + 7.0, sign.y + 14.0, "!", font, Color::WHITE);
            for (number, line) in lines.iter().enumerate() {
                let y = area.y + 23.0 + number as f32 * 20.0;
                pen.text(area.x + 35.0, y, line, font, TEXT);
            }
        }
    }

    fn focus_ring(&self, layout: &Page, scroll: f32, pen: &mut Pen) {
        let forms: &Forms = self.forms;
        let Some(focus) = forms.focus.filter(|_| forms.is_active) else {
            return;
        };
        if !forms.shows_focus(self.doc, focus) || self.styles.get(focus).rare().no_outline {
            return;
        }
        for area in areas(layout, focus) {
            let area = Rect {
                y: area.y - scroll,
                ..area
            };
            pen.frame(grown(area, 1.0), 2.0, RING);
        }
    }

    /// The lines of a field that is `width` wide.
    pub fn lines(
        &self,
        node: NodeId,
        text: &super::Text,
        width: f32,
    ) -> Vec<std::ops::Range<usize>> {
        if kind(self.doc, node) != Some(Kind::Area) {
            return std::iter::once(0..text.text.len()).collect();
        }
        let off = self.doc.element(node).and_then(|area| area.attr("wrap"));
        let wraps = self.styles.get(node).white_space.wraps()
            && !off.is_some_and(|wrap| wrap.eq_ignore_ascii_case("off"));
        // Room for the cursor behind the last letter.
        text.lines(wraps.then_some(width - 1.0))
    }

    /// How high everything in a text area or list is, and how much of it is visible.
    pub fn heights(&self, node: NodeId, rect: Rect) -> (f32, f32) {
        let count = match kind(self.doc, node) {
            Some(Kind::Area) => self.lines(node, &self.text(node), rect.width).len(),
            Some(Kind::Select) if rows(self.doc, node) > 1.0 => self.rows(node).len(),
            _ => 0,
        };
        (count as f32 * self.row_height(node), rect.height)
    }

    /// The scroll position that shows the cursor.
    pub fn scroll_to_cursor(&self, node: NodeId, rect: Rect) -> f32 {
        let old = self.forms.scrolls.get(&node).copied().unwrap_or(0.0);
        let Some(editor) = self.forms.controls.editor(node) else {
            return old;
        };
        let (text, cursor) = (self.text(node), editor.cursor());
        let lines = self.lines(node, &text, rect.width);
        if kind(self.doc, node) == Some(Kind::Area) {
            let height = self.row_height(node);
            let y = line_of(&lines, cursor) as f32 * height;
            let end = lines.len() as f32 * height;
            follow(old, y, y + height, rect.height, end)
        } else {
            let x = text.width(0..cursor);
            // One more pixel for the cursor itself.
            let end = text.width(0..text.text.len()) + 1.0;
            follow(old, x, x + 1.0, rect.width, end)
        }
    }
}

const BOX: f32 = super::BOX;
