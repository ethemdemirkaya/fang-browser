use crate::loader::Loader;
use crate::page::{Loaded, Reload, load};
use crate::pictures::{Files, download};
use crate::strings::strings;
use crate::tabs::{Tabs, shown_address, typed_address};
use fang_css::{Color, Viewport};
use fang_layout::Rect;
use fang_net::Url;
use fang_paint::{Canvas, paint};
use fang_text::Fonts;
use fang_ui::{HEIGHT, Hit, MenuItem, Move, Security, State, TabView, TextField};
use std::error::Error;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::platform::windows::WindowAttributesExtWindows;
use winit::window::{CursorIcon, Icon, ResizeDirection, Window, WindowId};

/// CSS pixels per wheel step.
const WHEEL_STEP: f32 = 100.0;
const LINE_STEP: f32 = 40.0;
const SCROLLBAR: f32 = 14.0;
const MIN_THUMB: f32 = 30.0;
/// Distance from the window edge that resizes it.
const EDGE: f32 = 5.0;
const DOUBLE_CLICK: Duration = Duration::from_millis(500);
/// Time between two pictures of the turning sign, and for a whole turn.
const SPIN_STEP: Duration = Duration::from_millis(33);
const SPIN_TURN: Duration = Duration::from_millis(900);
const EMPTY_PAGE: u32 = 0x0012_1212;

/// Something that arrived and the number of the request for its page.
enum Finished {
    Page(u64, Box<Loaded>),
    Pictures(u64, Files),
}

type Surface = softbuffer::Surface<Rc<Window>, Rc<Window>>;

#[derive(Clone, Copy)]
enum Action {
    NewTab,
    ReopenTab,
    CloseTab,
    Reload,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Exit,
}

fn menu() -> [(MenuItem<'static>, Action); 8] {
    let text = strings();
    [
        (text.new_tab, "Ctrl+T", Action::NewTab),
        (text.reopen_tab, "Ctrl+Shift+T", Action::ReopenTab),
        (text.close_tab, "Ctrl+W", Action::CloseTab),
        (text.reload, "Ctrl+R", Action::Reload),
        (text.zoom_in, "Ctrl++", Action::ZoomIn),
        (text.zoom_out, "Ctrl+-", Action::ZoomOut),
        (text.zoom_reset, "Ctrl+0", Action::ZoomReset),
        (text.exit, "Alt+F4", Action::Exit),
    ]
    .map(|(label, shortcut, action)| (MenuItem { label, shortcut }, action))
}

/// What holding the left mouse button does.
enum Drag {
    None,
    Link(Box<str>),
    /// Selecting text in the address bar. `fresh`: the click also focused it.
    Address {
        fresh: bool,
    },
    /// Distance from the top of the scrollbar thumb to the mouse.
    Scroll(f32),
}

struct App {
    proxy: EventLoopProxy<Finished>,
    fonts: Fonts,
    window: Option<Rc<Window>>,
    surface: Option<Surface>,
    tabs: Tabs,
    requests: u64,
    address: TextField,
    editing: bool,
    menu_open: bool,
    hover: Option<Hit>,
    mouse: (f32, f32),
    drag: Drag,
    last_click: Option<Instant>,
    modifiers: ModifiersState,
    started: Instant,
    next_spin: Instant,
    error: Option<Box<dyn Error>>,
}

/// Opens a window with one tab. Without an address it is an empty tab.
pub fn run(url: Option<Url>) -> Result<(), Box<dyn Error>> {
    let events = EventLoop::<Finished>::with_user_event().build()?;
    events.set_control_flow(ControlFlow::Wait);
    // Does not delay the window; until the end, the saved lists are used.
    std::thread::spawn(|| Loader::shared().update_lists());
    let mut app = App {
        proxy: events.create_proxy(),
        fonts: Fonts::new(),
        window: None,
        surface: None,
        tabs: Tabs::new(url),
        requests: 0,
        address: TextField::default(),
        editing: false,
        menu_open: false,
        hover: None,
        mouse: (0.0, 0.0),
        drag: Drag::None,
        last_click: None,
        modifiers: ModifiersState::empty(),
        started: Instant::now(),
        next_spin: Instant::now(),
        error: None,
    };
    events.run_app(&mut app)?;
    app.error.map_or(Ok(()), Err)
}

/// Position and height of the scrollbar thumb, if the page does not fit.
fn thumb(view: Viewport, page: f32, scroll: f32) -> Option<(f32, f32)> {
    if page <= view.height || view.height <= MIN_THUMB {
        return None;
    }
    let height = (view.height * view.height / page).max(MIN_THUMB);
    Some((
        scroll / (page - view.height) * (view.height - height),
        height,
    ))
}

impl App {
    fn window(&self) -> Option<&Window> {
        self.window.as_deref()
    }

    fn redraw(&self) {
        if let Some(window) = self.window() {
            window.request_redraw();
        }
    }

    /// Size of the window in logical pixels.
    fn size(&self) -> (f32, f32) {
        self.window().map_or((0.0, 0.0), |window| {
            let size = window.inner_size().to_logical(window.scale_factor());
            (size.width, size.height)
        })
    }

    /// The page area in CSS pixels, which are larger than logical pixels when zoomed in.
    fn viewport(&self) -> Viewport {
        let (width, height) = self.size();
        let zoom = self.tabs.current().zoom;
        Viewport {
            width: (width / zoom).max(1.0),
            height: ((height - HEIGHT) / zoom).max(1.0),
        }
    }

    fn with_state<T>(&self, run: impl FnOnce(&State) -> T) -> T {
        let text = strings();
        let views: Vec<_> = self
            .tabs
            .list()
            .iter()
            .map(|tab| TabView {
                title: tab.title().unwrap_or(text.new_tab),
                loading: tab.request.is_some(),
            })
            .collect();
        let items = menu().map(|(item, _)| item);
        let tab = self.tabs.current();
        let failed = tab.loaded.as_ref().is_some_and(|loaded| loaded.failed);
        run(&State {
            width: self.size().0,
            tabs: &views,
            active: self.tabs.active(),
            spin: (self.started.elapsed().as_secs_f32() / SPIN_TURN.as_secs_f32()).fract(),
            address: &self.address,
            editing: self.editing,
            placeholder: text.placeholder,
            not_secure: text.not_secure,
            security: match tab.url().map(Url::scheme) {
                None => Security::Internal,
                Some(_) if failed => Security::Internal,
                Some("https") => Security::Secure,
                Some(_) => Security::NotSecure,
            },
            can_back: tab.can_travel(false),
            can_forward: tab.can_travel(true),
            maximized: self.window().is_some_and(Window::is_maximized),
            hover: self.hover,
            menu: self.menu_open.then_some(&items),
        })
    }

    /// Starts loading the address of a tab.
    fn load(&mut self, index: usize, reload: Reload) {
        self.requests += 1;
        let request = self.requests;
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        let Some(url) = tab.url().cloned() else {
            return;
        };
        let from = tab.from.clone();
        tab.request = Some(request);
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            // Sending only fails when the window is already closed.
            let mut show = |loaded| {
                let _ = proxy.send_event(Finished::Page(request, Box::new(loaded)));
            };
            let whole = load(&url, from.as_ref(), reload, &mut show);
            show(whole);
        });
        self.sync();
    }

    fn load_current(&mut self, reload: Reload) {
        self.load(self.tabs.active(), reload);
    }

    /// Opens an address in this tab. `from` is the page with the link, if there was one.
    fn go(&mut self, url: Url, from: Option<Url>) {
        let tab = self.tabs.current_mut();
        tab.from = from;
        tab.go(url);
        self.stop_editing();
        self.load_current(Reload::Nothing);
    }

    fn travel(&mut self, forward: bool) {
        if self.tabs.current_mut().travel(forward) {
            self.load_current(Reload::Nothing);
        }
    }

    /// Updates everything that depends on the current tab.
    fn sync(&mut self) {
        let viewport = self.viewport();
        let tab = self.tabs.current_mut();
        if tab.page.is_none()
            && let Some(loaded) = &mut tab.loaded
        {
            tab.page = Some(loaded.layout(&self.fonts, viewport));
        }
        let title = tab.title().unwrap_or(strings().new_tab).to_owned();
        if !self.editing {
            let shown = self.tabs.current().url().map_or("", shown_address);
            self.address.set(shown);
        }
        if let Some(window) = self.window() {
            window.set_title(&format!("{title} - Fang"));
        }
        self.scroll_to(self.tabs.current().scroll);
    }

    /// Downloads the pictures near the visible part of the page.
    fn load_pictures(&mut self) {
        let view = self.viewport().height;
        let tab = self.tabs.current_mut();
        let id = tab.shown();
        let (Some(id), Some(loaded), Some(page)) = (id, &mut tab.loaded, &tab.page) else {
            return;
        };
        let urls = loaded.pictures.wanted(page, tab.scroll, view);
        if urls.is_empty() {
            return;
        }
        let (top, cancel) = (loaded.url.clone(), loaded.cancel().clone());
        let cache = loaded.files;
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            download(Loader::shared(), urls, &top, &cancel, cache, |files| {
                let _ = proxy.send_event(Finished::Pictures(id, files));
            });
        });
    }

    fn relayout(&mut self) {
        self.tabs.current_mut().page = None;
        self.sync();
    }

    fn start_editing(&mut self) {
        self.editing = true;
        let full = self.tabs.current().url().map_or("", Url::as_str);
        self.address.set(full);
        self.address.select_all();
        self.redraw();
    }

    fn stop_editing(&mut self) {
        self.editing = false;
        self.sync();
    }

    fn select_tab(&mut self, index: usize) {
        self.tabs.select(index);
        self.shown_tab_changed();
    }

    fn shown_tab_changed(&mut self) {
        self.editing = false;
        self.sync();
        if self.tabs.current().url().is_none() {
            self.start_editing();
        }
    }

    fn close_tab(&mut self, index: usize, events: &ActiveEventLoop) {
        if self.tabs.close(index) {
            self.shown_tab_changed();
        } else {
            events.exit();
        }
    }

    fn act(&mut self, action: Action, events: &ActiveEventLoop) {
        match action {
            Action::NewTab => {
                self.tabs.open(None, false);
                self.shown_tab_changed();
            }
            Action::ReopenTab => {
                if let Some(index) = self.tabs.reopen() {
                    self.shown_tab_changed();
                    self.load(index, Reload::Nothing);
                }
            }
            Action::CloseTab => self.close_tab(self.tabs.active(), events),
            Action::Reload => self.load_current(Reload::Page),
            Action::ZoomIn => {
                self.tabs.current_mut().step_zoom(true);
                self.relayout();
            }
            Action::ZoomOut => {
                self.tabs.current_mut().step_zoom(false);
                self.relayout();
            }
            Action::ZoomReset => {
                self.tabs.current_mut().zoom = 1.0;
                self.relayout();
            }
            Action::Exit => events.exit(),
        }
    }

    fn page_height(&self) -> f32 {
        self.tabs.current().page.as_ref().map_or(0.0, |p| p.height)
    }

    fn scroll_to(&mut self, y: f32) {
        let end = self.page_height() - self.viewport().height;
        self.tabs.current_mut().scroll = y.min(end).max(0.0);
        self.load_pictures();
        self.redraw();
    }

    fn scroll_by(&mut self, y: f32) {
        self.scroll_to(self.tabs.current().scroll + y);
    }

    /// Mouse position on the page area in CSS pixels, without scrolling.
    fn page_mouse(&self) -> (f32, f32) {
        let zoom = self.tabs.current().zoom;
        (self.mouse.0 / zoom, (self.mouse.1 - HEIGHT) / zoom)
    }

    fn over_scrollbar(&self) -> bool {
        self.hover.is_none()
            && self.mouse.0 >= self.size().0 - SCROLLBAR
            && self.page_height() > self.viewport().height
    }

    fn link(&self) -> Option<&str> {
        if self.hover.is_some() || self.over_scrollbar() {
            return None;
        }
        let tab = self.tabs.current();
        let (x, y) = self.page_mouse();
        let links = &tab.page.as_ref()?.links;
        let (_, href) = links
            .iter()
            .find(|(rect, _)| rect.contains(x, y + tab.scroll))?;
        Some(href)
    }

    fn resize_edge(&self) -> Option<ResizeDirection> {
        let window = self.window()?;
        if window.is_maximized() || window.fullscreen().is_some() {
            return None;
        }
        let (width, height) = self.size();
        let (x, y) = self.mouse;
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

    fn mouse_moved(&mut self) {
        let hover = self.with_state(|state| state.hit(self.mouse.0, self.mouse.1));
        if hover != self.hover {
            self.hover = hover;
            self.redraw();
        }
        match self.drag {
            Drag::Address { .. } => {
                let at = self.address_at_mouse();
                if at != self.address.cursor() {
                    self.drag = Drag::Address { fresh: false };
                    self.address.place(at, true);
                    self.redraw();
                }
            }
            Drag::Scroll(grip) => {
                let (view, page) = (self.viewport(), self.page_height());
                if let Some((_, height)) = thumb(view, page, 0.0) {
                    let part = (self.page_mouse().1 - grip) / (view.height - height);
                    self.scroll_to(part * (page - view.height));
                }
            }
            Drag::Link(_) | Drag::None => {}
        }
        if let Some(window) = self.window() {
            window.set_cursor(match (self.resize_edge(), self.hover) {
                (Some(edge), _) => edge.into(),
                (_, Some(Hit::Address)) => CursorIcon::Text,
                (_, None) if self.link().is_some() => CursorIcon::Pointer,
                _ => CursorIcon::Default,
            });
        }
    }

    fn address_at_mouse(&self) -> usize {
        self.with_state(|state| fang_ui::address_offset(state, &self.fonts, self.mouse.0))
    }

    fn pressed(&mut self, events: &ActiveEventLoop) {
        // Tabs or the menu may have changed under a mouse that did not move.
        self.hover = self.with_state(|state| state.hit(self.mouse.0, self.mouse.1));
        if let (Some(edge), Some(window)) = (self.resize_edge(), self.window()) {
            let _ = window.drag_resize_window(edge);
            return;
        }
        let now = Instant::now();
        let last = self.last_click.replace(now);
        let double = last.is_some_and(|last| now - last < DOUBLE_CLICK);
        let menu_was_open = std::mem::take(&mut self.menu_open);
        if menu_was_open {
            self.redraw();
        }
        if self.editing && self.hover != Some(Hit::Address) {
            self.stop_editing();
        }
        match self.hover {
            None if menu_was_open => {}
            None => self.page_pressed(),
            Some(Hit::Tab(index)) => self.select_tab(index),
            Some(Hit::CloseTab(index)) => self.close_tab(index, events),
            Some(Hit::NewTab) => self.act(Action::NewTab, events),
            Some(Hit::Back) => self.travel(false),
            Some(Hit::Forward) => self.travel(true),
            Some(Hit::Reload) => {
                // While loading, this button stops.
                if self.tabs.current_mut().request.take().is_none() {
                    self.load_current(Reload::Page);
                }
                self.redraw();
            }
            Some(Hit::Address) => {
                let fresh = !self.editing;
                if fresh {
                    self.start_editing();
                } else if double {
                    self.address.select_all();
                } else {
                    let at = self.address_at_mouse();
                    self.address.place(at, self.modifiers.shift_key());
                }
                if !double {
                    self.drag = Drag::Address { fresh };
                }
                self.redraw();
            }
            Some(Hit::Menu) => self.menu_open = !menu_was_open,
            Some(Hit::MenuItem(index)) => {
                if let Some((_, action)) = menu().into_iter().nth(index) {
                    self.act(action, events);
                }
            }
            Some(hit @ (Hit::Minimize | Hit::Maximize | Hit::Strip)) => {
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
            Some(Hit::Close) => events.exit(),
            Some(Hit::Nothing) => {}
        }
    }

    fn page_pressed(&mut self) {
        if self.over_scrollbar() {
            let y = self.page_mouse().1;
            let view = self.viewport();
            if let Some((top, height)) = thumb(view, self.page_height(), self.tabs.current().scroll)
            {
                if y < top {
                    self.scroll_by(-view.height * 0.9);
                } else if y >= top + height {
                    self.scroll_by(view.height * 0.9);
                } else {
                    self.drag = Drag::Scroll(y - top);
                }
            }
        } else if let Some(href) = self.link() {
            self.drag = Drag::Link(href.into());
        }
    }

    /// Opens the link under the mouse, if it is still the one that was pressed.
    fn click_link(&mut self, pressed: &str, new_tab: bool) {
        let href = self.link().filter(|href| *href == pressed);
        let Some(loaded) = &self.tabs.current().loaded else {
            return;
        };
        let Some(url) = href.and_then(|href| loaded.resolve(href)) else {
            return;
        };
        let from = Some(loaded.url.clone());
        if new_tab {
            let index = self.tabs.open(Some(url), true);
            if let Some(tab) = self.tabs.get_mut(index) {
                tab.from = from;
            }
            self.load(index, Reload::Nothing);
        } else {
            self.go(url, from);
        }
    }

    fn mouse_button(&mut self, state: ElementState, button: MouseButton, events: &ActiveEventLoop) {
        match (state, button) {
            (ElementState::Pressed, MouseButton::Left) => self.pressed(events),
            (ElementState::Released, MouseButton::Left) => {
                match std::mem::replace(&mut self.drag, Drag::None) {
                    Drag::Link(href) => self.click_link(&href, self.modifiers.control_key()),
                    Drag::Address { fresh: true } => self.address.select_all(),
                    _ => {}
                }
            }
            (ElementState::Pressed, MouseButton::Middle) => match self.hover {
                Some(Hit::Tab(index) | Hit::CloseTab(index)) => self.close_tab(index, events),
                None => {
                    if let Some(href) = self.link().map(str::to_owned) {
                        self.click_link(&href, true);
                    }
                }
                _ => {}
            },
            (ElementState::Pressed, MouseButton::Back) => self.travel(false),
            (ElementState::Pressed, MouseButton::Forward) => self.travel(true),
            _ => {}
        }
    }

    fn key(&mut self, event: &KeyEvent, events: &ActiveEventLoop) {
        // AltGr counts as Ctrl+Alt and types characters such as "@".
        let control = self.modifiers.control_key() && !self.modifiers.alt_key();
        if self.shortcut(&event.logical_key, control, events) {
            return;
        }
        if self.editing {
            self.edit(event, control);
            return;
        }
        let view = self.viewport().height;
        match event.logical_key.as_ref() {
            Key::Named(NamedKey::Escape) => {
                self.menu_open = false;
                self.tabs.current_mut().request = None;
                self.redraw();
            }
            Key::Named(NamedKey::ArrowDown) => self.scroll_by(LINE_STEP),
            Key::Named(NamedKey::ArrowUp) => self.scroll_by(-LINE_STEP),
            Key::Named(NamedKey::Space) if self.modifiers.shift_key() => {
                self.scroll_by(-view * 0.9);
            }
            Key::Named(NamedKey::PageDown | NamedKey::Space) => self.scroll_by(view * 0.9),
            Key::Named(NamedKey::PageUp) => self.scroll_by(-view * 0.9),
            Key::Named(NamedKey::Home) => self.scroll_to(0.0),
            Key::Named(NamedKey::End) => self.scroll_to(f32::MAX),
            _ => {}
        }
    }

    /// Shortcuts that work everywhere. Returns whether the key was one.
    fn shortcut(&mut self, key: &Key, control: bool, events: &ActiveEventLoop) -> bool {
        let (shift, alt) = (self.modifiers.shift_key(), self.modifiers.alt_key());
        let letter = match key {
            Key::Character(text) => text.to_lowercase(),
            _ => String::new(),
        };
        match key.as_ref() {
            Key::Named(NamedKey::ArrowLeft) if alt => self.travel(false),
            Key::Named(NamedKey::ArrowRight) if alt => self.travel(true),
            Key::Named(NamedKey::F5) if shift => self.load_current(Reload::Everything),
            Key::Named(NamedKey::F5) => self.load_current(Reload::Page),
            Key::Named(NamedKey::F6) => self.start_editing(),
            Key::Named(NamedKey::Tab) if control => {
                self.tabs.step(!shift);
                self.shown_tab_changed();
            }
            Key::Named(NamedKey::F4) if control => self.act(Action::CloseTab, events),
            Key::Character(_) if control => match letter.as_str() {
                "t" if shift => self.act(Action::ReopenTab, events),
                "t" => self.act(Action::NewTab, events),
                "w" => self.act(Action::CloseTab, events),
                "r" if shift => self.load_current(Reload::Everything),
                "r" => self.act(Action::Reload, events),
                "l" => self.start_editing(),
                "+" | "=" => self.act(Action::ZoomIn, events),
                "-" => self.act(Action::ZoomOut, events),
                "0" => self.act(Action::ZoomReset, events),
                "9" => self.select_tab(self.tabs.list().len() - 1),
                digit => match digit.parse::<usize>() {
                    Ok(number) if number > 0 => self.select_tab(number - 1),
                    _ => return false,
                },
            },
            _ => return false,
        }
        true
    }

    fn edit(&mut self, event: &KeyEvent, control: bool) {
        let shift = self.modifiers.shift_key();
        let pick = |plain, word| if control { word } else { plain };
        match event.logical_key.as_ref() {
            Key::Named(NamedKey::Enter) => {
                if let Some(url) = typed_address(self.address.text()) {
                    self.go(url, None);
                }
                return;
            }
            Key::Named(NamedKey::Escape) => return self.stop_editing(),
            Key::Named(NamedKey::Backspace) => {
                self.address.delete(pick(Move::Left, Move::WordLeft));
            }
            Key::Named(NamedKey::Delete) => {
                self.address.delete(pick(Move::Right, Move::WordRight));
            }
            Key::Named(NamedKey::ArrowLeft) => {
                self.address.go(pick(Move::Left, Move::WordLeft), shift);
            }
            Key::Named(NamedKey::ArrowRight) => {
                self.address.go(pick(Move::Right, Move::WordRight), shift);
            }
            Key::Named(NamedKey::Home) => self.address.go(Move::Start, shift),
            Key::Named(NamedKey::End) => self.address.go(Move::End, shift),
            Key::Character(letter) if control => self.clipboard(&letter.to_lowercase()),
            _ => {
                if let Some(text) = &event.text {
                    self.address.insert(text);
                }
            }
        }
        self.redraw();
    }

    fn clipboard(&mut self, letter: &str) {
        if letter == "a" {
            return self.address.select_all();
        }
        // Another program can hold the clipboard; then nothing happens.
        let Ok(mut clipboard) = arboard::Clipboard::new() else {
            return;
        };
        match letter {
            "c" | "x" if !self.address.selected().is_empty() => {
                let copied = clipboard.set_text(self.address.selected());
                if letter == "x" && copied.is_ok() {
                    self.address.insert("");
                }
            }
            "v" => {
                if let Ok(text) = clipboard.get_text() {
                    self.address.insert(text.trim());
                }
            }
            _ => {}
        }
    }

    fn draw(&mut self) -> Result<(), softbuffer::SoftBufferError> {
        let (Some(window), Some(mut surface)) = (self.window.clone(), self.surface.take()) else {
            return Ok(());
        };
        let result = self.draw_on(&window, &mut surface);
        self.surface = Some(surface);
        result
    }

    fn draw_on(
        &self,
        window: &Window,
        surface: &mut Surface,
    ) -> Result<(), softbuffer::SoftBufferError> {
        let size = window.inner_size();
        let (Some(width), Some(height)) =
            (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        else {
            return Ok(());
        };
        surface.resize(width, height)?;
        let mut buffer = surface.buffer_mut()?;
        let (width, height) = (width.get() as usize, height.get() as usize);
        let scale = window.scale_factor() as f32;
        let top = ((HEIGHT * scale).round() as usize).min(height);
        let tab = self.tabs.current();
        let mut below = Canvas {
            pixels: &mut buffer[top * width..],
            width,
            height: height - top,
        };
        match &tab.page {
            Some(page) => {
                let pictures: &dyn fang_paint::Pictures = match &tab.loaded {
                    Some(loaded) => &loaded.pictures,
                    None => &fang_paint::NoPictures,
                };
                paint(
                    page,
                    &self.fonts,
                    pictures,
                    tab.scroll,
                    scale * tab.zoom,
                    &mut below,
                );
                if let Some(loaded) = &tab.loaded {
                    loaded.pictures.release_hidden();
                }
            }
            None => below.pixels.fill(EMPTY_PAGE),
        }
        let view = self.viewport();
        if let Some((thumb, length)) = thumb(view, self.page_height(), tab.scroll) {
            let zoom = scale * tab.zoom;
            let bar = Rect {
                x: width as f32 - (SCROLLBAR - 3.0) * scale,
                y: thumb * zoom + 2.0 * scale,
                width: (SCROLLBAR - 6.0) * scale,
                height: length * zoom - 4.0 * scale,
            };
            let color = Color {
                a: 150,
                ..Color::rgb(0x808080)
            };
            below.rounded(bar, SCROLLBAR * scale, color);
        }
        let mut canvas = Canvas {
            pixels: &mut buffer,
            width,
            height,
        };
        self.with_state(|state| fang_ui::draw(state, &self.fonts, &mut canvas, scale));
        window.pre_present_notify();
        buffer.present()
    }

    /// Draws only the tabs and the toolbar, so the turning sign costs almost nothing.
    fn draw_top(&mut self) -> Result<(), softbuffer::SoftBufferError> {
        let (Some(window), Some(mut surface)) = (self.window.clone(), self.surface.take()) else {
            return Ok(());
        };
        let result = self.draw_top_on(&window, &mut surface);
        self.surface = Some(surface);
        result
    }

    fn draw_top_on(
        &self,
        window: &Window,
        surface: &mut Surface,
    ) -> Result<(), softbuffer::SoftBufferError> {
        let size = window.inner_size();
        let scale = window.scale_factor() as f32;
        let height = ((HEIGHT * scale).round() as u32).min(size.height);
        let (Some(columns), Some(rows)) = (NonZeroU32::new(size.width), NonZeroU32::new(height))
        else {
            return Ok(());
        };
        // Before the first picture, the surface has no size yet.
        surface.resize(columns, NonZeroU32::new(size.height).unwrap_or(rows))?;
        let mut buffer = surface.buffer_mut()?;
        let pixels = size.width as usize * size.height as usize;
        // The menu covers the page. Without the last picture, everything is needed too.
        if self.menu_open || buffer.age() != 1 || buffer.len() != pixels {
            window.request_redraw();
            return Ok(());
        }
        let mut canvas = Canvas {
            pixels: &mut buffer[..size.width as usize * height as usize],
            width: size.width as usize,
            height: height as usize,
        };
        self.with_state(|state| fang_ui::draw(state, &self.fonts, &mut canvas, scale));
        buffer.present_with_damage(&[softbuffer::Rect {
            x: 0,
            y: 0,
            width: columns,
            height: rows,
        }])
    }

    fn create(&mut self, events: &ActiveEventLoop) -> Result<(), Box<dyn Error>> {
        let attributes = Window::default_attributes()
            .with_title("Fang")
            .with_inner_size(LogicalSize::new(1100.0, 750.0))
            .with_min_inner_size(LogicalSize::new(400.0, 200.0))
            .with_decorations(false)
            .with_undecorated_shadow(true)
            .with_window_icon(icon());
        let window = Rc::new(events.create_window(attributes)?);
        let context = softbuffer::Context::new(window.clone())?;
        self.surface = Some(Surface::new(&context, window.clone())?);
        window.set_ime_allowed(true);
        self.window = Some(window);
        self.shown_tab_changed();
        self.load_current(Reload::Nothing);
        Ok(())
    }
}

/// The logo for the title bar and task switcher. The window also works without it.
fn icon() -> Option<Icon> {
    let bytes = include_bytes!("../../../assets/brand/icon.png");
    let mut reader = png::Decoder::new(std::io::Cursor::new(&bytes[..]))
        .read_info()
        .ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut pixels).ok()?;
    if info.color_type != png::ColorType::Rgba {
        return None;
    }
    Icon::from_rgba(pixels, info.width, info.height).ok()
}

impl ApplicationHandler<Finished> for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.window.is_none()
            && let Err(error) = self.create(events)
        {
            self.error = Some(error);
            events.exit();
        }
    }

    /// Turns the sign of loading tabs. Without one, nothing wakes the browser up.
    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        let loading = self.tabs.list().iter().any(|tab| tab.request.is_some());
        let visible = self
            .window()
            .is_some_and(|window| window.is_minimized() != Some(true));
        if !loading || !visible {
            events.set_control_flow(ControlFlow::Wait);
            return;
        }
        let now = Instant::now();
        if now >= self.next_spin {
            self.next_spin = now + SPIN_STEP;
            if let Err(error) = self.draw_top() {
                self.error = Some(error.into());
                events.exit();
            }
        }
        events.set_control_flow(ControlFlow::WaitUntil(self.next_spin));
    }

    fn user_event(&mut self, _: &ActiveEventLoop, finished: Finished) {
        // The tab may be closed, or already show something else.
        match finished {
            Finished::Page(request, mut loaded) => {
                // The old page stays until there is something to see.
                let first = !loaded.complete && self.tabs.by_page(request).is_none();
                if first && loaded.layout(&self.fonts, self.viewport()).items.is_empty() {
                    return;
                }
                if let Some(tab) = self.tabs.by_request(request) {
                    tab.show(loaded);
                    self.sync();
                }
            }
            Finished::Pictures(request, files) => {
                if let Some(tab) = self.tabs.by_page(request) {
                    if let Some(loaded) = &mut tab.loaded {
                        loaded.pictures.add(files);
                    }
                    // The new pictures can move everything.
                    tab.page = None;
                    self.sync();
                }
            }
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => events.exit(),
            WindowEvent::Resized(size) if size.width > 0 => self.relayout(),
            WindowEvent::ScaleFactorChanged { .. } => self.relayout(),
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                self.key(&event, events);
            }
            WindowEvent::Ime(Ime::Commit(text)) if self.editing => {
                self.address.insert(&text);
                self.redraw();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let step = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y * WHEEL_STEP,
                    MouseScrollDelta::PixelDelta(PhysicalPosition { y, .. }) => y as f32,
                };
                if self.modifiers.control_key() {
                    let action = if step > 0.0 {
                        Action::ZoomIn
                    } else {
                        Action::ZoomOut
                    };
                    self.act(action, events);
                } else {
                    self.scroll_by(-step);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let scale = self.window().map_or(1.0, Window::scale_factor);
                let position = position.to_logical(scale);
                self.mouse = (position.x, position.y);
                self.mouse_moved();
            }
            WindowEvent::CursorLeft { .. } => {
                self.hover = None;
                self.redraw();
            }
            WindowEvent::MouseInput { state, button, .. } => {
                self.mouse_button(state, button, events);
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.draw() {
                    self.error = Some(error.into());
                    events.exit();
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_the_scrollbar() {
        let view = Viewport {
            width: 100.0,
            height: 100.0,
        };
        assert_eq!(thumb(view, 100.0, 0.0), None);
        assert_eq!(thumb(view, 200.0, 0.0), Some((0.0, 50.0)));
        assert_eq!(thumb(view, 200.0, 100.0), Some((50.0, 50.0)));
        let (top, height) = thumb(view, 1e6, 1e6 - 100.0).unwrap();
        assert_eq!((top + height, height), (100.0, MIN_THUMB));
    }

    #[test]
    fn has_an_icon() {
        assert!(icon().is_some());
    }
}
