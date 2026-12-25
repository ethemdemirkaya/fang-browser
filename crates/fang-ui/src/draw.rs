use crate::icons::{self, Icon};
use crate::motion;
use crate::{
    BAR_HEIGHT, BAR_LEFT, BAR_TEXT_MAX, CONTROL_WIDTH, HEIGHT, Hit, STRIP_HEIGHT, Security, State,
    TOOLBAR_HEIGHT, TabView, TextField, rect,
};
use fang_css::{Color, Family};
use fang_image::Image;
use fang_layout::Rect;
use fang_paint::Canvas;
use fang_text::{Font, Fonts};

pub const FIELD: Color = Color::rgb(0x1c1c1d);
pub const TEXT: Color = Color::rgb(0xe9e9ea);
/// The cream of the logo.
pub const ICON: Color = Color::rgb(0xfff6e8);
pub const DIM: Color = Color::rgb(0xa5a5a9);
const DISABLED: Color = Color::rgb(0x6c6c70);
pub const SELECTION: Color = Color::rgb(0x2f5fb3);
pub const ACCENT: Color = Color::rgb(0xe5432d);
pub const WARNING: Color = Color::rgb(0xf0b45a);
const CLOSE_HOVER: Color = Color::rgb(0xc42b1c);
pub const HOVER: Color = Color {
    a: 26,
    ..Color::WHITE
};

/// Pieces of the circle around the icon of a sleeping tab.
const DASHES: usize = 8;

const SMALL: Font = Font::new(Family::System, 12.0);
const NORMAL: Font = Font::new(Family::System, 14.0);

/// Draws in logical pixels.
pub struct Pen<'a, 'b> {
    pub canvas: &'a mut Canvas<'b>,
    pub fonts: &'a Fonts,
    pub scale: f32,
}

impl Pen<'_, '_> {
    fn scaled(&self, r: Rect) -> Rect {
        let s = self.scale;
        rect(r.x * s, r.y * s, r.width * s, r.height * s)
    }

    pub fn fill(&mut self, area: Rect, color: Color) {
        self.canvas.fill(self.scaled(area), color);
    }

    pub fn rounded(&mut self, area: Rect, radius: f32, color: Color) {
        self.canvas
            .rounded(self.scaled(area), radius * self.scale, color);
    }

    pub fn lines(&mut self, points: &[(f32, f32)], width: f32, color: Color) {
        let s = self.scale;
        for pair in points.windows(2) {
            let (from, to) = (pair[0], pair[1]);
            let (from, to) = ((from.0 * s, from.1 * s), (to.0 * s, to.1 * s));
            self.canvas.line(from, to, width * s, color);
        }
    }

    pub fn dot(&mut self, (x, y): (f32, f32), radius: f32, color: Color) {
        let size = 2.0 * radius;
        self.rounded(rect(x - radius, y - radius, size, size), radius, color);
    }

    pub fn ring(
        &mut self,
        center: (f32, f32),
        radius: f32,
        part: Option<(f32, f32)>,
        color: Color,
    ) {
        let s = self.scale;
        let center = (center.0 * s, center.1 * s);
        self.canvas.ring(center, radius * s, 1.5 * s, part, color);
    }

    pub fn text(&mut self, x: f32, baseline: f32, text: &str, font: Font, color: Color) {
        let s = self.scale;
        self.canvas
            .text(self.fonts, x * s, baseline * s, text, font.scaled(s), color);
    }

    pub fn flat(&mut self, flat: &fang_paint::Flat, (x, y): (f32, f32)) {
        let place = |at: f32| (at * self.scale).round() as i32;
        self.canvas.flat(flat, place(x), place(y));
    }

    /// Draws an icon in a square of `size`.
    pub fn icon(&mut self, icon: Icon, (x, y): (f32, f32), size: f32, color: Color) {
        let s = self.scale;
        self.canvas
            .outlines(icon, (x * s, y * s), size * s / icons::SIZE, color);
    }

    /// Like [`Self::icon`], turned clockwise by a number of quarters.
    pub fn turned_icon(
        &mut self,
        icon: Icon,
        turns: u8,
        (x, y): (f32, f32),
        size: f32,
        color: Color,
    ) {
        let turn = |point: (i8, i8)| (0..turns).fold(point, |(x, y), _| (y.saturating_neg(), x));
        let turned: Vec<Vec<_>> = icon
            .iter()
            .map(|outline| outline.iter().copied().map(turn).collect())
            .collect();
        let turned: Vec<_> = turned.iter().map(Vec::as_slice).collect();
        let s = self.scale;
        self.canvas
            .outlines(&turned, (x * s, y * s), size * s / icons::SIZE, color);
    }

    /// Draws the picture of a site, or the globe if it has none.
    pub fn site_icon(
        &mut self,
        picture: Option<&Image>,
        (x, y): (f32, f32),
        size: f32,
        color: Color,
    ) {
        match picture {
            Some(picture) => {
                let half = size / 2.0;
                let area = self.scaled(rect(x - half, y - half, size, size));
                self.canvas.picture(area, area, picture);
            }
            None => self.icon(icons::GLOBE, (x, y), size, color),
        }
    }

    /// The picture of a site whose tab sleeps: small and pale, in a broken circle.
    fn sleeping_icon(&mut self, picture: Option<&Image>, center: (f32, f32)) {
        let pale = picture.map(|picture| Image {
            // The colours are already multiplied with the transparency.
            pixels: picture.pixels.iter().map(|part| part / 2).collect(),
            ..*picture
        });
        self.site_icon(pale.as_ref(), center, 12.0, DISABLED);
        for dash in 0..DASHES {
            let turn = std::f32::consts::TAU / DASHES as f32;
            let part = (dash as f32 * turn, turn * 0.4);
            self.ring(center, 10.0, Some(part), DISABLED);
        }
    }

    fn cross(&mut self, (x, y): (f32, f32), half: f32, color: Color) {
        self.lines(&[(x - half, y - half), (x + half, y + half)], 1.2, color);
        self.lines(&[(x - half, y + half), (x + half, y - half)], 1.2, color);
    }
}

pub fn center(area: Rect) -> (f32, f32) {
    (area.x + area.width / 2.0, area.y + area.height / 2.0)
}

/// Shortens text to fit, with "…" at the end.
pub fn fit<'a>(fonts: &Fonts, font: Font, text: &'a str, width: f32) -> std::borrow::Cow<'a, str> {
    if fonts.width(font, text) <= width {
        return text.into();
    }
    let (end, _) = fonts.fit(font, text, width - fonts.advance(font, '…'));
    format!("{}…", text[..end].trim_end()).into()
}

/// Shortens the name of a file in the middle. Its ending is the part that tells what it is.
pub fn fit_file<'a>(
    fonts: &Fonts,
    font: Font,
    name: &'a str,
    width: f32,
) -> std::borrow::Cow<'a, str> {
    if fonts.width(font, name) <= width {
        return name.into();
    }
    let mut from = name.len().saturating_sub(12);
    while !name.is_char_boundary(from) {
        from += 1;
    }
    let rest = &name[from..];
    let room = width - fonts.width(font, rest) - fonts.advance(font, '…');
    if room <= 0.0 {
        return fit(fonts, font, name, width);
    }
    let (end, _) = fonts.fit(font, &name[..from], room);
    format!("{}…{rest}", &name[..end]).into()
}

pub fn draw(state: &State, fonts: &Fonts, canvas: &mut Canvas, scale: f32) {
    let mut pen = Pen {
        canvas,
        fonts,
        scale,
    };
    let colors = state.palette();
    pen.fill(rect(0.0, 0.0, state.width, STRIP_HEIGHT), colors.strip);
    pen.fill(
        rect(0.0, STRIP_HEIGHT, state.width, TOOLBAR_HEIGHT),
        colors.toolbar,
    );
    pen.fill(rect(0.0, HEIGHT - 1.0, state.width, 1.0), colors.line);
    tabs(state, &mut pen);
    controls(state, &mut pen);
    toolbar(state, &mut pen);
    crate::downloads::draw(state, &mut pen);
    address(state, &mut pen);
    bar(state, &mut pen);
}

/// The light under the mouse. Nothing for a glow of 0.
pub fn lit(glow: f32) -> Color {
    Color {
        a: (f32::from(HOVER.a) * glow).round() as u8,
        ..HOVER
    }
}

fn tabs(state: &State, pen: &mut Pen) {
    let colors = state.palette();
    for closing in state.moving.closing {
        let area = rect(closing.x, crate::TAB_TOP, closing.width, crate::TAB_HEIGHT);
        tab(
            &closing.tab,
            area,
            closing.active.then_some(colors.toolbar),
            0.0,
            None,
            state.spin,
            pen,
        );
    }
    // A tab that is being moved is drawn last, above the others.
    let moving = state.dragged.map(|(index, _)| index);
    let order = (0..state.tabs.len()).filter(|index| Some(*index) != moving);
    for index in order.chain(moving) {
        let Some(view) = state.tabs.get(index) else {
            continue;
        };
        let area = state.tab(index);
        let active = index == state.active;
        let glow = state.glow(Hit::Tab(index));
        let close = state
            .tab_close(index)
            .map(|close| (close, state.glow(Hit::CloseTab(index))));
        let ground = active.then_some(colors.toolbar);
        tab(view, area, ground, glow, close, state.spin, pen);
        if !active && index + 1 != state.active {
            let x = area.x + area.width + 2.0;
            pen.fill(rect(x, area.y + 8.0, 1.0, 16.0), colors.separator);
        }
    }
    let new = state.new_tab();
    pen.rounded(new, 8.0, lit(state.glow(Hit::NewTab)));
    pen.icon(icons::PLUS, center(new), 15.0, ICON);
}

/// One tab. Only the active one has a `ground`. `close` is the place of its cross and the light there.
fn tab(
    tab: &TabView,
    area: Rect,
    ground: Option<Color>,
    glow: f32,
    close: Option<(Rect, f32)>,
    spin: f32,
    pen: &mut Pen,
) {
    let active = ground.is_some();
    pen.rounded(area, 8.0, ground.unwrap_or(lit(glow)));
    // While it opens or closes, there may be no room for anything.
    if area.width < 32.0 {
        return;
    }
    let color = if active { TEXT } else { DIM };
    let left = if tab.pinned { 18.0 } else { 20.0 };
    let (x, y) = (area.x + left, area.y + area.height / 2.0);
    // A very narrow active tab has room for the close button only.
    if close.is_none_or(|(close, _)| close.x > area.x + 30.0) {
        if tab.loading {
            let (start, length) = motion::loading_arc(spin);
            let part = (start.to_radians(), length.to_radians());
            pen.ring((x, y), 6.0, Some(part), ACCENT);
        } else if tab.asleep {
            pen.sleeping_icon(tab.icon, (x, y));
        } else {
            pen.site_icon(tab.icon, (x, y), 16.0, color);
        }
    }
    let end = close.map_or(area.x + area.width, |(close, _)| close.x);
    let room = end - area.x - 36.0 - 4.0;
    if room > 12.0 && !tab.pinned {
        let title = fit(pen.fonts, SMALL, tab.title, room);
        pen.text(area.x + 36.0, y + 4.0, &title, SMALL, color);
    }
    if let Some((close, light)) = close {
        pen.rounded(close, 5.0, lit(light));
        let shown = if active { 1.0 } else { glow };
        let color = Color {
            a: (255.0 * shown).round() as u8,
            ..ICON
        };
        pen.icon(icons::STOP, center(close), 11.0, color);
    }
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
        state.palette().strip,
    );
    for (slot, hit) in [Hit::Close, Hit::Maximize, Hit::Minimize]
        .into_iter()
        .enumerate()
    {
        let area = state.control(slot);
        let glow = state.glow(hit);
        let color = if hit == Hit::Close {
            Color {
                a: (255.0 * glow).round() as u8,
                ..CLOSE_HOVER
            }
        } else {
            lit(glow)
        };
        pen.fill(area, color);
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
        (
            state.bookmark_button(),
            Hit::Bookmark,
            state.bookmarked.is_some(),
        ),
        (state.menu_button(), Hit::Menu, true),
    ];
    for (area, hit, enabled) in buttons {
        let open = hit == Hit::Menu && state.menu_open;
        if enabled {
            let glow = if open { 1.0 } else { state.glow(hit) };
            pen.rounded(area, 8.0, lit(glow));
        }
        let icon = match hit {
            Hit::Back => icons::BACK,
            Hit::Forward => icons::FORWARD,
            Hit::Reload if loading => icons::STOP,
            Hit::Reload => icons::RELOAD,
            // Without its inner outline the icon is filled.
            Hit::Bookmark if state.bookmarked == Some(true) => &icons::BOOKMARK[..1],
            Hit::Bookmark => icons::BOOKMARK,
            _ => icons::MENU,
        };
        let color = match hit {
            _ if !enabled => DISABLED,
            Hit::Bookmark if state.bookmarked == Some(true) => ACCENT,
            _ => ICON,
        };
        pen.icon(icon, center(area), 19.0, color);
    }
    if let (Some(name), Some(area)) = (state.private, state.private_sign(pen.fonts)) {
        pen.rounded(area, 13.0, state.palette().field);
        let (x, y) = (area.x + 16.0, area.y + area.height / 2.0);
        pen.icon(icons::PRIVATE, (x, y), 17.0, ICON);
        if area.width > crate::PRIVATE_SIGN {
            pen.text(area.x + 29.0, y + 4.0, name, SMALL, TEXT);
        }
    }
}

/// Around the name of a search engine in the address bar, and after it.
const ENGINE_SPACE: f32 = 26.0;

fn engine<'a>(state: &State<'a>) -> Option<&'a str> {
    state.engine.filter(|_| state.editing)
}

/// Where the text of the address bar is.
pub fn address_text(state: &State, fonts: &Fonts) -> Rect {
    let area = state.address();
    let mut start = area.x + 38.0;
    if !state.editing && state.security == Security::NotSecure {
        start += fonts.width(SMALL, insecure_label(state)) + 10.0;
    }
    if let Some(engine) = engine(state) {
        start += fonts.width(SMALL, engine) + ENGINE_SPACE;
    }
    let shields = match state.shields {
        Some(_) => crate::shields::WIDTH - 6.0,
        None => 0.0,
    };
    let key = state.key.map_or(0.0, |_| crate::key::WIDTH);
    let end = area.x + area.width - 12.0 - shields - key;
    rect(start, area.y, (end - start).max(0.0), 32.0)
}

/// The words next to the warning sign. A narrow window needs the room for the address.
fn insecure_label<'a>(state: &State<'a>) -> &'a str {
    if state.address().width < 250.0 {
        ""
    } else {
        state.not_secure
    }
}

/// Byte offset in the address text for a mouse position.
pub fn address_offset(state: &State, fonts: &Fonts, x: f32) -> usize {
    let area = address_text(state, fonts);
    text_offset(fonts, area, state.address, state.editing, x)
}

/// How far the text is moved to keep the cursor visible.
fn text_scroll(fonts: &Fonts, field: &TextField, width: f32) -> f32 {
    let cursor = fonts.width(NORMAL, &field.text()[..field.cursor()]);
    (cursor - width).max(0.0)
}

/// Byte offset in a text field, whose text starts at the left edge of `area`.
pub fn text_offset(fonts: &Fonts, area: Rect, field: &TextField, focused: bool, x: f32) -> usize {
    if let Some(dots) = field.dots() {
        return field.behind_dots(text_offset(fonts, area, &dots, focused, x));
    }
    let scroll = if focused {
        text_scroll(fonts, field, area.width)
    } else {
        0.0
    };
    let mut left = x - area.x + scroll;
    let mut at = 0;
    for (end, advance) in fonts.clusters(NORMAL, field.text()) {
        if left < advance / 2.0 {
            break;
        }
        left -= advance;
        at = end;
    }
    at
}

/// Draws the text of a field with selection and cursor. `area` is 32 high.
pub fn draw_field(pen: &mut Pen, area: Rect, field: &TextField, focused: bool) {
    if let Some(dots) = field.dots() {
        return draw_field(pen, area, &dots, focused);
    }
    let text = field.text();
    let baseline = area.y + 21.0;
    if !focused {
        let shown = fit(pen.fonts, NORMAL, text, area.width);
        pen.text(area.x, baseline, &shown, NORMAL, TEXT);
        return;
    }
    // Scrolled text must not run over the edge: skip characters left of the start.
    let mut x = area.x - text_scroll(pen.fonts, field, area.width);
    let mut from = 0;
    for (end, advance) in pen.fonts.clusters(NORMAL, text) {
        if x >= area.x - 0.01 {
            break;
        }
        x += advance;
        from = end;
    }
    let selection = field.selection();
    let end = area.x + area.width + 4.0;
    let place = |pen: &Pen, at: usize| x + pen.fonts.width(NORMAL, &text[from..at.max(from)]);
    if !selection.is_empty() {
        let (left, right) = (
            place(pen, selection.start),
            place(pen, selection.end).min(end),
        );
        pen.fill(rect(left, area.y + 6.0, right - left, 20.0), SELECTION);
    }
    let to = from + pen.fonts.fit(NORMAL, &text[from..], end - x).0;
    pen.text(x, baseline, &text[from..to], NORMAL, TEXT);
    let cursor = place(pen, field.cursor());
    pen.fill(rect(cursor, area.y + 7.0, 1.0, 18.0), TEXT);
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
        pen.rounded(ring, 10.0, state.palette().ring);
    }
    pen.rounded(area, 8.0, state.palette().field);
    if !state.editing {
        pen.rounded(area, 8.0, lit(state.glow(Hit::Address) * 0.46));
    }
    if let Some(button) = state.site_button(pen.fonts) {
        pen.rounded(button, 6.0, lit(state.glow(Hit::Site)));
    }
    if let Some(engine) = engine(state) {
        let width = pen.fonts.width(SMALL, engine) + 16.0;
        let label = rect(area.x + 34.0, area.y + 5.0, width, 22.0);
        pen.rounded(label, 5.0, SELECTION);
        pen.text(label.x + 8.0, area.y + 20.0, engine, SMALL, TEXT);
    }
    crate::shields::draw(state, pen);
    crate::key::draw(state, pen);
    let (x, y) = (area.x + 16.0, area.y + 16.0);
    if state.editing || state.security == Security::Internal {
        pen.icon(icons::SEARCH, (x, y), 17.0, ICON);
    } else if state.security == Security::Secure {
        pen.icon(icons::SITE_SETTINGS, (x, y), 17.0, ICON);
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
        let label = insecure_label(state);
        pen.text(area.x + 32.0, y + 4.0, label, SMALL, WARNING);
    }

    let inside = address_text(state, pen.fonts);
    let baseline = area.y + 21.0;
    let text = state.address.text();
    if text.is_empty() && engine(state).is_none() {
        pen.text(inside.x, baseline, state.placeholder, NORMAL, DIM);
    }
    if state.editing {
        return draw_field(pen, inside, state.address, true);
    }
    let shown = fit(pen.fonts, NORMAL, text, inside.width);
    // The host stands out, so a misleading path is easier to notice.
    let host = if state.security == Security::Internal {
        shown.len()
    } else {
        shown.find('/').unwrap_or(shown.len())
    };
    pen.text(inside.x, baseline, &shown[..host], NORMAL, TEXT);
    let after = inside.x + pen.fonts.width(NORMAL, &shown[..host]);
    pen.text(after, baseline, &shown[host..], NORMAL, DIM);
}

fn bar(state: &State, pen: &mut Pen) {
    let Some(bar) = &state.bar else {
        return;
    };
    let colors = state.palette();
    let ground = rect(0.0, HEIGHT - 1.0, state.width, BAR_HEIGHT);
    pen.fill(ground, colors.toolbar);
    let bottom = HEIGHT + BAR_HEIGHT - 1.0;
    pen.fill(rect(0.0, bottom, state.width, 1.0), colors.line);
    if bar.items.is_empty() {
        let room = state.width - 200.0;
        let hint = fit(pen.fonts, SMALL, bar.hint, room);
        pen.text(BAR_LEFT + 8.0, HEIGHT + 19.0, &hint, SMALL, DIM);
    }
    for (area, hit) in state.bar_places(pen.fonts) {
        pen.rounded(area, 6.0, lit(state.glow(hit)));
        let (title, folder) = match hit {
            Hit::BarItem(index) => (bar.items[index].title, bar.items[index].folder),
            Hit::BarOther => (bar.other.unwrap_or_default(), true),
            _ => {
                pen.turned_icon(icons::FORWARD, 1, center(area), 13.0, ICON);
                continue;
            }
        };
        let (mut x, y) = (area.x + 8.0, area.y + area.height / 2.0);
        if !folder {
            let icon = match hit {
                Hit::BarItem(index) => bar.items[index].icon,
                _ => None,
            };
            let size = if icon.is_some() { 16.0 } else { 14.0 };
            pen.site_icon(icon, (x + 7.0, y), size, DIM);
            x += 20.0;
        }
        let title = fit(pen.fonts, SMALL, title, BAR_TEXT_MAX + 0.1);
        pen.text(x, y + 4.0, &title, SMALL, TEXT);
        if folder {
            let x = area.x + area.width - 12.0;
            let arrow = [(x - 3.5, y - 1.5), (x, y + 2.0), (x + 3.5, y - 1.5)];
            pen.lines(&arrow, 1.3, DIM);
        }
    }
}
