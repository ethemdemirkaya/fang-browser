use crate::{CONTROL_WIDTH, HEIGHT, Hit, STRIP_HEIGHT, Security, State, TOOLBAR_HEIGHT, rect};
use fang_css::{Color, Family};
use fang_layout::Rect;
use fang_paint::Canvas;
use fang_text::{Font, Fonts};

const STRIP: Color = Color::rgb(0x1f1f23);
const TOOLBAR: Color = Color::rgb(0x39393b);
const LINE: Color = Color::rgb(0x303032);
const FIELD: Color = Color::rgb(0x1c1c1d);
const SEPARATOR: Color = Color::rgb(0x3c3c3f);
const TEXT: Color = Color::rgb(0xe9e9ea);
const DIM: Color = Color::rgb(0xa5a5a9);
const DISABLED: Color = Color::rgb(0x6c6c70);
const SELECTION: Color = Color::rgb(0x2f5fb3);
const ACCENT: Color = Color::rgb(0xe5432d);
const WARNING: Color = Color::rgb(0xf0b45a);
const CLOSE_HOVER: Color = Color::rgb(0xc42b1c);
const HOVER: Color = Color {
    a: 26,
    ..Color::WHITE
};

const fn font(size: f32) -> Font {
    Font {
        family: Family::Sans,
        bold: false,
        italic: false,
        size,
    }
}
const SMALL: Font = font(12.0);
const NORMAL: Font = font(14.0);

/// Draws in logical pixels.
struct Pen<'a, 'b> {
    canvas: &'a mut Canvas<'b>,
    fonts: &'a Fonts,
    scale: f32,
}

impl Pen<'_, '_> {
    fn scaled(&self, r: Rect) -> Rect {
        let s = self.scale;
        rect(r.x * s, r.y * s, r.width * s, r.height * s)
    }

    fn fill(&mut self, area: Rect, color: Color) {
        self.canvas.fill(self.scaled(area), color);
    }

    fn rounded(&mut self, area: Rect, radius: f32, color: Color) {
        self.canvas
            .rounded(self.scaled(area), radius * self.scale, color);
    }

    fn lines(&mut self, points: &[(f32, f32)], width: f32, color: Color) {
        let s = self.scale;
        for pair in points.windows(2) {
            let (from, to) = (pair[0], pair[1]);
            let (from, to) = ((from.0 * s, from.1 * s), (to.0 * s, to.1 * s));
            self.canvas.line(from, to, width * s, color);
        }
    }

    fn ring(&mut self, center: (f32, f32), radius: f32, gap: bool, color: Color) {
        let s = self.scale;
        let center = (center.0 * s, center.1 * s);
        self.canvas.ring(center, radius * s, 1.5 * s, gap, color);
    }

    fn text(&mut self, x: f32, baseline: f32, text: &str, font: Font, color: Color) {
        let s = self.scale;
        let font = Font {
            size: font.size * s,
            ..font
        };
        self.canvas
            .text(self.fonts, x * s, baseline * s, text, font, color);
    }

    fn cross(&mut self, (x, y): (f32, f32), half: f32, color: Color) {
        self.lines(&[(x - half, y - half), (x + half, y + half)], 1.2, color);
        self.lines(&[(x - half, y + half), (x + half, y - half)], 1.2, color);
    }
}

fn center(area: Rect) -> (f32, f32) {
    (area.x + area.width / 2.0, area.y + area.height / 2.0)
}

/// Shortens text to fit, with "…" at the end.
fn fit<'a>(fonts: &Fonts, font: Font, text: &'a str, width: f32) -> std::borrow::Cow<'a, str> {
    if fonts.width(font, text) <= width {
        return text.into();
    }
    let mut left = width - fonts.advance(font, '…');
    let end = text.char_indices().find(|(_, char)| {
        left -= fonts.advance(font, *char);
        left < 0.0
    });
    let end = end.map_or(text.len(), |(at, _)| at);
    format!("{}…", text[..end].trim_end()).into()
}

pub fn draw(state: &State, fonts: &Fonts, canvas: &mut Canvas, scale: f32) {
    let mut pen = Pen {
        canvas,
        fonts,
        scale,
    };
    pen.fill(rect(0.0, 0.0, state.width, STRIP_HEIGHT), STRIP);
    pen.fill(
        rect(0.0, STRIP_HEIGHT, state.width, TOOLBAR_HEIGHT),
        TOOLBAR,
    );
    pen.fill(rect(0.0, HEIGHT - 1.0, state.width, 1.0), LINE);
    tabs(state, &mut pen);
    controls(state, &mut pen);
    toolbar(state, &mut pen);
    address(state, &mut pen);
    menu(state, &mut pen);
}

fn tabs(state: &State, pen: &mut Pen) {
    for (index, tab) in state.tabs.iter().enumerate() {
        let area = state.tab(index);
        let active = index == state.active;
        let hover = matches!(state.hover, Some(Hit::Tab(i) | Hit::CloseTab(i)) if i == index);
        if active {
            pen.rounded(area, 8.0, TOOLBAR);
        } else if hover {
            pen.rounded(area, 8.0, HOVER);
        }
        let color = if active { TEXT } else { DIM };
        let (x, y) = (area.x + 20.0, area.y + area.height / 2.0);
        let close = state.tab_close(index);
        // A very narrow active tab has room for the close button only.
        if close.is_none_or(|close| close.x > area.x + 30.0) {
            if tab.loading {
                pen.ring((x, y), 6.0, true, ACCENT);
            } else {
                pen.ring((x, y), 6.0, false, color);
                pen.lines(&[(x - 6.0, y), (x + 6.0, y)], 1.0, color);
                pen.lines(&[(x, y - 6.0), (x, y + 6.0)], 1.0, color);
            }
        }
        let end = close.map_or(area.x + area.width, |close| close.x);
        let room = end - area.x - 36.0 - 4.0;
        if room > 12.0 {
            let title = fit(pen.fonts, SMALL, tab.title, room);
            pen.text(area.x + 36.0, y + 4.0, &title, SMALL, color);
        }
        if let Some(close) = close {
            if state.hover == Some(Hit::CloseTab(index)) {
                pen.rounded(close, 5.0, HOVER);
            }
            if active || hover {
                pen.cross(center(close), 3.5, TEXT);
            }
        }
        if !active && index + 1 != state.active {
            let x = area.x + area.width + 2.0;
            pen.fill(rect(x, area.y + 8.0, 1.0, 16.0), SEPARATOR);
        }
    }
    let new = state.new_tab();
    if state.hover == Some(Hit::NewTab) {
        pen.rounded(new, 8.0, HOVER);
    }
    let (x, y) = center(new);
    pen.lines(&[(x - 5.0, y), (x + 5.0, y)], 1.2, DIM);
    pen.lines(&[(x, y - 5.0), (x, y + 5.0)], 1.2, DIM);
}

fn controls(state: &State, pen: &mut Pen) {
    // The rest of the strip stays free of tab titles even with many tabs.
    pen.fill(
        rect(
            state.width - 3.0 * CONTROL_WIDTH,
            0.0,
            3.0 * CONTROL_WIDTH,
            STRIP_HEIGHT,
        ),
        STRIP,
    );
    for (slot, hit) in [Hit::Close, Hit::Maximize, Hit::Minimize]
        .into_iter()
        .enumerate()
    {
        let area = state.control(slot);
        if state.hover == Some(hit) {
            let color = if hit == Hit::Close {
                CLOSE_HOVER
            } else {
                HOVER
            };
            pen.fill(area, color);
        }
        let (x, y) = center(area);
        let square = |pen: &mut Pen, x: f32, y: f32| {
            let corners = [
                (x - 5.0, y - 5.0),
                (x + 5.0, y - 5.0),
                (x + 5.0, y + 5.0),
                (x - 5.0, y + 5.0),
                (x - 5.0, y - 5.0),
            ];
            pen.lines(&corners, 1.0, TEXT);
        };
        match hit {
            Hit::Close => pen.cross((x, y), 5.0, TEXT),
            Hit::Maximize if state.maximized => {
                square(pen, x - 1.0, y + 1.0);
                let back = [(x - 3.0, y - 7.0), (x + 6.0, y - 7.0), (x + 6.0, y + 3.0)];
                pen.lines(&back, 1.0, TEXT);
            }
            Hit::Maximize => square(pen, x, y),
            _ => pen.lines(&[(x - 5.0, y), (x + 5.0, y)], 1.0, TEXT),
        }
    }
}

fn toolbar(state: &State, pen: &mut Pen) {
    let loading = state.tabs.get(state.active).is_some_and(|tab| tab.loading);
    let buttons = [
        (state.button(20.0), Hit::Back, state.can_back),
        (state.button(50.0), Hit::Forward, state.can_forward),
        (state.button(80.0), Hit::Reload, true),
        (state.menu_button(), Hit::Menu, true),
    ];
    for (area, hit, enabled) in buttons {
        if enabled && (state.hover == Some(hit) || (hit == Hit::Menu && state.menu.is_some())) {
            pen.rounded(area, 8.0, HOVER);
        }
        let color = if enabled { TEXT } else { DISABLED };
        let (x, y) = center(area);
        match hit {
            Hit::Back => {
                pen.lines(
                    &[(x + 3.0, y - 7.0), (x - 4.0, y), (x + 3.0, y + 7.0)],
                    1.5,
                    color,
                );
            }
            Hit::Forward => {
                pen.lines(
                    &[(x - 3.0, y - 7.0), (x + 4.0, y), (x - 3.0, y + 7.0)],
                    1.5,
                    color,
                );
            }
            Hit::Reload if loading => pen.cross((x, y), 5.5, color),
            Hit::Reload => {
                pen.ring((x, y), 7.0, true, color);
                pen.lines(
                    &[(x + 7.0, y - 7.5), (x + 7.0, y - 2.5), (x + 2.0, y - 2.5)],
                    1.5,
                    color,
                );
            }
            _ => {
                for dy in [-6.0, 0.0, 6.0] {
                    pen.lines(&[(x - 7.5, y + dy), (x + 7.5, y + dy)], 1.5, color);
                }
            }
        }
    }
}

/// Start of the text and how far it is scrolled to keep the cursor visible.
fn address_text(state: &State, fonts: &Fonts) -> (f32, f32) {
    let area = state.address();
    let mut start = area.x + 38.0;
    if !state.editing && state.security == Security::NotSecure {
        start += fonts.width(SMALL, state.not_secure) + 10.0;
    }
    if !state.editing {
        return (start, 0.0);
    }
    let cursor = fonts.width(NORMAL, &state.address.text()[..state.address.cursor()]);
    let room = area.x + area.width - 12.0 - start;
    (start, (cursor - room).max(0.0))
}

/// Byte offset in the address text for a mouse position.
pub fn address_offset(state: &State, fonts: &Fonts, x: f32) -> usize {
    let (start, scroll) = address_text(state, fonts);
    let mut left = x - start + scroll;
    let text = state.address.text();
    for (at, char) in text.char_indices() {
        let advance = fonts.advance(NORMAL, char);
        if left < advance / 2.0 {
            return at;
        }
        left -= advance;
    }
    text.len()
}

fn address(state: &State, pen: &mut Pen) {
    let area = state.address();
    if state.editing {
        let ring = rect(
            area.x - 2.0,
            area.y - 2.0,
            area.width + 4.0,
            area.height + 4.0,
        );
        pen.rounded(ring, 10.0, ACCENT);
    }
    pen.rounded(area, 8.0, FIELD);
    if !state.editing && state.hover == Some(Hit::Address) {
        pen.rounded(area, 8.0, Color { a: 12, ..HOVER });
    }
    let (x, y) = (area.x + 16.0, area.y + 16.0);
    if state.editing || state.security == Security::Internal {
        pen.ring((x - 1.0, y - 1.0), 5.0, false, DIM);
        pen.lines(&[(x + 3.0, y + 3.0), (x + 6.5, y + 6.5)], 1.5, DIM);
    } else if state.security == Security::Secure {
        // Two sliders: site settings.
        pen.lines(&[(x + 1.0, y - 3.5), (x + 6.0, y - 3.5)], 1.4, TEXT);
        pen.ring((x - 3.0, y - 3.5), 2.2, false, TEXT);
        pen.lines(&[(x - 6.0, y + 3.5), (x - 1.0, y + 3.5)], 1.4, TEXT);
        pen.ring((x + 3.0, y + 3.5), 2.2, false, TEXT);
    } else {
        pen.lines(
            &[
                (x, y - 6.0),
                (x + 7.0, y + 6.0),
                (x - 7.0, y + 6.0),
                (x, y - 6.0),
            ],
            1.4,
            WARNING,
        );
        pen.text(area.x + 32.0, y + 4.0, state.not_secure, SMALL, WARNING);
    }

    let (start, scroll) = address_text(state, pen.fonts);
    let baseline = area.y + 21.0;
    let text = state.address.text();
    if text.is_empty() {
        pen.text(start, baseline, state.placeholder, NORMAL, DIM);
    }
    if !state.editing {
        let room = area.x + area.width - 12.0 - start;
        let shown = fit(pen.fonts, NORMAL, text, room);
        // The host stands out, so a misleading path is easier to notice.
        let host = shown.find('/').unwrap_or(shown.len());
        let host = if state.security == Security::Internal {
            shown.len()
        } else {
            host
        };
        pen.text(start, baseline, &shown[..host], NORMAL, TEXT);
        let after = start + pen.fonts.width(NORMAL, &shown[..host]);
        pen.text(after, baseline, &shown[host..], NORMAL, DIM);
        return;
    }
    // Scrolled text must not run over the icon: skip characters left of the start.
    let mut x = start - scroll;
    let mut from = 0;
    for (at, char) in text.char_indices() {
        if x >= start - 0.01 {
            break;
        }
        x += pen.fonts.advance(NORMAL, char);
        from = at + char.len_utf8();
    }
    let selection = state.address.selection();
    let end = area.x + area.width - 8.0;
    let place = |pen: &Pen, at: usize| x + pen.fonts.width(NORMAL, &text[from..at.max(from)]);
    if !selection.is_empty() {
        let (left, right) = (
            place(pen, selection.start),
            place(pen, selection.end).min(end),
        );
        pen.fill(rect(left, area.y + 6.0, right - left, 20.0), SELECTION);
    }
    let mut room = end - x;
    let visible = text[from..].char_indices().find(|(_, char)| {
        room -= pen.fonts.advance(NORMAL, *char);
        room < 0.0
    });
    let to = visible.map_or(text.len(), |(at, _)| from + at);
    pen.text(x, baseline, &text[from..to], NORMAL, TEXT);
    let cursor = place(pen, state.address.cursor());
    pen.fill(rect(cursor, area.y + 7.0, 1.0, 18.0), TEXT);
}

fn menu(state: &State, pen: &mut Pen) {
    let (Some(items), Some(area)) = (state.menu, state.menu_box()) else {
        return;
    };
    let edge = rect(
        area.x - 1.0,
        area.y - 1.0,
        area.width + 2.0,
        area.height + 2.0,
    );
    pen.rounded(edge, 9.0, Color::rgb(0x4a4a4d));
    pen.rounded(area, 8.0, Color::rgb(0x27272a));
    for (index, item) in items.iter().enumerate() {
        let Some(row) = state.menu_row(index) else {
            continue;
        };
        if state.hover == Some(Hit::MenuItem(index)) {
            let inner = rect(row.x + 4.0, row.y, row.width - 8.0, row.height);
            pen.rounded(inner, 6.0, HOVER);
        }
        let baseline = row.y + 20.0;
        pen.text(row.x + 18.0, baseline, item.label, SMALL, TEXT);
        let width = pen.fonts.width(SMALL, item.shortcut);
        let x = row.x + row.width - 18.0 - width;
        pen.text(x, baseline, item.shortcut, SMALL, DIM);
    }
}
