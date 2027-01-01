//! What the window looks like right now.

use super::input::{Drag, Over, SCROLLBAR, thumb};
use super::{Action, App, Focus, Inner, Notice, Overlay, count_tabs};
use crate::notice;
use crate::page::is_sandboxed;
use crate::profile::BarMode;
use crate::strings::strings;
use crate::tabs::is_web;
use fang_css::Color;
use fang_layout::Rect;
use fang_net::Url;
use fang_paint::Canvas;
use fang_ui::{
    Bar, BarItem, Button, Element, Hit, Look, Moving, Security, State, TabView, Type, draw_panel,
    icons, text_width,
};
use std::borrow::Cow;

/// Background of an empty tab and of the browser's own pages.
pub const GROUND: Color = Color::rgb(0x121212);
const NOTICE_HEIGHT: f32 = 40.0;
/// Width of the content of the browser's own pages.
const COLUMN: f32 = 760.0;

pub fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// Puts together a panel from top to bottom.
#[derive(Default)]
pub struct Panel<'a> {
    pub elements: Vec<Element<'a, Action>>,
}

impl<'a> Panel<'a> {
    pub fn add(&mut self, area: Rect, look: Look<'a>, action: Option<Action>) {
        self.elements.push(Element { area, look, action });
    }

    pub fn text(&mut self, area: Rect, text: impl Into<Cow<'a, str>>, kind: Type) {
        let text = text.into();
        let dim = false;
        self.add(area, Look::Text { text, kind, dim }, None);
    }

    pub fn dim(&mut self, area: Rect, text: impl Into<Cow<'a, str>>) {
        let (text, kind, dim) = (text.into(), Type::Small, true);
        self.add(area, Look::Text { text, kind, dim }, None);
    }

    pub fn button(
        &mut self,
        area: Rect,
        label: impl Into<Cow<'a, str>>,
        kind: Button,
        action: Action,
    ) {
        let label = label.into();
        self.add(area, Look::Button { label, kind }, Some(action));
    }

    pub fn icon(&mut self, area: Rect, icon: icons::Icon, turns: u8, action: Action) {
        self.add(area, Look::Icon(icon, turns), Some(action));
    }

    pub fn check(&mut self, area: Rect, label: impl Into<Cow<'a, str>>, on: bool, action: Action) {
        let label = label.into();
        self.add(area, Look::Check { label, on }, Some(action));
    }

    pub fn field(
        &mut self,
        area: Rect,
        field: &'a fang_ui::TextField,
        placeholder: &'a str,
        focus: Focus,
        now: Focus,
    ) {
        let look = Look::Field {
            field,
            focused: focus == now,
            placeholder,
        };
        self.add(area, look, Some(Action::Focus(focus)));
    }
}

impl App {
    pub fn button_width(&self, label: &str) -> f32 {
        text_width(&self.fonts, Type::Small, label).ceil() + 28.0
    }

    /// Pixels per logical pixel.
    pub fn scale(&self) -> f32 {
        let window = self.window.as_ref();
        window.map_or(1.0, |window| window.scale_factor() as f32)
    }

    /// Left edge and width of the content of the browser's own pages.
    pub fn column(&self) -> (f32, f32) {
        let view = self.viewport().width - SCROLLBAR;
        let width = (view - 32.0).min(COLUMN);
        (((view - width) / 2.0).max(16.0), width)
    }

    pub fn chrome_shown(&self) -> bool {
        !self.full_screen || self.reveal || self.focus == Focus::Address
    }

    fn bar_shown(&self) -> bool {
        match self.settings.bar {
            BarMode::Always => true,
            BarMode::NewTab => {
                self.tabs.current().url().is_none() || matches!(self.inner, Some(Inner::Start(_)))
            }
            BarMode::Never => false,
        }
    }

    /// Height of tabs, toolbar and bookmark bar.
    pub fn chrome_height(&self) -> f32 {
        fang_ui::HEIGHT
            + if self.bar_shown() {
                fang_ui::BAR_HEIGHT
            } else {
                0.0
            }
    }

    /// Where the page starts.
    pub fn top(&self) -> f32 {
        if self.full_screen {
            return 0.0;
        }
        self.chrome_height() + self.notices.len() as f32 * NOTICE_HEIGHT
    }

    pub fn with_state<T>(&self, run: impl FnOnce(&State) -> T) -> T {
        let text = strings();
        let tabs = self.tabs.list().iter();
        let views: Vec<_> = tabs
            .map(|tab| TabView {
                title: self.title(tab),
                loading: tab.request.is_some(),
                asleep: tab.is_waiting(),
                icon: self.tab_icon(tab).map(|icon| &**icon),
                pinned: tab.pinned,
            })
            .collect();
        let bar = self.bar.iter();
        let items: Vec<_> = bar
            .map(|mark| BarItem {
                title: mark_title(mark),
                folder: mark.url.is_none(),
                icon: mark.url.as_ref().and_then(|url| self.site_icon(url)),
            })
            .collect();
        let now = self.motion.now();
        let places = self.motion.places(self.tabs.list(), now, self.scale());
        let closing: Vec<_> = self.motion.closing(now).collect();
        let light = match self.over {
            Over::Chrome(hit) => Some(hit),
            _ => None,
        };
        let glow = self.motion.glow(light, now);
        let tab = self.tabs.current();
        let url = tab.url();
        let failed = tab
            .loaded
            .as_ref()
            .is_some_and(|loaded| loaded.problem.is_some());
        run(&State {
            width: self.size.0,
            tabs: &views,
            active: self.tabs.active(),
            spin: self.started.elapsed().as_secs_f32(),
            address: &self.address,
            editing: self.focus == Focus::Address,
            engine: self.omnibox.engine_name(),
            placeholder: text.placeholder,
            private: self.private.then_some(text.private),
            not_secure: text.not_secure,
            security: match url.map(Url::scheme) {
                _ if failed => Security::Internal,
                Some("https") => Security::Secure,
                Some("http") => Security::NotSecure,
                _ => Security::Internal,
            },
            can_back: tab.can_travel(false),
            can_forward: tab.can_travel(true),
            bookmarked: url
                .is_some_and(is_web)
                .then(|| self.current_mark().is_some()),
            maximized: self.window.as_ref().is_some_and(|w| w.is_maximized()),
            glow: &glow,
            menu_open: matches!(&self.overlay, Overlay::Popup(popup) if popup.main),
            shields: self.shields_view(),
            shields_open: matches!(&self.overlay, Overlay::Shields(_)),
            downloads: self.downloads_view(),
            bar: self.bar_shown().then_some(Bar {
                items: &items,
                other: self.has_other.then_some(text.other_folder),
                hint: text.bar_hint,
            }),
            dragged: match self.drag {
                Drag::Tab {
                    index,
                    grip,
                    moving: true,
                    ..
                } => Some((index, self.mouse.0 - grip)),
                _ => None,
            },
            moving: Moving {
                tabs: &places,
                closing: &closing,
                end: self.motion.end(now).filter(|_| !places.is_empty()),
                widest: self.motion.widest,
            },
        })
    }

    /// Notices, the find bar, and what is under the address bar.
    fn base_panels(&self) -> Panel<'_> {
        let mut panel = Panel::default();
        let text = strings();
        let mut y = self.chrome_height();
        if !self.full_screen {
            for (index, notice) in self.notices.iter().enumerate() {
                let area = rect(0.0, y, self.size.0, NOTICE_HEIGHT);
                panel.add(area, Look::Ground(Color::rgb(0x27272a)), None);
                let line = rect(0.0, y + NOTICE_HEIGHT - 1.0, self.size.0, 1.0);
                panel.add(line, Look::Line, None);
                let close = rect(self.size.0 - 36.0, y + 7.0, 26.0, 26.0);
                panel.icon(close, icons::STOP, 0, Action::Dismiss(index));
                let mut end = close.x - 10.0;
                let message = match notice {
                    Notice::Text(message) => Cow::Borrowed(message.as_str()),
                    Notice::Restore => {
                        let width = self.button_width(text.restore);
                        end -= width + 10.0;
                        let area = rect(end + 10.0, y + 6.0, width, 28.0);
                        let accept = Action::Accept(index);
                        panel.button(area, text.restore, Button::Primary, accept);
                        let count = count_tabs(&self.offer).to_string();
                        text.restore_question.replace("{}", &count).into()
                    }
                };
                panel.text(
                    rect(16.0, y, end - 16.0, NOTICE_HEIGHT),
                    message,
                    Type::Small,
                );
                y += NOTICE_HEIGHT;
            }
        }
        self.find_panel(self.top(), &mut panel);
        self.suggestion_panel(&mut panel);
        panel
    }

    /// Everything that is drawn above page and toolbar.
    pub fn panels(&self) -> Vec<Element<'_, Action>> {
        let mut panel = self.base_panels();
        match &self.overlay {
            Overlay::None => {}
            Overlay::Popup(popup) => self.popup_panel(popup, &mut panel),
            Overlay::Editor(editor) => self.editor_panel(editor, &mut panel),
            Overlay::Clear(dialog) => self.clear_panel(dialog, &mut panel),
            Overlay::Close(dialog) => self.close_panel(dialog, &mut panel),
            Overlay::Resend => self.resend_panel(&mut panel),
            Overlay::Insecure(_) => self.insecure_panel(&mut panel),
            Overlay::DeleteFolder(_, count) => self.delete_folder_panel(*count, &mut panel),
            Overlay::Site(bubble) => self.site_panel(bubble, &mut panel),
            Overlay::Downloads => self.downloads_bubble(&mut panel),
            Overlay::Engine(dialog) => self.engine_panel(dialog, &mut panel),
            Overlay::Shields(shields) => self.shields_panel(shields, &mut panel),
            Overlay::Filter(dialog) => self.filter_panel(dialog, &mut panel),
            Overlay::Awake(dialog) => self.awake_panel(dialog, &mut panel),
        }
        panel.elements
    }

    /// Index of the first element of the menu, bubble or dialog in [`Self::panels`].
    pub fn overlay_start(&self) -> usize {
        self.base_panels().elements.len()
    }

    /// A dialog in the middle, over a darkened window. Returns the area for its content.
    pub fn dialog_box(&self, width: f32, height: f32, panel: &mut Panel) -> Rect {
        let (all_width, all_height) = self.size;
        let shade = Color {
            a: 140,
            ..Color::BLACK
        };
        let all = rect(0.0, 0.0, all_width, all_height);
        panel.add(all, Look::Ground(shade), Some(Action::Cancel));
        let width = width.min(all_width - 16.0);
        let x = (all_width - width) / 2.0;
        let y = ((all_height - height) / 3.0).max(8.0);
        panel.add(rect(x, y, width, height), Look::Box, None);
        rect(x + 24.0, y + 20.0, width - 48.0, height - 40.0)
    }

    /// The two buttons at the bottom right of a dialog.
    pub fn dialog_buttons(&self, inside: Rect, confirm: &'static str, panel: &mut Panel) {
        let cancel = strings().cancel;
        let y = inside.y + inside.height - 32.0;
        let width = self.button_width(cancel);
        let x = inside.x + inside.width - width;
        panel.button(
            rect(x, y, width, 32.0),
            cancel,
            Button::Plain,
            Action::Cancel,
        );
        let width = self.button_width(confirm);
        let x = x - width - 8.0;
        let area = rect(x, y, width, 32.0);
        panel.button(area, confirm, Button::Primary, Action::Confirm);
    }

    /// The content of the browser's own page, in the visible area and in CSS pixels.
    pub fn inner_elements(&self) -> Vec<Element<'_, Action>> {
        let mut panel = Panel::default();
        match &self.inner {
            Some(Inner::History(page)) => self.history_panel(page, &mut panel),
            Some(Inner::Bookmarks(page)) => self.marks_panel(page, &mut panel),
            Some(Inner::Downloads(page)) => self.downloads_panel(page, &mut panel),
            Some(Inner::Settings(page)) => self.settings_panel(page, &mut panel),
            Some(Inner::Start(page)) => self.start_panel(page, &mut panel),
            None => {}
        }
        panel.elements
    }

    pub fn inner_height(&self) -> f32 {
        match &self.inner {
            Some(Inner::History(page)) => page.height(),
            Some(Inner::Bookmarks(page)) => page.height(),
            Some(Inner::Downloads(page)) => self.downloads_height(page),
            Some(Inner::Settings(page)) => self.settings_height(page),
            Some(Inner::Start(_)) if self.private => self.private_height(),
            // Always fits, and leaves out what does not.
            Some(Inner::Start(_)) | None => 0.0,
        }
    }

    /// Title and search field that stay at the top of a page while its rows scroll.
    pub fn inner_header<'a>(&self, title: &'a str, height: f32, panel: &mut Panel<'a>) {
        let width = self.viewport().width;
        panel.add(rect(0.0, 0.0, width, height), Look::Ground(GROUND), None);
        let (x, _) = self.column();
        panel.text(rect(x, 20.0, 220.0, 32.0), title, Type::Title);
    }

    /// Draws the whole window. `scale` is pixels per logical pixel.
    pub fn draw(&self, canvas: &mut Canvas, scale: f32) {
        let width = canvas.width;
        let top = ((self.top() * scale).round() as usize).min(canvas.height);
        let mut below = Canvas {
            pixels: &mut canvas.pixels[top * width..],
            width,
            height: canvas.height - top,
        };
        self.draw_page(&mut below, scale);
        if self.chrome_shown() {
            self.with_state(|state| fang_ui::draw(state, &self.fonts, canvas, scale));
        }
        self.draw_card(canvas, scale);
        self.draw_panels(canvas, scale);
        if let Some((old, part)) = self.motion.old_window(self.motion.now())
            && old.len() == canvas.pixels.len()
        {
            canvas.fade_from(old, 0, part);
        }
    }

    fn draw_panels(&self, canvas: &mut Canvas, scale: f32) {
        let now = self.motion.now();
        let panels = self.panels();
        let start = self.overlay_start();
        // As in other programs, the choice in a menu does not lag behind the mouse.
        let hover = match self.over {
            Over::Panel(index) => vec![(index, 1.0)],
            _ => Vec::new(),
        };
        let Some(part) = self.motion.overlay(now) else {
            return draw_panel(&panels, &hover, &self.fonts, canvas, scale);
        };
        // The menu or dialog becomes visible little by little.
        let (base, overlay) = panels.split_at(start);
        draw_panel(base, &hover, &self.fonts, canvas, scale);
        let hover: Vec<_> = hover
            .iter()
            .filter_map(|(index, glow)| Some((index.checked_sub(start)?, *glow)))
            .collect();
        self.draw_softly(overlay, &hover, part, canvas, scale);
    }

    /// Draws a panel that is only partly visible yet.
    pub fn draw_softly(
        &self,
        overlay: &[Element<Action>],
        hover: &[(usize, f32)],
        part: f32,
        canvas: &mut Canvas,
        scale: f32,
    ) {
        let rows = |y: f32| ((y * scale).max(0.0) as usize).min(canvas.height);
        let top = overlay.iter().map(|element| element.area.y - 24.0);
        let top = rows(top.reduce(f32::min).unwrap_or(0.0));
        let end = overlay.iter().map(|e| e.area.y + e.area.height + 40.0);
        let end = rows(end.reduce(f32::max).unwrap_or(0.0)).max(top);
        let before = canvas.pixels[top * canvas.width..end * canvas.width].to_vec();
        draw_panel(overlay, hover, &self.fonts, canvas, scale);
        canvas.fade_from(&before, top, part);
    }

    /// Whether something may lie over the tabs and the toolbar, or over the page.
    pub fn is_covered(&self) -> bool {
        self.motion.has_card() || !self.panels().is_empty()
    }

    /// Draws the tabs and the toolbar only.
    pub fn draw_top(&self, canvas: &mut Canvas, scale: f32) {
        self.with_state(|state| fang_ui::draw(state, &self.fonts, canvas, scale));
    }

    /// Whether the sign of a loading tab can be seen.
    pub fn shows_loading(&self) -> bool {
        let window = self.window.as_ref();
        self.tabs.list().iter().any(|tab| tab.request.is_some())
            && self.chrome_shown()
            && window.is_some_and(|window| window.is_minimized() != Some(true))
    }

    /// Draws the page and mixes in what was there before, while a new page appears.
    pub fn draw_page(&self, canvas: &mut Canvas, scale: f32) {
        self.draw_content(canvas, scale);
        if let Some((old, part)) = self.motion.old_page(self.motion.now())
            && old.len() == canvas.pixels.len()
        {
            canvas.fade_from(old, 0, part);
        }
    }

    /// Draws only a part of the page that begins at `corner`, in device pixels. Returns `false`
    /// if there is more to draw than its pixels.
    pub fn draw_pixels(
        &self,
        canvas: &mut Canvas,
        corner: (u32, u32),
        (width, scale): (usize, f32),
    ) -> bool {
        let tab = self.tabs.current();
        let is_page = self.inner.is_none() && self.problem().is_none() && is_sandboxed();
        let is_soft = self.motion.old_page(self.motion.now()).is_some();
        let Some(loaded) = tab.loaded.as_ref().filter(|_| is_page && !is_soft) else {
            return false;
        };
        if !loaded.copy_part(canvas, corner) {
            return false;
        }
        self.draw_thumb(canvas, corner, (width, scale));
        true
    }

    fn draw_content(&self, canvas: &mut Canvas, scale: f32) {
        let tab = self.tabs.current();
        let zoom = scale * self.zoom();
        let problem = self.problem();
        match (&tab.loaded, &self.inner) {
            (_, Some(inner)) => {
                if !matches!(inner, Inner::Start(_)) || !self.draw_backdrop(canvas) {
                    canvas.pixels.fill(pixel(GROUND));
                }
                let mut elements = self.inner_elements();
                self.motion.place_switch(&mut elements);
                let glow = self.motion.inner_glow(self.over, &elements);
                draw_panel(&elements, &glow, &self.fonts, canvas, zoom);
            }
            (Some(_), None) if let Some(problem) = &problem => {
                problem.draw(&self.fonts, canvas, scale);
            }
            (Some(loaded), None) => {
                loaded.copy_to(canvas.pixels, canvas.width);
            }
            (None, None) => canvas.pixels.fill(pixel(GROUND)),
        }
        if !is_sandboxed() {
            notice::warn(strings().sandbox_off, &self.fonts, canvas, scale);
        }
        if problem.is_some() {
            return;
        }
        let width = canvas.width;
        self.draw_thumb(canvas, (0, 0), (width, scale));
    }

    /// Draws the scroll bar of a page that is `width` wide.
    fn draw_thumb(&self, canvas: &mut Canvas, corner: (u32, u32), (width, scale): (usize, f32)) {
        let view = self.viewport().height;
        let zoom = scale * self.zoom();
        let scroll = self.tabs.current().scroll;
        if let Some((thumb, length)) = thumb(view, self.page_height(), scroll) {
            let bar = Rect {
                x: width as f32 - (SCROLLBAR - 3.0) * scale - corner.0 as f32,
                y: thumb * zoom + 2.0 * scale - corner.1 as f32,
                width: (SCROLLBAR - 6.0) * scale,
                height: length * zoom - 4.0 * scale,
            };
            let color = Color {
                a: 150,
                ..Color::rgb(0x808080)
            };
            canvas.rounded(bar, SCROLLBAR * scale, color);
        }
    }

    /// Where a menu for this button goes, or else the position of the mouse.
    pub fn menu_place(&self, hit: Hit) -> (f32, f32) {
        match self.chrome_area(hit) {
            Some(area) => (area.x, area.y + area.height + 4.0),
            None => self.mouse,
        }
    }
}

pub fn pixel(color: Color) -> u32 {
    u32::from(color.r) << 16 | u32::from(color.g) << 8 | u32::from(color.b)
}

/// What a bookmark is called in lists.
pub fn mark_title(mark: &fang_store::Bookmark) -> &str {
    match (&mark.url, mark.title.is_empty()) {
        (Some(url), true) => url,
        _ => &mark.title,
    }
}
