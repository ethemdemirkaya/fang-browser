//! Mouse and keyboard.

use super::{Action, App, Focus, Overlay};
use crate::loader::Loader;
use crate::page::{Problem, Reload};
use crate::place::Place;
use fang_net::Url;
use fang_ui::motion::{KEY_SCROLL, wheel_length};
use fang_ui::{Hit, Look, Move, field_offset, hit_panel};
use std::time::{Duration, Instant};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{CursorIcon, ResizeDirection, Window};

/// CSS pixels per wheel step.
const WHEEL_STEP: f32 = 100.0;
const LINE_STEP: f32 = 40.0;
pub const SCROLLBAR: f32 = 14.0;
const MIN_THUMB: f32 = 30.0;
/// Distance from the window edge that resizes it.
const EDGE: f32 = 5.0;
/// How long a click waits for a busy page to tell which link it hits.
pub const LINK_TIME: Duration = Duration::from_millis(50);
const DOUBLE_CLICK: Duration = Duration::from_millis(500);
/// A tab moves only after the mouse did, so that a shaky click does not move it.
const DRAG_START: f32 = 5.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
    Back,
    Forward,
}

/// What is under the mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Over {
    Nothing,
    /// Part of a menu, dialog, notice or the find bar.
    Panel(usize),
    Chrome(Hit),
    /// Part of one of the browser's own pages.
    Inner(usize),
    Scrollbar,
    Page,
}

/// What holding the left mouse button does.
#[derive(Clone, Debug, PartialEq)]
pub enum Drag {
    None,
    Link(Url),
    /// Selecting text in the focused field. `fresh`: the click also focused it.
    Text {
        fresh: bool,
    },
    /// Distance from the top of the scrollbar thumb to the mouse.
    Scroll(f32),
    /// The page itself uses the mouse, for example to select text in a field.
    Page,
    /// Moving a tab. `grip` is the distance from its left edge to the mouse.
    Tab {
        index: usize,
        grip: f32,
        from: f32,
        moving: bool,
    },
}

/// Position and height of the scrollbar thumb, if the page does not fit.
pub fn thumb(view: f32, page: f32, scroll: f32) -> Option<(f32, f32)> {
    if page <= view || view <= MIN_THUMB {
        return None;
    }
    let height = (view * view / page).max(MIN_THUMB);
    Some((scroll / (page - view) * (view - height), height))
}

impl App {
    fn window(&self) -> Option<&Window> {
        self.window.as_deref()
    }

    /// Mouse position on the page area in CSS pixels, without scrolling.
    pub fn page_mouse(&self) -> (f32, f32) {
        let zoom = self.zoom();
        (self.mouse.0 / zoom, (self.mouse.1 - self.top()) / zoom)
    }

    pub fn find_over(&self) -> Over {
        let (x, y) = self.mouse;
        if x < 0.0 || y < 0.0 {
            return Over::Nothing;
        }
        if let Some(index) = hit_panel(&self.panels(), x, y) {
            return Over::Panel(index);
        }
        if self.chrome_shown() {
            let hit = self.with_state(|state| state.hit(&self.fonts, x, y));
            if let Some(hit) = hit {
                return Over::Chrome(hit);
            }
        }
        if x >= self.size.0 - SCROLLBAR && self.page_height() > self.viewport().height {
            return Over::Scrollbar;
        }
        let (x, y) = self.page_mouse();
        match hit_panel(&self.inner_elements(), x, y) {
            Some(index) => Over::Inner(index),
            None => Over::Page,
        }
    }

    /// What a click on the current position does, in panels and the browser's own pages.
    pub fn action(&self) -> Option<Action> {
        match self.over {
            Over::Panel(index) => self.panels().get(index)?.action,
            Over::Inner(index) => self.inner_elements().get(index)?.action,
            _ => None,
        }
    }

    fn page_has_text(&self) -> bool {
        let loaded = self.tabs.current().loaded.as_ref();
        loaded.is_some_and(|loaded| loaded.status.text)
    }

    /// The link under the mouse, as far as the page has already told. It is always a web
    /// address, so a page cannot lead to our own pages.
    pub fn link(&self) -> Option<&Url> {
        if self.over != Over::Page {
            return None;
        }
        self.tabs.current().loaded.as_ref()?.link.as_ref()
    }

    /// The button under the mouse on the page about a problem.
    pub fn over_notice_button(&self) -> Option<usize> {
        let (width, height) = self.size;
        let place = (self.mouse.0, self.mouse.1 - self.top());
        let notice = self.problem().filter(|_| self.over == Over::Page)?;
        notice.over_button(&self.fonts, (width, height - self.top()), place)
    }

    /// Where the mouse is on the page, if nothing lies over it there.
    pub fn pointer(&self) -> Option<(f32, f32)> {
        (self.over == Over::Page).then(|| self.page_mouse())
    }

    fn resize_edge(&self) -> Option<ResizeDirection> {
        let window = self.window()?;
        if window.is_maximized() || self.full_screen {
            return None;
        }
        let ((width, height), (x, y)) = (self.size, self.mouse);
        let (left, right) = (x < EDGE, x >= width - EDGE);
        let (top, bottom) = (y < EDGE, y >= height - EDGE);
        Some(match (top, bottom, left, right) {
            (true, _, true, _) => ResizeDirection::NorthWest,
            (true, _, _, true) => ResizeDirection::NorthEast,
            (_, true, true, _) => ResizeDirection::SouthWest,
            (_, true, _, true) => ResizeDirection::SouthEast,
            (true, ..) => ResizeDirection::North,
            (_, true, ..) => ResizeDirection::South,
            (_, _, true, _) => ResizeDirection::West,
            (_, _, _, true) => ResizeDirection::East,
            _ => return None,
        })
    }

    pub fn mouse_left(&mut self) {
        self.mouse = (-1.0, -1.0);
        self.over = Over::Nothing;
        self.redraw();
    }

    pub fn mouse_moved(&mut self, x: f32, y: f32) {
        self.mouse = (x, y);
        if self.full_screen {
            // The top edge brings back tabs and toolbar until the mouse leaves them.
            let reveal = y < 1.0 || (self.reveal && y < self.chrome_height());
            if reveal != self.reveal {
                self.reveal = reveal;
                self.redraw();
            }
        }
        let over = self.find_over();
        if over != self.over {
            let top = |over| matches!(over, Over::Chrome(_) | Over::Nothing | Over::Page);
            let only_top = top(over) && top(self.over);
            self.over = over;
            if only_top {
                self.redraw_top();
            } else {
                self.redraw();
            }
        }
        match self.drag {
            Drag::Text { .. } => {
                if let Some(at) = self.text_at_mouse()
                    && let Some(field) = self.field()
                    && at != field.cursor()
                {
                    field.place(at, true);
                    self.drag = Drag::Text { fresh: false };
                    self.redraw();
                }
            }
            Drag::Scroll(grip) => {
                let (view, page) = (self.viewport().height, self.page_height());
                if let Some((_, height)) = thumb(view, page, 0.0) {
                    let part = (self.page_mouse().1 - grip) / (view - height);
                    self.motion.stop_scroll();
                    self.set_scroll(part * (page - view));
                }
            }
            Drag::Tab {
                index,
                grip,
                from,
                moving,
            } => {
                if moving || (x - from).abs() > DRAG_START {
                    let to = self.with_state(|state| state.drop_place(index, x - grip));
                    if to != index {
                        self.tabs.move_to(index, to);
                        self.changed();
                    }
                    self.drag = Drag::Tab {
                        index: to,
                        grip,
                        from,
                        moving: true,
                    };
                    self.redraw();
                }
            }
            Drag::Page => self.drag_page(),
            Drag::Link(_) | Drag::None => {}
        }
        self.show_page(Duration::ZERO);
        self.update_cursor();
    }

    pub fn update_cursor(&self) {
        if let Some(window) = self.window() {
            let text = matches!(self.over, Over::Chrome(Hit::Address))
                || matches!(self.action(), Some(Action::Focus(_)))
                || (self.over == Over::Page && self.page_has_text());
            window.set_cursor(match self.resize_edge() {
                Some(edge) => edge.into(),
                None if text => CursorIcon::Text,
                None if self.link().is_some() || self.over_notice_button().is_some() => {
                    CursorIcon::Pointer
                }
                None => CursorIcon::Default,
            });
        }
    }

    /// Byte offset in the focused field for the mouse position.
    fn text_at_mouse(&self) -> Option<usize> {
        if self.focus == Focus::Address {
            let offset =
                self.with_state(|state| fang_ui::address_offset(state, &self.fonts, self.mouse.0));
            return Some(offset);
        }
        let own = Some(Action::Focus(self.focus));
        let find = |elements: Vec<fang_ui::Element<Action>>, x: f32| {
            let mut elements = elements.iter();
            let element = elements.find(|element| element.action == own)?;
            match element.look {
                Look::Field { field, .. } => {
                    Some(field_offset(&self.fonts, element.area, field, x))
                }
                _ => None,
            }
        };
        find(self.panels(), self.mouse.0)
            .or_else(|| find(self.inner_elements(), self.page_mouse().0))
    }

    pub fn click_field(&mut self, focus: Focus, double: bool) {
        let fresh = self.focus != focus;
        if fresh && focus == Focus::Address {
            self.edit_address();
        } else if fresh {
            self.focus = focus;
            self.sync();
            self.reset_omnibox();
        }
        let at = self.text_at_mouse();
        let extend = self.modifiers.shift_key();
        if let (Some(field), Some(at)) = (self.field(), at) {
            if double || (fresh && focus == Focus::Address) {
                field.select_all();
            } else {
                field.place(at, extend);
            }
        }
        if !double {
            let fresh = fresh && focus == Focus::Address;
            self.drag = Drag::Text { fresh };
        }
        if focus == Focus::Address {
            self.address_clicked();
        }
        self.redraw();
    }

    pub fn mouse_down(&mut self, button: Button) {
        // Things may have changed under a mouse that did not move.
        self.over = self.find_over();
        self.hide_card();
        self.forget_menu();
        match button {
            Button::Left => self.pressed(),
            Button::Middle => self.middle_pressed(),
            Button::Right => self.right_pressed(),
            Button::Back => self.travel(false),
            Button::Forward => self.travel(true),
        }
    }

    fn pressed(&mut self) {
        if let (Some(edge), Some(window)) = (self.resize_edge(), self.window()) {
            let _ = window.drag_resize_window(edge);
            return;
        }
        let now = Instant::now();
        let last = self.last_click.replace((now, self.mouse));
        let double = last.is_some_and(|(at, (x, y))| {
            let near = (self.mouse.0 - x).abs() < 5.0 && (self.mouse.1 - y).abs() < 5.0;
            now - at < DOUBLE_CLICK && near
        });
        self.clicks = if double { self.clicks % 3 + 1 } else { 1 };
        let in_panel = matches!(self.over, Over::Panel(_));
        if in_panel || matches!(self.over, Over::Inner(_)) {
            let action = self.action();
            if in_panel && self.is_menu_new() {
                return;
            }
            if !in_panel {
                self.leave_overlay();
            }
            if let Some(Action::Focus(focus)) = action {
                return self.click_field(focus, double);
            }
            // The button of the search field needs what is typed there.
            if !in_panel && action != Some(Action::StartSearch) && self.focus != Focus::Page {
                self.focus = Focus::Page;
                self.sync();
            }
            if let Some(action) = action {
                let switches = self.switches();
                self.press_action(action, self.modifiers.control_key());
                self.move_switches(&switches);
            }
            return;
        }
        // A click next to a menu only closes it.
        let popup = matches!(self.overlay, Overlay::Popup(_));
        let bubble = matches!(self.overlay, Overlay::Site(_));
        let shields = matches!(self.overlay, Overlay::Shields(_));
        let downloads = matches!(self.overlay, Overlay::Downloads);
        let login = matches!(self.overlay, Overlay::Login);
        self.leave_overlay();
        if self.over != Over::Chrome(Hit::Address) && self.focus != Focus::Page {
            self.focus = Focus::Page;
            self.sync();
        }
        match self.over {
            Over::Chrome(Hit::Menu) if popup => {}
            Over::Chrome(Hit::Site) if bubble => {}
            Over::Chrome(Hit::Shields) if shields => {}
            Over::Chrome(Hit::Downloads) if downloads => {}
            Over::Chrome(Hit::Key) if login => {}
            Over::Chrome(hit) => self.chrome_pressed(hit, double),
            Over::Scrollbar => {
                let y = self.page_mouse().1;
                let view = self.viewport().height;
                let scroll = self.tabs.current().scroll;
                if let Some((top, height)) = thumb(view, self.page_height(), scroll) {
                    if y < top {
                        self.glide(-view * 0.9, KEY_SCROLL);
                    } else if y >= top + height {
                        self.glide(view * 0.9, KEY_SCROLL);
                    } else {
                        self.drag = Drag::Scroll(y - top);
                    }
                }
            }
            Over::Page if !popup => {
                if let Some(button) = self.over_notice_button() {
                    return self.press_notice_button(button);
                }
                self.look_under_mouse();
                let loaded = self.tabs.current().loaded.as_ref();
                // Scripts of the page hear of the click first, and may prevent it.
                let clicks = loaded.is_some_and(|loaded| loaded.status.clicks);
                self.drag = match self.link() {
                    Some(url) => {
                        // The click is only complete when the button goes up. Until then there
                        // is time to connect.
                        let from = self.tabs.current().loaded.as_ref().map(|page| &page.url);
                        Loader::shared().preconnect(url, from);
                        if clicks {
                            Drag::Page
                        } else {
                            Drag::Link(url.clone())
                        }
                    }
                    None => Drag::Page,
                };
                self.press_page(self.clicks);
                self.login_clicked();
            }
            _ => {}
        }
    }

    /// A click outside closes a menu, and keeps what was changed in the bubble of a bookmark.
    fn leave_overlay(&mut self) {
        match self.overlay {
            Overlay::Editor(_) => self.save_mark(),
            Overlay::None => {}
            _ => self.close_overlay(),
        }
    }

    /// Runs an action from a panel. In menus it also closes the menu.
    fn press_action(&mut self, action: Action, new_tab: bool) {
        let leads_away = matches!(action, Action::Show(_));
        if matches!(self.overlay, Overlay::Popup(_)) || leads_away {
            self.close_overlay();
        }
        let action = match action {
            Action::OpenMark(id) if new_tab => Action::OpenMarkInTab(id),
            Action::OpenSite(index) if new_tab => Action::OpenSiteInTab(index),
            Action::OpenVisit(id) if new_tab => Action::OpenVisitInTab(id),
            Action::OpenSuggestion(index) if new_tab => Action::OpenSuggestionInTab(index),
            action => action,
        };
        self.act(action);
        self.over = self.find_over();
    }

    fn chrome_pressed(&mut self, hit: Hit, double: bool) {
        match hit {
            Hit::Tab(index) => {
                let left = self.with_state(|state| state.slot(index).x);
                self.drag = Drag::Tab {
                    index,
                    grip: self.mouse.0 - left,
                    from: self.mouse.0,
                    moving: false,
                };
                if index != self.tabs.active() {
                    self.select_tab(index);
                }
            }
            Hit::CloseTab(index) => self.close_with_mouse(index),
            Hit::NewTab => self.act(Action::NewTab),
            Hit::Back => self.travel(false),
            Hit::Forward => self.travel(true),
            Hit::Reload => {
                // While loading, this button stops.
                if self.tabs.current_mut().request.take().is_none() {
                    self.reload(self.tabs.active(), Reload::Page);
                }
                self.redraw();
            }
            Hit::Site => self.open_site_bubble(),
            Hit::Shields => self.open_shields(),
            Hit::Key => self.open_offer(),
            Hit::Address => self.click_field(Focus::Address, double),
            Hit::Bookmark => self.act(Action::Bookmark),
            Hit::Downloads => self.open_downloads(),
            Hit::Menu => self.open_main_menu(),
            Hit::BarItem(index) => {
                if let Some(mark) = self.bar.get(index) {
                    let action = match mark.url {
                        Some(_) => Action::OpenMark(mark.id),
                        None => Action::OpenFolder(mark.id),
                    };
                    self.press_action(action, self.modifiers.control_key());
                }
            }
            Hit::BarMore(index) => self.open_bar_rest(index),
            Hit::BarOther => self.act(Action::OpenFolder(fang_store::OTHER)),
            Hit::Close => self.ask_to_quit(),
            Hit::Minimize | Hit::Maximize | Hit::Strip => {
                if let Some(window) = self.window() {
                    match hit {
                        Hit::Minimize => window.set_minimized(true),
                        Hit::Strip if !double => {
                            let _ = window.drag_window();
                        }
                        _ => window.set_maximized(!window.is_maximized()),
                    }
                }
            }
            Hit::Nothing => {}
        }
    }

    fn middle_pressed(&mut self) {
        match self.over {
            Over::Chrome(Hit::Tab(index) | Hit::CloseTab(index)) => self.close_with_mouse(index),
            Over::Chrome(Hit::BarItem(index)) => {
                if let Some(mark) = self.bar.get(index)
                    && mark.url.is_some()
                {
                    self.act(Action::OpenMarkInTab(mark.id));
                }
            }
            Over::Panel(_) | Over::Inner(_) => {
                if let Some(
                    action @ (Action::OpenMark(_)
                    | Action::OpenVisit(_)
                    | Action::OpenSuggestion(_)),
                ) = self.action()
                {
                    self.press_action(action, true);
                }
            }
            Over::Page => {
                self.look_under_mouse();
                if let Some(url) = self.link().cloned() {
                    self.click_link(url, true);
                }
            }
            _ => {}
        }
    }

    fn right_pressed(&mut self) {
        let action = self.action();
        let menu = matches!(self.overlay, Overlay::Popup(_) | Overlay::Downloads);
        if matches!(self.over, Over::Panel(_)) && !menu {
            return;
        }
        self.leave_overlay();
        match self.over {
            Over::Chrome(Hit::Tab(index) | Hit::CloseTab(index)) => self.open_tab_menu(index),
            Over::Chrome(Hit::Strip | Hit::NewTab) => self.open_strip_menu(),
            Over::Chrome(Hit::BarItem(index)) => {
                if let Some(mark) = self.bar.get(index) {
                    self.open_mark_menu(mark.id, mark.url.is_none(), false);
                }
            }
            Over::Chrome(Hit::Address) => return self.open_field_menu(Focus::Address),
            Over::Panel(_) | Over::Inner(_) => match action {
                Some(Action::Focus(focus)) => return self.open_field_menu(focus),
                Some(Action::Download(id, _)) => self.open_download_menu(id),
                Some(Action::OpenSite(index)) => self.open_site_menu(index),
                Some(Action::OpenMark(id)) => {
                    self.open_mark_menu(id, false, self.can_order_marks());
                }
                Some(Action::EnterFolder(id)) => self.open_mark_menu(id, true, true),
                Some(Action::OpenFolder(id)) => self.open_mark_menu(id, true, false),
                Some(Action::OpenVisit(id)) => self.open_visit_menu(id),
                _ => {}
            },
            Over::Page => {
                if self.focus != Focus::Page {
                    self.focus = Focus::Page;
                    self.sync();
                }
                self.ask_for_menu();
            }
            _ => {}
        }
        self.redraw();
    }

    /// Opens the link under the mouse, if it is still the one that was pressed.
    fn click_link(&mut self, url: Url, new_tab: bool) {
        if self.link() == Some(&url)
            && let Some(loaded) = &self.tabs.current().loaded
        {
            // Other sites cannot say that their addresses are files here.
            if let Some(name) = loaded.save.clone()
                && !new_tab
                && url.origin() == loaded.url.origin()
            {
                return self.save_link(url, Some(name), false, false);
            }
            self.open(url, Some(loaded.url.clone()), new_tab);
        }
    }

    /// Lets the page find the link under the mouse, which may have moved just now.
    fn look_under_mouse(&mut self) {
        self.show_page(LINK_TIME);
    }

    /// Stops a page that hangs, or loads a page again after a problem.
    pub fn press_notice_button(&mut self, button: usize) {
        match &mut self.tabs.current_mut().loaded {
            Some(loaded) if let Some(Problem::Insecure(url)) = &loaded.problem => {
                if button == 0 {
                    return self.leave_insecure();
                }
                Loader::shared().shields().accept_http(url);
                // Nothing was sent yet if there is still a form, see `Feed::load`.
                if self.tabs.current().would_send() {
                    self.send_again();
                } else {
                    self.load(self.tabs.active(), None, Reload::Page);
                }
            }
            Some(loaded) if loaded.problem.is_none() => {
                loaded.stop();
                self.sync();
            }
            Some(loaded) if matches!(loaded.problem, Some(Problem::Resend(_))) => {
                self.send_again();
            }
            _ => self.reload(self.tabs.active(), Reload::Page),
        }
    }

    /// Goes back from a page without a secure connection, or closes its tab.
    fn leave_insecure(&mut self) {
        if self.tabs.current().can_travel(false) {
            return self.travel(false);
        }
        let index = self.tabs.active();
        if self.tabs.list().len() == 1 {
            self.tabs.open(None, false);
        }
        self.close_tab(index);
    }

    pub fn mouse_up(&mut self) {
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Page => {
                self.release_page();
                self.show_page(LINK_TIME);
            }
            Drag::Link(url) => {
                self.release_page();
                self.over = self.find_over();
                self.look_under_mouse();
                self.click_link(url, self.modifiers.control_key());
            }
            Drag::Text { fresh: true } => {
                if let Some(field) = self.field() {
                    field.select_all();
                }
            }
            _ => {}
        }
        self.redraw();
    }

    /// Turns the wheel by `steps`; more than zero is up.
    pub fn wheel(&mut self, steps: f32) {
        if matches!(self.overlay, Overlay::Accounts(_)) {
            // The field moves away under it.
            self.close_overlay();
        }
        if self.scroll_popup(-steps).is_some()
            || self.scroll_folders(-steps)
            || self.scroll_shields(-steps)
        {
            return;
        }
        if self.modifiers.control_key() {
            self.act(if steps > 0.0 {
                Action::ZoomIn
            } else {
                Action::ZoomOut
            });
        } else {
            let way = -steps * WHEEL_STEP;
            if self.wheel_page(way) {
                return;
            }
            // Touchpads send many small parts, which are a movement already.
            if steps.fract() == 0.0 {
                self.glide(way, wheel_length(way));
            } else {
                self.scroll_by(way);
            }
        }
    }

    pub fn modifiers_changed(&mut self, modifiers: ModifiersState) {
        if self.modifiers.control_key() && !modifiers.control_key() {
            self.tabs.end_cycle();
        }
        self.modifiers = modifiers;
    }

    /// Text from an input method, such as the emoji window.
    pub fn commit_text(&mut self, text: &str) {
        self.leave_soft_overlay();
        if let Some(field) = self.field() {
            field.insert(text);
            self.edited(true);
        } else {
            self.type_into_page(text);
        }
    }

    /// `text` is what the key types, if anything.
    pub fn key(&mut self, key: &Key, text: Option<&str>) {
        // AltGr counts as Ctrl+Alt and types characters such as "@".
        let control = self.modifiers.control_key() && !self.modifiers.alt_key();
        if self.overlay_key(key, control) || self.shortcut(key, control) {
            return;
        }
        if self.is_typing() && self.suggestion_key(key, control) {
            return self.redraw();
        }
        if self.field().is_some() {
            return self.edit(key, text, control);
        }
        if self.page_key(key, text, control) {
            return;
        }
        let view = self.viewport().height;
        match key.as_ref() {
            Key::Named(NamedKey::Escape) => {
                if self.find.is_some() {
                    self.close_find();
                }
                self.tabs.current_mut().request = None;
                self.redraw();
            }
            Key::Named(NamedKey::ArrowDown) => self.glide(LINE_STEP, KEY_SCROLL),
            Key::Named(NamedKey::ArrowUp) => self.glide(-LINE_STEP, KEY_SCROLL),
            Key::Named(NamedKey::Space) if self.modifiers.shift_key() => {
                self.glide(-view * 0.9, KEY_SCROLL);
            }
            Key::Named(NamedKey::PageDown | NamedKey::Space) => {
                self.glide(view * 0.9, KEY_SCROLL);
            }
            Key::Named(NamedKey::PageUp) => self.glide(-view * 0.9, KEY_SCROLL),
            Key::Named(NamedKey::Home) => self.glide(f32::MIN, KEY_SCROLL),
            Key::Named(NamedKey::End) => self.glide(f32::MAX, KEY_SCROLL),
            _ => {}
        }
    }

    /// Keys for an open menu, bubble or dialog. Returns whether the key was used up.
    fn overlay_key(&mut self, key: &Key, control: bool) -> bool {
        let dialog = match self.overlay {
            Overlay::None => return false,
            Overlay::Popup(_) | Overlay::Shields(_) | Overlay::Downloads => false,
            _ => true,
        };
        if self.keys_reach_page() && !self.is_menu_key(key) {
            // It came by itself, so the person goes on with the page.
            self.leave_soft_overlay();
            return false;
        }
        let back = self.modifiers.shift_key();
        match key.as_ref() {
            Key::Named(NamedKey::Escape) => self.close_overlay(),
            Key::Named(NamedKey::ArrowDown) => self.pick(true),
            Key::Named(NamedKey::ArrowUp) => self.pick(false),
            Key::Named(NamedKey::Tab) if !control => {
                if !self.next_field() {
                    self.pick(!back);
                }
            }
            Key::Named(NamedKey::Space) if self.focus == Focus::Page => {
                if let Some(action) = self.action() {
                    self.press_action(action, false);
                }
            }
            Key::Named(NamedKey::Enter) => match (&self.overlay, self.action()) {
                (Overlay::Editor(_), _) => self.save_mark(),
                (Overlay::Login, _) => self.do_login(super::logins::Do::Save),
                (
                    Overlay::Popup(_)
                    | Overlay::Site(_)
                    | Overlay::Shields(_)
                    | Overlay::Accounts(_)
                    | Overlay::Downloads,
                    action,
                ) => {
                    if let Some(action) = action {
                        self.press_action(action, control);
                    }
                }
                (_, Some(Action::Cancel)) if self.over_button() => self.close_overlay(),
                _ if self.is_dialog_new() => {}
                _ => self.act(Action::Confirm),
            },
            Key::Named(
                NamedKey::Shift | NamedKey::Control | NamedKey::Alt | NamedKey::AltGraph,
            ) => {}
            // Shortcuts close a menu, but a dialog wants an answer first.
            _ if !dialog => {
                if control || matches!(key, Key::Named(_)) {
                    self.close_overlay();
                    return false;
                }
            }
            _ if self.field().is_some() => return false,
            _ => {}
        }
        true
    }

    /// Whether a button is under the mouse, or marked with the keyboard. The dark area around
    /// a dialog is not one.
    fn over_button(&self) -> bool {
        let Over::Panel(index) = self.over else {
            return false;
        };
        let panels = self.panels();
        let look = panels.get(index).map(|element| &element.look);
        self.focus == Focus::Page && matches!(look, Some(Look::Button { .. }))
    }

    /// Marks the next thing in the menu or dialog that can be chosen.
    fn pick(&mut self, forward: bool) {
        let elements = self.panels();
        let mut picks: Vec<_> = (self.overlay_start()..elements.len())
            .filter(|index| {
                let element = &elements[*index];
                let field = matches!(element.action, Some(Action::Focus(_)));
                let shade = matches!(element.look, Look::Box | Look::Ground(_));
                element.action.is_some() && !field && !shade
            })
            .collect();
        drop(elements);
        if !forward {
            picks.reverse();
        }
        let current = match self.over {
            Over::Panel(index) => picks.iter().position(|pick| *pick == index),
            _ => None,
        };
        let next = current.map_or(0, |at| at + 1);
        if next == picks.len() && self.scroll_popup(if forward { 0.4 } else { -0.4 }) == Some(true)
        {
            return;
        }
        if let Some(index) = picks.get(next).or(picks.first()) {
            self.over = Over::Panel(*index);
        }
        self.redraw();
    }

    /// Shortcuts that work everywhere. Returns whether the key was one.
    fn shortcut(&mut self, key: &Key, control: bool) -> bool {
        let (shift, alt) = (self.modifiers.shift_key(), self.modifiers.alt_key());
        if matches!(
            self.overlay,
            Overlay::Editor(_)
                | Overlay::Engine(_)
                | Overlay::Awake(_)
                | Overlay::Filter(_)
                | Overlay::Password(_)
                | Overlay::AskLogins(_)
        ) {
            return false;
        }
        let letter = match key {
            Key::Character(text) => text.to_lowercase(),
            _ => String::new(),
        };
        let active = self.tabs.active();
        match key.as_ref() {
            Key::Named(NamedKey::ArrowLeft) if alt => self.travel(false),
            Key::Named(NamedKey::ArrowRight) if alt => self.travel(true),
            Key::Named(NamedKey::F3) => self.act(Action::FindNext(!shift)),
            Key::Named(NamedKey::F5) if shift => {
                self.act(Action::ReloadTab(active, Reload::Everything));
            }
            Key::Named(NamedKey::F5) => self.act(Action::ReloadTab(active, Reload::Page)),
            Key::Named(NamedKey::F6) => self.edit_address(),
            Key::Named(NamedKey::F11) => self.act(Action::FullScreen),
            Key::Named(NamedKey::Delete) if control && shift => self.act(Action::ClearData),
            Key::Named(NamedKey::Tab) if control => {
                self.tabs.step_recent(!shift);
                self.shown_tab_changed();
            }
            Key::Named(step @ (NamedKey::PageDown | NamedKey::PageUp)) if control => {
                let forward = step == NamedKey::PageDown;
                if shift {
                    let to = if forward {
                        active + 1
                    } else {
                        active.saturating_sub(1)
                    };
                    self.tabs.move_to(active, to);
                    self.changed();
                    self.redraw();
                } else {
                    self.tabs.step(forward);
                    self.shown_tab_changed();
                }
            }
            Key::Named(NamedKey::F4) if control => self.act(Action::CloseTab(active)),
            Key::Character(_) if control => match letter.as_str() {
                "t" if shift => self.act(Action::ReopenTab),
                "t" => self.act(Action::NewTab),
                "n" if shift => self.act(Action::NewPrivate),
                "w" if shift => self.ask_to_quit(),
                "w" => self.act(Action::CloseTab(active)),
                "r" if shift => self.act(Action::ReloadTab(active, Reload::Everything)),
                "r" => self.act(Action::ReloadTab(active, Reload::Page)),
                "l" => self.edit_address(),
                "d" => self.act(Action::Bookmark),
                "b" if shift => self.act(Action::ToggleBar),
                "o" if shift => self.act(Action::Show(Place::Bookmarks)),
                "h" => self.act(Action::Show(Place::History)),
                "j" => self.act(Action::Show(Place::Downloads)),
                "f" => self.act(Action::Find),
                "g" => self.act(Action::FindNext(!shift)),
                "+" | "=" => self.act(Action::ZoomIn),
                "-" => self.act(Action::ZoomOut),
                "0" => self.act(Action::ZoomReset),
                "9" => self.select_tab(self.tabs.list().len() - 1),
                digit => match digit.parse::<usize>() {
                    Ok(number) if number > 0 => {
                        if number <= self.tabs.list().len() {
                            self.select_tab(number - 1);
                        }
                    }
                    _ => return false,
                },
            },
            _ => return false,
        }
        true
    }

    /// The text field that has the focus.
    pub fn field(&mut self) -> Option<&mut fang_ui::TextField> {
        match self.focus {
            Focus::Page => None,
            Focus::Address => Some(&mut self.address),
            Focus::Find => self.find.as_mut().map(|find| &mut find.field),
            Focus::Search => self.search_field(),
            Focus::Name | Focus::Link | Focus::Keyword => self.editor_field(),
        }
    }

    fn edit(&mut self, key: &Key, text: Option<&str>, control: bool) {
        let shift = self.modifiers.shift_key();
        let pick = |plain, word| if control { word } else { plain };
        match key.as_ref() {
            Key::Named(NamedKey::Enter) => return self.enter(shift),
            Key::Named(NamedKey::Escape) => return self.leave_field(),
            Key::Character(letter) if control => {
                if self.clipboard(&letter.to_lowercase()) {
                    self.edited(false);
                }
                return self.redraw();
            }
            _ => {}
        }
        let Some(field) = self.field() else {
            return;
        };
        match key.as_ref() {
            Key::Named(NamedKey::Backspace) => field.delete(pick(Move::Left, Move::WordLeft)),
            Key::Named(NamedKey::Delete) => field.delete(pick(Move::Right, Move::WordRight)),
            Key::Named(NamedKey::ArrowLeft) => field.go(pick(Move::Left, Move::WordLeft), shift),
            Key::Named(NamedKey::ArrowRight) => {
                field.go(pick(Move::Right, Move::WordRight), shift);
            }
            Key::Named(NamedKey::Home) => field.go(Move::Start, shift),
            Key::Named(NamedKey::End) => field.go(Move::End, shift),
            _ => {
                // Keys such as Tab type control characters, which fields do not take.
                if let Some(text) = text.filter(|text| !text.contains(char::is_control)) {
                    field.insert(text);
                }
            }
        }
        let deletes = matches!(key, Key::Named(NamedKey::Backspace | NamedKey::Delete));
        self.edited(!deletes);
    }

    fn enter(&mut self, shift: bool) {
        if self.focus == Focus::Find {
            self.find_next(!shift);
        }
    }

    fn leave_field(&mut self) {
        if self.focus == Focus::Find {
            self.close_find();
        }
        self.focus = Focus::Page;
        self.sync();
    }

    /// The text in the focused field may have changed. `typed`: characters were added one by
    /// one, neither pasted nor deleted.
    pub fn edited(&mut self, typed: bool) {
        match self.focus {
            _ if self.is_typing() => self.address_edited(typed),
            Focus::Find => self.find_again(true),
            Focus::Search => self.search_changed(),
            _ => {}
        }
        self.redraw();
    }

    /// Returns whether the text changed.
    pub fn clipboard(&mut self, letter: &str) -> bool {
        let Some(field) = self.field() else {
            return false;
        };
        if letter == "a" {
            field.select_all();
            return false;
        }
        // A password only leaves its field with the button for that.
        let secret = field.is_secret();
        let selected = field.selected().to_owned();
        match letter {
            "c" | "x" if secret => false,
            "c" | "x" if !selected.is_empty() => {
                let cut = self.copy_text(&selected) && letter == "x";
                if cut && let Some(field) = self.field() {
                    field.insert("");
                }
                cut
            }
            "v" => {
                let text = self.paste_text();
                if let (Some(text), Some(field)) = (&text, self.field()) {
                    field.insert(text.trim());
                }
                text.is_some()
            }
            _ => false,
        }
    }

    /// Opens an address that comes from the profile. It may have been imported from a file, so
    /// it is not trusted more than a link.
    pub fn open_saved(&mut self, address: &str, new_tab: bool) {
        if let Ok(url) = Url::parse(address)
            && crate::tabs::is_web(&url)
        {
            self.open(url, None, new_tab);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_the_scrollbar() {
        assert_eq!(thumb(100.0, 100.0, 0.0), None);
        assert_eq!(thumb(100.0, 200.0, 0.0), Some((0.0, 50.0)));
        assert_eq!(thumb(100.0, 200.0, 100.0), Some((50.0, 50.0)));
        let (top, height) = thumb(100.0, 1e6, 1e6 - 100.0).unwrap();
        assert_eq!((top + height, height), (100.0, MIN_THUMB));
    }
}
