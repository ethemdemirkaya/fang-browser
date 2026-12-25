//! What the browser does, apart from talking to Windows: `window.rs` passes on what happens to
//! the window, and tests can do the same without one.

mod card;
mod clear;
mod clipboard;
mod context;
mod downloads;
mod engines;
mod find;
mod forms;
mod history;
mod icons;
mod input;
mod marks;
mod motion;
mod network;
mod omnibox;
mod options;
mod phrases;
mod popup;
mod private;
mod shields;
mod site;
mod sleep;
mod start;
#[cfg(test)]
mod tests;
mod view;

use crate::downloads::News;
use crate::filters::Filters;
use crate::loader::Loader;
use crate::network::{Choices, SystemProxy};
use crate::notice;
use crate::page::{self, Order, Reload};
use crate::place::Place;
use crate::profile::{BarMode, Profile, Settings, Trouble, Worker, clear_on_exit, erased};
use crate::strings::strings;
use crate::tabs::{Files, Tab, Tabs, is_web, shown_address, typed_address, zoom_step};
use clear::{ClearDialog, CloseDialog, Closing};
use context::{Choice, Context};
use downloads::{Act, Downloads, DownloadsPage};
use engines::EngineDialog;
use fang_css::Viewport;
use fang_net::Url;
use fang_sandbox::message::Look;
use fang_store::{Bookmark, Engines, keys, now};
use fang_text::Fonts;
use fang_ui::{Hit, TextField};
use find::FindBar;
use forms::{Grants, Outgoing};
use history::HistoryPage;
use icons::Icons;
pub use icons::TabIcon;
pub use input::Button;
use input::{Drag, Over};
use marks::{Editor, MarksPage};
use motion::Motion;
pub use motion::{Part, wait_for_screen};
use network::NetworkDialog;
use omnibox::{Omnibox, Target};
use options::{Chapter, SettingsPage};
use popup::Popup;
use shields::{Do, FilterDialog, Leaving, ShieldsPanel};
use site::SiteBubble;
use sleep::AwakeDialog;
use start::{Drawing, StartPage};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::keyboard::ModifiersState;
use winit::window::{Fullscreen, Window};

/// How long after a change the open tabs are saved. Nothing is written while nothing changes.
const SAVE_DELAY: Duration = Duration::from_secs(5);
/// Old history is deleted at the start and then after this time.
const EXPIRE_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// Passes events to the thread of the interface, from any thread.
pub type SendEvent = Arc<dyn Fn(Event) + Send + Sync>;

pub enum Event {
    Page(page::Event),
    Download(News),
    /// Fang was started again, maybe with an address.
    Open(Option<Url>),
    /// Work on another thread is done; this puts the result to use.
    Answer(Box<dyn FnOnce(&mut App) + Send>),
    Trouble(Trouble),
}

/// Everything that a click, menu or key can do. Pages from the web cannot create these.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    NewTab,
    NewPrivate,
    ReopenTab,
    CloseTab(usize),
    CloseOthers(usize),
    CloseRight(usize),
    Duplicate(usize),
    Pin(usize),
    ReloadTab(usize, Reload),
    ZoomIn,
    ZoomOut,
    ZoomReset,
    FullScreen,
    Find,
    FindNext(bool),
    MatchCase,
    CloseFind,
    Show(Place),
    ShowSettings(Chapter),
    Chapter(Chapter),
    /// Opens a site from the new tab page.
    OpenSite(usize),
    OpenSiteInTab(usize),
    HideSite(usize),
    StartSearch,
    /// Shows where the program comes from.
    OpenSource,
    /// Adds the page to the bookmarks, or edits its bookmark.
    Bookmark,
    ToggleBar,
    /// Opens a bookmark or shows what is in a folder.
    OpenMark(i64),
    OpenMarkInTab(i64),
    OpenFolder(i64),
    EditMark(i64),
    DeleteMark(i64),
    MoveMark(i64, bool),
    ChooseFolder,
    MoveToFolder(i64),
    SaveMark,
    EnterFolder(i64),
    AddFolder,
    Import,
    Export,
    OpenVisit(i64),
    OpenVisitInTab(i64),
    DeleteVisit(i64),
    MoreFromSite(i64),
    ClearData,
    ClearRange(usize),
    ClearHistory,
    ClearSites,
    ClearCookies,
    ClearDownloads,
    /// Something with the download of this number.
    Download(u64, Act),
    ClearList,
    /// A row in the menu of a page or a text field.
    Context(Choice),
    OpenDownloadFolder,
    ChooseDownloadFolder,
    /// Deletes the cookies of the open site.
    ForgetCookies,
    AlwaysAsk,
    Shields(Do),
    /// Opens a row under the address bar.
    OpenSuggestion(usize),
    OpenSuggestionInTab(usize),
    DeleteSuggestion(usize),
    Set(Settings),
    /// Makes a search engine the one for all searches.
    ChooseEngine(usize),
    ChoosePrivateEngine(usize),
    AddEngine,
    Network(network::Change),
    RemoveEngine(usize),
    /// Lets the tabs of a site stay awake, or not any more.
    KeepAwake(usize),
    AddAwakeSite,
    RemoveAwakeSite(usize),
    /// Does what the dialog asks about.
    Confirm,
    /// Closes the menu, bubble or dialog without doing anything.
    Cancel,
    /// Agrees to what a notice offers.
    Accept(usize),
    Dismiss(usize),
    Focus(Focus),
    Exit,
}

/// Where typed text goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Page,
    Address,
    Find,
    /// Search field of one of the browser's own pages.
    Search,
    /// Name and address of a bookmark or search engine.
    Name,
    Link,
    /// In the dialog for a search engine.
    Keyword,
    // In the dialog for the proxy, together with `Link` and `Name`.
    Password,
    Exceptions,
}

/// What is shown above everything else. There is only one at a time.
enum Overlay {
    None,
    Popup(Popup),
    Editor(Editor),
    Clear(ClearDialog),
    Close(CloseDialog),
    /// Asks before deleting a folder of bookmarks with this many things in it.
    DeleteFolder(i64, usize),
    Engine(EngineDialog),
    /// Asks for a DNS service or a proxy.
    Network(NetworkDialog),
    /// Asks for a site whose tabs stay awake.
    Awake(AwakeDialog),
    /// What is known about the open site.
    Site(SiteBubble),
    /// The latest downloads.
    Downloads,
    /// Asks before a form is sent a second time.
    Resend,
    /// Asks before a secure page sends this over a connection that others can read.
    Insecure(Box<Outgoing>),
    /// What the shields do on the open site.
    Shields(ShieldsPanel),
    /// Asks for a filter list or rule.
    Filter(FilterDialog),
}

/// The content of one of the browser's own pages. It only exists while it is visible.
enum Inner {
    History(HistoryPage),
    Bookmarks(MarksPage),
    Downloads(DownloadsPage),
    Settings(SettingsPage),
    /// The page of an empty tab, which has no address.
    Start(StartPage),
}

impl Inner {
    fn place(&self) -> Option<Place> {
        Some(match self {
            Self::History(_) => Place::History,
            Self::Bookmarks(_) => Place::Bookmarks,
            Self::Downloads(_) => Place::Downloads,
            Self::Settings(_) => Place::Settings,
            Self::Start(_) => return None,
        })
    }
}

/// A line under the toolbar.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Notice {
    Text(String),
    /// Offers the tabs from before a crash.
    Restore,
}

/// Position and size of the window in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

pub struct App {
    /// Missing in tests.
    pub window: Option<Rc<Window>>,
    /// Size of the window in logical pixels.
    size: (f32, f32),
    /// The window as it is when neither maximized nor full screen.
    pub bounds: Option<Bounds>,
    send: SendEvent,
    worker: Worker,
    /// This is a private window: only bookmarks and settings are kept.
    private: bool,
    /// The profile could not be opened. Nothing is kept, and nothing typed is sent anywhere.
    temporary: bool,
    /// The folder of the profile, for the private window.
    dir: Option<PathBuf>,
    fonts: Fonts,
    tabs: Tabs,
    requests: u64,
    settings: Settings,
    /// Requests that were blocked before this start, and how many of them are saved.
    blocked: u64,
    blocked_saved: u64,
    drawing: RefCell<Drawing>,
    next_drawing: usize,
    engines: Engines,
    downloads: Downloads,
    filters: Filters,
    /// DNS and proxy.
    network: Choices,
    system_proxy: SystemProxy,
    /// When to look whether the filter lists are old.
    lists_at: Option<Instant>,
    leaving: Leaving,
    /// The panel of the shields shows all controls.
    advanced: bool,
    /// Zoom in percent by host.
    zooms: HashMap<String, u32>,
    /// Hosts whose tabs never sleep.
    awake: Vec<String>,
    bar: Vec<Bookmark>,
    icons: Icons,
    /// Whether the folder for other bookmarks has something in it.
    has_other: bool,
    /// The address that was last looked up in the bookmarks, and its bookmark.
    marked: (Option<Url>, Option<i64>),
    address: TextField,
    omnibox: Omnibox,
    focus: Focus,
    grants: Grants,
    context: Context,
    find: Option<FindBar>,
    overlay: Overlay,
    inner: Option<Inner>,
    notices: Vec<Notice>,
    /// Windows from before a crash that the person can still get back. They are saved again
    /// with the open tabs, so that a second crash does not lose them.
    offer: Vec<fang_store::Window>,
    over: Over,
    mouse: (f32, f32),
    drag: Drag,
    motion: Motion,
    /// What has to be drawn next.
    due: Cell<Option<Part>>,
    last_click: Option<(Instant, (f32, f32))>,
    /// How many clicks came quickly after each other, up to three.
    clicks: u8,
    modifiers: ModifiersState,
    full_screen: bool,
    /// Shows tabs and toolbar over a full screen page.
    reveal: bool,
    /// The window already shows that the page hangs.
    hung: bool,
    save_at: Option<Instant>,
    /// When the RAM is compared with the limit.
    limit_at: Option<Instant>,
    /// When the clock of the new tab page changes.
    minute: Option<Instant>,
    expired: Instant,
    started: Instant,
    recovering: bool,
    quit: bool,
}

fn tab_from(saved: &fang_store::Tab) -> Tab {
    let url = Url::parse(&saved.url).ok();
    let url = url.filter(|url| is_web(url) || Place::of(url).is_some());
    Tab::restored(url, &saved.title, saved.scroll as f32, saved.pinned)
}

/// The tabs of all windows, and which one to show.
fn tabs_from(windows: &[fang_store::Window]) -> (Vec<Tab>, usize) {
    let tabs = windows.iter().flat_map(|window| &window.tabs);
    let active = windows.first().map_or(0, |window| window.active);
    (tabs.map(tab_from).collect(), active)
}

fn count_tabs(windows: &[fang_store::Window]) -> usize {
    let tabs = windows.iter().flat_map(|window| &window.tabs);
    tabs.filter(|tab| !tab.url.is_empty()).count()
}

impl App {
    /// Starts with the tabs of the last time, if the settings want that, and `url`.
    pub fn new(profile: Profile, url: Option<Url>, send: SendEvent) -> Self {
        let Profile {
            store,
            private,
            dir,
            settings,
            engines,
            zooms,
            sites,
            filters,
            network,
            awake,
            last,
            crashes_again,
            trouble,
            blocked,
            downloads,
            folder,
            ..
        } = profile;
        let bounds = last.windows.first().map(|window| Bounds {
            x: window.x,
            y: window.y,
            width: window.width,
            height: window.height,
            maximized: window.maximized,
        });
        // Tabs that crash Fang at every start must not come back on their own.
        let restore = settings.restore && !crashes_again;
        let mut offer = Vec::new();
        let mut tabs = if restore && !last.windows.is_empty() {
            let (tabs, active) = tabs_from(&last.windows);
            Tabs::restored(tabs, active)
        } else {
            if last.crashed && count_tabs(&last.windows) > 0 {
                offer = last.windows;
            }
            Tabs::new(None)
        };
        let load = url.is_some();
        if let Some(url) = url {
            if tabs.list().len() == 1 && tabs.current().url().is_none() {
                tabs = Tabs::new(Some(url));
            } else {
                tabs.open(Some(url), false);
            }
        }
        let mut app = Self {
            window: None,
            size: (1100.0, 750.0),
            bounds,
            private,
            temporary: !private && store.is_private(),
            worker: Worker::new(store, dir.clone().filter(|_| private), send.clone()),
            dir,
            send,
            fonts: Fonts::new(),
            tabs,
            requests: 0,
            settings,
            blocked: blocked as u64,
            blocked_saved: blocked as u64,
            drawing: RefCell::default(),
            // Not the same one after every start.
            next_drawing: now().rem_euclid(997) as usize,
            engines,
            downloads: Downloads::default(),
            filters,
            network,
            system_proxy: SystemProxy::read(),
            lists_at: None,
            leaving: Leaving::default(),
            advanced: false,
            zooms,
            awake,
            bar: Vec::new(),
            icons: Icons::default(),
            has_other: false,
            marked: (None, None),
            address: TextField::default(),
            omnibox: Omnibox::default(),
            focus: Focus::Page,
            grants: Grants::default(),
            context: Context::default(),
            find: None,
            overlay: Overlay::None,
            inner: None,
            notices: Vec::new(),
            offer,
            over: Over::Nothing,
            mouse: (-1.0, -1.0),
            drag: Drag::None,
            motion: Motion::default(),
            due: Cell::new(None),
            last_click: None,
            clicks: 0,
            modifiers: ModifiersState::empty(),
            full_screen: false,
            reveal: false,
            hung: false,
            save_at: None,
            limit_at: None,
            minute: None,
            expired: Instant::now(),
            started: Instant::now(),
            recovering: last.crashed,
            quit: false,
        };
        if !app.offer.is_empty() {
            app.notices.push(Notice::Restore);
        }
        if let Some(trouble) = trouble {
            app.trouble(&trouble);
        }
        // Before the first request.
        app.use_network();
        let shields = Loader::shared().shields();
        shields.set_settings(settings.shields());
        Loader::shared().restore_sites(&sites);
        if last.crashed && shields.forgets() {
            // The crash closed all sites that do not come back now.
            app.forget_closed();
        }
        app.worker.run(|store| store.expire_history(now()));
        app.restore_downloads(downloads, folder);
        app.marks_changed();
        if load {
            app.load(app.tabs.active(), Some(false), Reload::Nothing);
        }
        app.shown_tab_changed();
        app
    }

    fn redraw(&self) {
        self.due.set(Some(Part::All));
        self.wake();
    }

    /// Draws only the tabs and the toolbar again, which costs almost nothing.
    fn redraw_top(&self) {
        self.due.set(Some(Part::Top.and(self.due.get())));
        self.wake();
    }

    /// Draws only the page again, as long as nothing lies over it.
    fn redraw_page(&self) {
        self.due.set(Some(Part::Page.and(self.due.get())));
        self.wake();
    }

    fn wake(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    /// The window was moved or got another size.
    pub fn window_changed(&mut self) {
        let Some(window) = self.window.clone() else {
            return;
        };
        if window.is_minimized() == Some(true) {
            return;
        }
        let size = window.inner_size();
        if window.is_maximized() {
            if let Some(bounds) = &mut self.bounds {
                bounds.maximized = true;
            }
        } else if !self.full_screen
            && let Ok(at) = window.outer_position()
        {
            self.bounds = Some(Bounds {
                x: at.x,
                y: at.y,
                width: size.width,
                height: size.height,
                maximized: false,
            });
        }
        self.scale_icons(window.scale_factor() as f32);
        let size = size.to_logical(window.scale_factor());
        self.resized((size.width, size.height));
        self.changed();
    }

    fn resized(&mut self, size: (f32, f32)) {
        if size != self.size {
            self.size = size;
            self.relayout();
        }
        self.redraw();
    }

    /// Whether the window should close now. Then call [`Self::finish`].
    pub fn wants_to_quit(&self) -> bool {
        self.quit
    }

    pub fn event(&mut self, event: Event) {
        match event {
            Event::Page(event) => self.page_event(event),
            Event::Download(news) => self.download_news(news),
            Event::Open(url) => {
                self.overlay = Overlay::None;
                let load = url.is_some();
                let index = self.tabs.open(url, false);
                if load {
                    self.load(index, Some(false), Reload::Nothing);
                }
                self.shown_tab_changed();
                if let Some(window) = &self.window {
                    window.set_minimized(false);
                    window.focus_window();
                }
            }
            Event::Answer(answer) => {
                answer(self);
                self.redraw();
            }
            Event::Trouble(trouble) => self.trouble(&trouble),
        }
    }

    fn trouble(&mut self, trouble: &Trouble) {
        let text = strings();
        self.notify(match trouble {
            Trouble::MovedAside => text.moved_aside.into(),
            Trouble::Newer => text.newer_profile.into(),
            Trouble::InUse => text.profile_in_use.into(),
            Trouble::Unavailable(reason) => text.no_profile.replace("{}", reason),
            Trouble::Failed(reason) => text.not_saved.replace("{}", reason),
            Trouble::NotErased => text.not_erased.into(),
        });
    }

    fn notify(&mut self, text: String) {
        let notice = Notice::Text(text);
        if !self.notices.contains(&notice) {
            self.notices.push(notice);
            self.relayout();
        }
    }

    // Saving the open tabs.

    /// Notes that the open tabs should be saved soon.
    fn changed(&mut self) {
        self.follow_sites();
        if self.save_at.is_none() && !self.private {
            self.save_at = Some(Instant::now() + SAVE_DELAY);
        }
    }

    /// When [`Self::tick`] has something to do. `None` while nothing changes.
    pub fn next_tick(&self) -> Option<Instant> {
        let page = self.tabs.current().loaded.as_ref();
        let hung = page.filter(|_| !self.hung).and_then(|page| page.hung_at());
        let times = self.save_at.into_iter().chain(hung);
        let times = times.chain(self.motion.card_due());
        let times = times.chain(self.omnibox.ask_at());
        let times = times.chain(self.shields_due());
        let times = times.chain(self.next_sleep()).chain(self.next_usage());
        times.chain(self.next_minute()).min()
    }

    pub fn tick(&mut self) {
        let page = self.tabs.current().loaded.as_ref();
        let hung = page.is_some_and(|page| page.is_hung());
        if hung != self.hung {
            self.hung = hung;
            self.redraw();
        }
        if self
            .motion
            .card_due()
            .is_some_and(|at| at <= Instant::now())
        {
            self.redraw();
        }
        if self.save_at.is_some_and(|at| at <= Instant::now()) {
            self.save();
        }
        if self.minute.is_some_and(|at| at <= Instant::now()) {
            self.redraw();
        }
        self.minute = self.next_minute();
        if self.omnibox.ask_at().is_some_and(|at| at <= Instant::now()) {
            self.ask_engine();
        }
        self.tick_shields();
        let now = Instant::now();
        self.sleep_tabs(now);
        self.renew_usage(now);
    }

    fn save(&mut self) {
        self.save_at = None;
        if self.private {
            return;
        }
        self.save_blocked();
        let mut windows = vec![self.session(true)];
        windows.extend_from_slice(&self.offer);
        // The restored tab works, so it was not the cause of the crash.
        let recovered = self.recovering && self.tabs.current().loaded.is_some();
        self.recovering &= !recovered;
        self.worker.run(move |store| {
            if recovered {
                store.set_setting(&keys::RECOVERING, &false)?;
            }
            Loader::shared().save(store)?;
            store.save_session(&windows)
        });
    }

    /// Adds what the shields blocked to the number from earlier sessions.
    fn save_blocked(&mut self) {
        let blocked = self.blocked + Loader::shared().blocked();
        if blocked != self.blocked_saved {
            self.blocked_saved = blocked;
            self.worker
                .run(move |store| store.set_setting(&keys::BLOCKED, &(blocked as i64)));
        }
    }

    fn session(&self, with_tabs: bool) -> fang_store::Window {
        let mut window = fang_store::Window {
            active: self.tabs.active(),
            ..Default::default()
        };
        if let Some(bounds) = self.bounds {
            (window.x, window.y) = (bounds.x, bounds.y);
            (window.width, window.height) = (bounds.width, bounds.height);
            window.maximized = bounds.maximized;
        }
        if with_tabs {
            let tabs = self.tabs.list().iter();
            window.tabs = tabs
                .map(|tab| fang_store::Tab {
                    url: tab.saved_address(),
                    title: tab.saved_title().into(),
                    scroll: tab.place().into(),
                    pinned: tab.pinned,
                })
                .collect();
        }
        window
    }

    /// Saves everything before the program ends.
    pub fn finish(&mut self) {
        if self.forgets_downloads() {
            self.drop_downloads();
        }
        if self.private {
            // All that is worth keeping was given to the worker at once.
            return self.worker.finish();
        }
        self.save_blocked();
        let clear = self.settings.clear_on_exit;
        self.finish_downloads();
        let window = self.session(self.settings.restore && !clear);
        self.forget_all_closed();
        self.worker.run(move |store| {
            if clear {
                // Closing the database, which comes next, also removes the last traces.
                erased(clear_on_exit(store))?;
                Loader::shared().forget(fang_store::Time::MIN);
            } else {
                Loader::shared().save(store)?;
            }
            store.save_session(&[window])?;
            store.end_session()
        });
        self.worker.finish();
    }

    // Loading and moving between pages.

    fn viewport(&self) -> Viewport {
        self.viewport_for(self.tabs.current().url())
    }

    /// The page area for the zoom of this address.
    fn viewport_for(&self, url: Option<&Url>) -> Viewport {
        let (width, height) = self.size;
        let zoom = self.zoom_for(url) as f32 / 100.0;
        Viewport {
            width: (width / zoom).max(1.0),
            height: ((height - self.top()) / zoom).max(1.0),
        }
    }

    /// The host whose zoom applies to a page. The browser's own pages share one.
    fn zoom_key(url: &Url) -> &str {
        if is_web(url) {
            url.host_str().unwrap_or_default()
        } else {
            ""
        }
    }

    fn zoom_percent(&self) -> u32 {
        self.zoom_for(self.tabs.current().url())
    }

    fn zoom_for(&self, url: Option<&Url>) -> u32 {
        let own = url.and_then(|url| self.zooms.get(Self::zoom_key(url)));
        own.copied().unwrap_or(self.settings.zoom)
    }

    /// How the page at this address is shown, from its top on.
    fn look(&self, url: Option<&Url>) -> Look {
        let view = self.viewport_for(url);
        Look {
            width: view.width,
            height: view.height,
            scroll: 0.0,
            scale: self.scale() * self.zoom_for(url) as f32 / 100.0,
            pointer: None,
        }
    }

    /// The page area in screen pixels. `None` if it cannot be seen.
    fn page_size(&self) -> Option<(u32, u32)> {
        let scale = self.scale();
        let (width, height) = match &self.window {
            Some(window) => window.inner_size().into(),
            None => (self.size.0 as u32, self.size.1 as u32),
        };
        let height = height.saturating_sub((self.top() * scale).round() as u32);
        (width > 0 && height > 0).then_some((width, height))
    }

    /// Gets the page ready for [`Self::draw`]. Waits up to `wait` for its pixels.
    pub fn prepare(&mut self, wait: Duration) {
        self.ask_page(wait);
        if let Some(loaded) = &mut self.tabs.current_mut().loaded {
            // They are drawn right after this.
            loaded.take_painted();
        }
        self.follow_page();
    }

    /// Tells the current page about the mouse, and waits up to `wait` for the answer.
    fn show_page(&mut self, wait: Duration) {
        self.ask_page(wait);
        self.follow_page();
    }

    /// Asks the current page for the visible part.
    fn ask_page(&mut self, wait: Duration) {
        let tab = self.tabs.current();
        let look = Look {
            scroll: tab.scroll,
            pointer: self.pointer(),
            ..self.look(tab.url())
        };
        let Some(size) = self.page_size() else { return };
        let active = self.focus == Focus::Page && matches!(self.overlay, Overlay::None);
        if let Some(loaded) = &mut self.tabs.current_mut().loaded {
            loaded.set_active(active);
            loaded.show(look, size, wait);
        }
    }

    /// The page about a problem, if there is one instead of the page.
    fn problem(&self) -> Option<notice::Notice<'static>> {
        notice::Notice::of(self.tabs.current().loaded.as_ref()?)
    }

    fn zoom(&self) -> f32 {
        self.zoom_percent() as f32 / 100.0
    }

    fn set_zoom(&mut self, percent: u32) {
        let Some(url) = self.tabs.current().url().cloned() else {
            return;
        };
        let own = (percent != self.settings.zoom).then_some(percent);
        let key = Self::zoom_key(&url).to_owned();
        match own {
            Some(percent) => self.zooms.insert(key, percent),
            None => self.zooms.remove(&key),
        };
        if is_web(&url) {
            self.worker
                .run(move |store| store.set_zoom(url.as_str(), own, now()));
        }
        self.relayout();
    }

    /// Starts loading the address of a tab. `visit` says whether it counts as a visit, and then
    /// whether the address was typed.
    fn load(&mut self, index: usize, visit: Option<bool>, reload: Reload) {
        self.requests += 1;
        let request = self.requests;
        let url = self.tabs.list().get(index).and_then(Tab::url).cloned();
        let look = self.look(url.as_ref());
        let mut starter = self.starter();
        if index == self.tabs.active() {
            self.forget_wishes();
        }
        let (Some(url), Some(tab)) = (url, self.tabs.get_mut(index)) else {
            return;
        };
        let files = std::mem::take(&mut tab.files);
        starter.ask |= files == Files::Ask;
        if tab.must_ask() {
            tab.start(None, None);
            tab.show_question(url);
            self.sync();
            return;
        }
        if is_web(&url) {
            if reload == Reload::Everything {
                tab.icon = None;
            }
            let send = self.send.clone();
            let (post, secret) = tab.take_post();
            let (steps, state) = tab.steps();
            let mut look = look;
            look.scroll = tab.place();
            let order = Order {
                url,
                from: tab.from.clone(),
                post,
                secret,
                reload,
                look,
                icon: tab.icon.as_ref().and_then(TabIcon::source),
                starter: (files != Files::Refuse).then_some(starter),
                steps,
                state,
                area: tab.area.clone(),
            };
            let notify = Arc::new(move |event| send(Event::Page(event)));
            tab.start(Some(page::load(request, order, notify)), visit);
        } else {
            // One of our own pages. It has nothing to load, only something to read again.
            tab.start(None, None);
            tab.loaded = None;
            if index == self.tabs.active() {
                self.inner = None;
            }
        }
        self.sync();
    }

    fn page_event(&mut self, event: page::Event) {
        // The tab may be closed, or already loading something else.
        let index = match event {
            page::Event::Page(id, loaded) => {
                let index = self.tabs.by_request(id);
                if let Some(tab) = index.and_then(|index| self.tabs.get_mut(index)) {
                    tab.show(loaded);
                }
                if index == Some(self.tabs.active()) {
                    self.find_again(false);
                }
                index
            }
            page::Event::News(id) => self.tabs.by_page(id),
        };
        let Some(index) = index else { return };
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        // The title can still be missing before this.
        if tab.update() {
            let visit = tab.visit.take();
            if tab.has_page()
                && !tab.is_secret()
                && let Some(typed) = visit
                && let Some(loaded) = &tab.loaded
            {
                let (url, title) = (loaded.url.clone(), loaded.title.clone());
                self.add_visit(url, title, typed);
            }
            self.changed();
            // The sign of the tab stops turning.
            self.redraw();
        }
        let stepped = self.tabs.get_mut(index).and_then(Tab::take_stepped);
        if let Some((url, title)) = stepped {
            self.add_visit(url, title, false);
            self.changed();
        }
        self.take_icon(index);
        self.watch_limit();
        if index == self.tabs.active() {
            self.follow_page();
            self.update_cursor();
            return;
        }
        self.follow_hidden(index);
        if let Some(loaded) = self.tabs.get_mut(index).and_then(|tab| tab.loaded.as_mut())
            && loaded.take_changed()
        {
            // It does not need its layout yet.
            loaded.rest();
            self.redraw_top();
        }
    }

    fn add_visit(&mut self, url: Url, title: String, typed: bool) {
        if self.private {
            return;
        }
        let expire = self.expired.elapsed() > EXPIRE_EVERY;
        if expire {
            self.expired = Instant::now();
        }
        self.worker.run(move |store| {
            store.add_visit(url.as_str(), &title, now(), typed)?;
            if expire {
                store.expire_history(now())?;
            }
            Ok(())
        });
    }

    /// Shows what the page process has told about the current page.
    fn follow_page(&mut self) {
        self.tabs.current_mut().follow_steps();
        let Some(loaded) = &mut self.tabs.current_mut().loaded else {
            return;
        };
        let (painted, jump) = (loaded.take_painted(), loaded.jump.take());
        let blocked = loaded.take_blocked();
        if loaded.take_changed() {
            self.sync();
        } else if blocked && matches!(self.overlay, Overlay::Shields(_)) {
            self.redraw();
        } else {
            if painted {
                self.redraw_page();
            }
            if blocked {
                self.redraw_top();
            }
        }
        if let Some(place) = jump {
            self.show_match(place);
        }
        self.follow_wishes();
    }

    /// Where typed text leads: an address, or a search with the chosen engine.
    fn typed(&self, text: &str) -> Option<Url> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        typed_address(text).or_else(|| Url::parse(&self.engines.search(text)).ok())
    }

    /// Opens an address in this tab. `from` is the page with the link, if there was one, and
    /// `typed` says that a person entered the address.
    fn go(&mut self, url: Url, from: Option<Url>, typed: bool) {
        let tab = self.tabs.current_mut();
        tab.from = from;
        tab.go(url);
        self.focus = Focus::Page;
        self.end_find();
        self.load(self.tabs.active(), Some(typed), Reload::Nothing);
        self.changed();
    }

    /// Opens an address in this tab, or in a new one behind it.
    fn open(&mut self, url: Url, from: Option<Url>, new_tab: bool) {
        if new_tab {
            let index = self.tabs.open(Some(url), true);
            if let Some(tab) = self.tabs.get_mut(index) {
                tab.from = from;
            }
            self.load(index, Some(false), Reload::Nothing);
            self.changed();
        } else {
            self.go(url, from, false);
        }
    }

    fn travel(&mut self, forward: bool) {
        if let Some(by) = self.tabs.current().next(forward) {
            self.travel_by(self.tabs.active(), by);
        }
    }

    /// Goes some steps back or forward in the history of a tab, if there are so many.
    fn travel_by(&mut self, index: usize, by: i32) {
        let tab = self.tabs.get_mut(index);
        let Some(must_load) = tab.and_then(|tab| tab.travel(by)) else {
            return;
        };
        let is_active = index == self.tabs.active();
        if is_active {
            self.end_find();
        }
        if must_load {
            self.load(index, None, Reload::Nothing);
        } else if is_active {
            self.sync();
        }
        self.changed();
    }

    /// Updates everything that depends on the current tab.
    fn sync(&mut self) {
        if self.tabs.current().is_waiting() {
            return self.load(self.tabs.active(), None, Reload::Nothing);
        }
        let url = self.tabs.current().url();
        // The page of a new tab stays until there is something else to see.
        let stays =
            matches!(self.inner, Some(Inner::Start(_))) && self.tabs.current().loaded.is_none();
        // Nothing for a web page, and no place for an empty tab.
        let wanted = match url {
            Some(url) if stays && is_web(url) => Some(None),
            Some(url) => Place::of(url).map(Some),
            None => Some(None),
        };
        if wanted != self.inner.as_ref().map(Inner::place) {
            self.inner = wanted.map(|place| match place {
                Some(Place::History) => Inner::History(HistoryPage::default()),
                Some(Place::Bookmarks) => Inner::Bookmarks(MarksPage::default()),
                Some(Place::Downloads) => Inner::Downloads(DownloadsPage::default()),
                Some(Place::Settings) => Inner::Settings(SettingsPage::default()),
                None => Inner::Start(StartPage::default()),
            });
            if matches!(self.inner, Some(Inner::Start(_))) {
                let next = &mut self.next_drawing;
                self.tabs.current_mut().drawing.get_or_insert_with(|| {
                    *next += 1;
                    *next
                });
            } else {
                self.drawing.take();
            }
            self.motion.stop_scroll();
            self.tabs.current_mut().scroll = 0.0;
            self.refresh_inner();
            self.release_icons();
        }
        self.find_mark();
        if self.focus != Focus::Address {
            let shown = self.tabs.current().url().map_or("", shown_address);
            self.address.set(shown);
        }
        if !self.is_typing() {
            self.reset_omnibox();
        }
        self.close_old_bubble();
        self.follow_shields();
        self.name_window();
        let tab = self.tabs.current();
        let target = tab.target.unwrap_or(tab.scroll);
        self.set_scroll(target);
        self.redraw();
        let tab = self.tabs.current_mut();
        if tab.request.is_some() && tab.has_page() && tab.scroll < target {
            tab.target = Some(target);
        }
    }

    pub fn name_window(&self) {
        if let Some(window) = &self.window {
            let title = self.title(self.tabs.current());
            window.set_title(&match self.private {
                true => format!("{title} - Fang ({})", strings().private),
                false => format!("{title} - Fang"),
            });
        }
    }

    fn title<'a>(&self, tab: &'a Tab) -> &'a str {
        let text = strings();
        match tab.url().and_then(Place::of) {
            Some(Place::History) => text.history,
            Some(Place::Bookmarks) => text.bookmarks,
            Some(Place::Downloads) => text.downloads,
            Some(Place::Settings) => text.settings,
            None => tab.title().unwrap_or(text.new_tab),
        }
    }

    fn relayout(&mut self) {
        self.sync();
    }

    fn page_height(&self) -> f32 {
        match &self.inner {
            Some(_) => self.inner_height(),
            None => (self.tabs.current().loaded.as_ref()).map_or(0.0, |page| page.height),
        }
    }

    /// Shows this place at once.
    fn scroll_to(&mut self, y: f32) {
        self.motion.stop_scroll();
        self.set_scroll(y);
        self.redraw();
    }

    fn set_scroll(&mut self, y: f32) {
        let end = self.page_height() - self.viewport().height;
        let tab = self.tabs.current_mut();
        let y = y.min(end).max(0.0);
        // While a page is still loading there is nothing to scroll, and its place is kept.
        if tab.has_page() || self.inner.is_some() {
            tab.target = None;
            if tab.scroll != y {
                tab.scroll = y;
                self.changed();
            }
            self.more_visits();
        }
        self.redraw_page();
    }

    fn scroll_by(&mut self, y: f32) {
        self.motion.stop_scroll();
        self.set_scroll(self.tabs.current().scroll + y);
    }

    // Tabs.

    fn select_tab(&mut self, index: usize) {
        self.tabs.select(index);
        self.shown_tab_changed();
    }

    fn shown_tab_changed(&mut self) {
        self.end_find();
        self.motion.stop_scroll();
        self.inner = None;
        self.focus = Focus::Page;
        self.forget_wishes();
        self.relayout();
        self.want_tab_icons();
        if self.tabs.current().url().is_none() {
            self.edit_address();
        }
        self.watch_limit();
        self.changed();
    }

    fn edit_address(&mut self) {
        self.focus = Focus::Address;
        let full = self.tabs.current().url().map_or("", Url::as_str);
        self.address.set(full);
        self.address.select_all();
        self.reset_omnibox();
        self.redraw();
    }

    fn close_tab(&mut self, index: usize) {
        if self.tabs.close(index) {
            self.shown_tab_changed();
        } else if self.settings.last_tab_closes {
            self.close_tabs(Closing::Window);
        } else if self.tabs.current().url().is_some() {
            self.tabs.open(None, false);
            self.close_tab(0);
        }
    }

    /// Closes tabs, after asking if there are several.
    fn close_tabs(&mut self, closing: Closing) {
        let count = match closing {
            Closing::Window => self.tabs.list().len(),
            Closing::Others { index, only_right } => self.tabs.others(index, only_right).len(),
        };
        let lost = match closing {
            Closing::Window => self.lost_downloads(),
            Closing::Others { .. } => 0,
        };
        if lost > 0 || (count > 1 && self.settings.warn_close) {
            self.overlay = Overlay::Close(CloseDialog {
                closing,
                count,
                always_ask: true,
                lost,
            });
            self.focus = Focus::Page;
            self.redraw();
        } else {
            self.close_now(closing);
        }
    }

    fn close_now(&mut self, closing: Closing) {
        match closing {
            Closing::Window => self.quit = true,
            Closing::Others { index, only_right } => {
                let others = self.tabs.others(index, only_right);
                self.tabs.close_all(&others, index);
                self.shown_tab_changed();
            }
        }
    }

    /// The person wants to close the window.
    pub fn ask_to_quit(&mut self) {
        if !matches!(self.overlay, Overlay::Close(_)) {
            self.close_tabs(Closing::Window);
        }
    }

    fn toggle_full_screen(&mut self) {
        self.full_screen = !self.full_screen;
        self.reveal = false;
        if let Some(window) = &self.window {
            let mode = self.full_screen.then_some(Fullscreen::Borderless(None));
            window.set_fullscreen(mode);
        }
        self.relayout();
    }

    fn set(&mut self, settings: Settings) {
        let old = std::mem::replace(&mut self.settings, settings);
        if settings.shields() != old.shields() {
            Loader::shared().shields().set_settings(settings.shields());
            self.follow_sites();
        }
        self.worker.run_setting(move |store| {
            settings.write(old, store)?;
            if settings.history_days != old.history_days {
                store.expire_history(now())?;
            }
            Ok(())
        });
        self.watch_limit();
        self.relayout();
    }

    /// Tabs from before a crash come back.
    fn restore_offer(&mut self) {
        let (tabs, active) = tabs_from(&std::mem::take(&mut self.offer));
        if self.tabs.list().len() == 1 && self.tabs.current().url().is_none() {
            self.tabs = Tabs::restored(tabs, active);
        } else {
            self.tabs.add(tabs);
        }
        self.shown_tab_changed();
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::NewTab => {
                self.tabs.open(None, false);
                self.shown_tab_changed();
            }
            Action::NewPrivate => self.open_private(None),
            Action::ReopenTab => {
                if self.tabs.reopen() {
                    self.shown_tab_changed();
                }
            }
            Action::CloseTab(index) => self.close_tab(index),
            Action::CloseOthers(index) => self.close_tabs(Closing::Others {
                index,
                only_right: false,
            }),
            Action::CloseRight(index) => self.close_tabs(Closing::Others {
                index,
                only_right: true,
            }),
            Action::Duplicate(index) => {
                self.tabs.duplicate(index);
                self.shown_tab_changed();
            }
            Action::Pin(index) => {
                self.tabs.toggle_pin(index);
                self.changed();
            }
            Action::ReloadTab(index, reload) => self.reload(index, reload),
            Action::ZoomIn => self.set_zoom(zoom_step(self.zoom_percent(), true)),
            Action::ZoomOut => self.set_zoom(zoom_step(self.zoom_percent(), false)),
            Action::ZoomReset => self.set_zoom(self.settings.zoom),
            Action::FullScreen => self.toggle_full_screen(),
            Action::Find => self.open_find(),
            Action::FindNext(forward) => self.find_next(forward),
            Action::MatchCase => self.toggle_match_case(),
            Action::CloseFind => self.close_find(),
            Action::Show(place) => self.show(place),
            Action::ShowSettings(chapter) => {
                self.show(Place::Settings);
                self.show_chapter(chapter);
            }
            Action::Chapter(chapter) => self.show_chapter(chapter),
            Action::OpenSite(index) => self.open_site(index, false),
            Action::OpenSiteInTab(index) => self.open_site(index, true),
            Action::HideSite(index) => self.hide_site(index),
            Action::StartSearch => self.start_search(),
            Action::OpenSource => self.open_source(),
            Action::Bookmark => self.bookmark_page(),
            Action::ToggleBar => {
                let bar = match self.settings.bar {
                    BarMode::Always => BarMode::NewTab,
                    _ => BarMode::Always,
                };
                self.set(Settings {
                    bar,
                    ..self.settings
                });
            }
            Action::OpenMark(id) => self.open_mark(id, false),
            Action::OpenMarkInTab(id) => self.open_mark(id, true),
            Action::OpenFolder(id) => self.open_folder(id),
            Action::EditMark(id) => self.edit_mark(id),
            Action::DeleteMark(id) => self.delete_mark(id),
            Action::MoveMark(id, up) => self.move_mark(id, up),
            Action::ChooseFolder => self.choose_folder(),
            Action::MoveToFolder(id) => self.move_to_folder(id),
            Action::SaveMark => self.save_mark(),
            Action::EnterFolder(id) => self.enter_folder(id),
            Action::AddFolder => self.add_folder(),
            Action::Import => self.import(),
            Action::Export => self.export(),
            Action::OpenVisit(id) => self.open_visit(id, false),
            Action::OpenVisitInTab(id) => self.open_visit(id, true),
            Action::DeleteVisit(id) => self.delete_visit(id),
            Action::MoreFromSite(id) => self.more_from_site(id),
            // Closing the window does that, and the data of the others is not touched from here.
            Action::ClearData if self.private => self.notify(strings().private_clear.into()),
            Action::ClearData => {
                self.overlay = Overlay::Clear(ClearDialog::default());
                self.focus = Focus::Page;
            }
            Action::ClearRange(_)
            | Action::ClearHistory
            | Action::ClearSites
            | Action::ClearCookies
            | Action::ClearDownloads => {
                self.choose_clear(action);
            }
            Action::Download(id, act) => self.do_download(id, act),
            Action::Context(choice) => self.choose_in_menu(choice),
            Action::ClearList => self.clear_downloads(fang_store::Time::MIN),
            Action::OpenDownloadFolder => {
                crate::downloads::shell::show(&self.download_folder());
            }
            Action::ChooseDownloadFolder => self.choose_folder_for_downloads(),
            Action::ForgetCookies => self.forget_cookies(),
            Action::Shields(what) => self.do_shields(what),
            Action::AlwaysAsk => {
                if let Overlay::Close(dialog) = &mut self.overlay {
                    dialog.always_ask = !dialog.always_ask;
                }
            }
            Action::OpenSuggestion(index) => self.open_suggestion(index, Target::Here),
            Action::OpenSuggestionInTab(index) => {
                self.open_suggestion(index, Target::Background);
            }
            Action::DeleteSuggestion(index) => self.delete_suggestion(index),
            Action::Set(settings) => self.set(settings),
            Action::ChooseEngine(index) => self.choose_engine(index),
            Action::ChoosePrivateEngine(index) => self.choose_private_engine(index),
            Action::AddEngine => self.add_engine(),
            Action::Network(change) => self.change_network(change),
            Action::RemoveEngine(index) => self.remove_engine(index),
            Action::KeepAwake(index) => self.toggle_awake(index),
            Action::AddAwakeSite => self.add_awake_site(),
            Action::RemoveAwakeSite(index) => self.remove_awake_site(index),
            Action::Confirm => self.confirm(),
            Action::Cancel => self.close_overlay(),
            Action::Accept(index) => {
                self.dismiss(index);
                self.restore_offer();
            }
            Action::Dismiss(index) => {
                if self.dismiss(index) == Some(Notice::Restore) {
                    self.offer.clear();
                    self.changed();
                }
            }
            Action::Focus(focus) => self.focus = focus,
            Action::Exit => self.ask_to_quit(),
        }
        self.redraw();
    }

    fn dismiss(&mut self, index: usize) -> Option<Notice> {
        let found = (index < self.notices.len()).then(|| self.notices.remove(index));
        self.relayout();
        found
    }

    fn close_overlay(&mut self) {
        self.overlay = Overlay::None;
        if matches!(
            self.focus,
            Focus::Name | Focus::Link | Focus::Keyword | Focus::Password | Focus::Exceptions
        ) {
            self.focus = Focus::Page;
        }
        self.redraw();
    }

    /// Does what the open dialog asks about.
    fn confirm(&mut self) {
        match std::mem::replace(&mut self.overlay, Overlay::None) {
            Overlay::Clear(dialog) => self.clear_data(dialog),
            Overlay::DeleteFolder(id, _) => self.delete_mark_now(id),
            Overlay::Engine(dialog) => self.save_engine(dialog),
            Overlay::Network(dialog) => self.save_network(dialog),
            Overlay::Resend => self.send_again(),
            Overlay::Insecure(form) => self.send_form(*form),
            Overlay::Filter(dialog) => self.save_filter(dialog),
            Overlay::Awake(dialog) => self.save_awake_site(dialog),
            Overlay::Close(dialog) => {
                if !dialog.always_ask {
                    self.set(Settings {
                        warn_close: false,
                        ..self.settings
                    });
                }
                self.close_now(dialog.closing);
            }
            other => self.overlay = other,
        }
    }

    /// Shows one of the browser's own pages: the tab that already has it, or else an empty tab
    /// or a new one.
    fn show(&mut self, place: Place) {
        let mut tabs = self.tabs.list().iter();
        let open = tabs.position(|tab| tab.url().and_then(Place::of) == Some(place));
        if let Some(index) = open {
            self.select_tab(index);
        } else {
            if self.tabs.current().url().is_some() {
                self.tabs.open(None, false);
            }
            self.go(place.url(), None, false);
        }
        if place != Place::Settings {
            self.focus = Focus::Search;
        }
    }

    fn refresh_inner(&mut self) {
        match &self.inner {
            Some(Inner::History(_)) => self.read_history(),
            Some(Inner::Bookmarks(_)) => self.read_marks(),
            Some(Inner::Downloads(_)) => self.read_downloads(),
            Some(Inner::Start(_)) => self.read_start(),
            Some(Inner::Settings(_)) | None => {}
        }
    }

    fn show_chapter(&mut self, chapter: Chapter) {
        if let Some(Inner::Settings(page)) = &mut self.inner {
            page.chapter = chapter;
            page.search.set("");
        }
        self.focus = Focus::Page;
        self.scroll_to(0.0);
    }

    /// The button or bookmark under the toolbar that a menu belongs to.
    fn chrome_area(&self, hit: Hit) -> Option<fang_layout::Rect> {
        self.with_state(|state| state.area(hit, &self.fonts))
    }
}
