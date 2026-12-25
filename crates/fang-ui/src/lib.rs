//! The browser's own interface: tab strip, toolbar, bookmark bar, and the parts that menus,
//! dialogs and the browser's own pages are made of.
//!
//! All positions are in logical pixels. The caller owns the state; this crate only
//! draws it and says what is under the mouse.

mod downloads;
mod draw;
mod field;
pub mod icons;
mod key;
mod moon;
pub mod motion;
mod palette;
mod panel;
mod shields;

pub use downloads::{DownloadsView, FOLDER, PAUSE, PLAY};
pub use draw::{address_offset, draw};
use fang_image::Image;
use fang_layout::Rect;
use fang_text::Fonts;
pub use field::{Move, TextField};
pub use key::KEY;
pub use moon::MOON;
pub use panel::{
    Button, CARD, Element, Look, Type, draw_panel, field_offset, hit_panel, marked_width,
    text_width,
};
pub use shields::ShieldsView;

pub const STRIP_HEIGHT: f32 = 40.0;
pub const TOOLBAR_HEIGHT: f32 = 40.0;
/// Height of the bookmark bar with its bottom line.
pub const BAR_HEIGHT: f32 = 33.0;
/// Height of tabs and toolbar.
pub const HEIGHT: f32 = STRIP_HEIGHT + TOOLBAR_HEIGHT + 1.0;

const TAB_LEFT: f32 = 6.0;
const TAB_TOP: f32 = 4.0;
const TAB_HEIGHT: f32 = 32.0;
const TAB_GAP: f32 = 4.0;
pub const TAB_MAX: f32 = 242.0;
pub const TAB_MIN: f32 = 36.0;
const TAB_PINNED: f32 = 36.0;
/// Narrower tabs only show their close button when they are active.
const TAB_CLOSE_MIN: f32 = 72.0;
const CONTROL_WIDTH: f32 = 46.0;
const BUTTON: f32 = 28.0;
/// Width of the sign of a private window without its name.
const PRIVATE_SIGN: f32 = 32.0;
const BAR_LEFT: f32 = 8.0;
const BAR_ITEM: f32 = 26.0;
const BAR_TEXT_MAX: f32 = 130.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Tab(usize),
    CloseTab(usize),
    NewTab,
    Back,
    Forward,
    Reload,
    /// The sign at the start of the address bar that tells about the connection.
    Site,
    Address,
    /// At the right end of the address bar.
    Shields,
    /// A password waits to be saved.
    Key,
    Bookmark,
    Downloads,
    Menu,
    /// Bookmark on the bar.
    BarItem(usize),
    /// Bookmarks that do not fit on the bar, from this one on.
    BarMore(usize),
    /// The folder at the right end of the bar.
    BarOther,
    Minimize,
    Maximize,
    Close,
    /// Empty part of the tab strip, used to move the window.
    Strip,
    /// Empty part of the toolbar or bookmark bar.
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Security {
    /// Pages made by the browser itself.
    Internal,
    Secure,
    NotSecure,
}

pub struct TabView<'a> {
    pub title: &'a str,
    pub loading: bool,
    /// The page is not in memory. It is loaded when the tab is shown.
    pub asleep: bool,
    /// The icon of the site, or else a globe.
    pub icon: Option<&'a Image>,
    /// Pinned tabs come first and only show their icon.
    pub pinned: bool,
}

/// A tab that is closed and still getting narrower.
pub struct Closing<'a> {
    pub tab: TabView<'a>,
    pub x: f32,
    pub width: f32,
    pub active: bool,
}

/// Where the tabs are while they move.
#[derive(Clone, Copy, Default)]
pub struct Moving<'a> {
    /// Left edge and width of every tab. Empty if all are where they belong.
    pub tabs: &'a [(f32, f32)],
    pub closing: &'a [Closing<'a>],
    /// Left edge of the place after the last tab.
    pub end: Option<f32>,
    /// Tabs are not wider than this. After closing one with the mouse, the next cross has to
    /// get under it.
    pub widest: Option<f32>,
}

pub struct BarItem<'a> {
    pub title: &'a str,
    pub folder: bool,
    pub icon: Option<&'a Image>,
}

/// The bookmark bar.
pub struct Bar<'a> {
    pub items: &'a [BarItem<'a>],
    /// Name of the folder at the right end, if it has something in it.
    pub other: Option<&'a str>,
    /// Shown while there are no bookmarks.
    pub hint: &'a str,
}

pub struct State<'a> {
    pub width: f32,
    pub tabs: &'a [TabView<'a>],
    pub active: usize,
    /// Seconds that the sign of loading tabs has been turning.
    pub spin: f32,
    pub address: &'a TextField,
    pub editing: bool,
    /// The search engine that the typed words are for, in front of them.
    pub engine: Option<&'a str>,
    /// Shown in the empty address bar.
    pub placeholder: &'a str,
    pub not_secure: &'a str,
    /// The name of a private window, which also has colors of its own.
    pub private: Option<&'a str>,
    pub security: Security,
    pub can_back: bool,
    pub can_forward: bool,
    /// Whether the page is a bookmark. `None` if it cannot be one.
    pub bookmarked: Option<bool>,
    pub maximized: bool,
    /// What lights up under the mouse, and how much, from 0 to 1.
    pub glow: &'a [(Hit, f32)],
    pub menu_open: bool,
    /// `None` for pages that the shields have nothing to do with.
    pub shields: Option<ShieldsView>,
    /// The panel under the button is open.
    pub shields_open: bool,
    /// Whether the bubble under the button for passwords is open. `None` hides the button.
    pub key: Option<bool>,
    /// `None` hides the button.
    pub downloads: Option<DownloadsView>,
    pub bar: Option<Bar<'a>>,
    /// Tab that is being moved, and its left edge.
    pub dragged: Option<(usize, f32)>,
    pub moving: Moving<'a>,
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

impl State<'_> {
    /// Height of everything above the page.
    pub fn height(&self) -> f32 {
        HEIGHT + if self.bar.is_some() { BAR_HEIGHT } else { 0.0 }
    }

    fn glow(&self, hit: Hit) -> f32 {
        let found = self.glow.iter().find(|(other, _)| *other == hit);
        found.map_or(0.0, |(_, glow)| *glow)
    }

    fn pinned(&self) -> usize {
        self.tabs.iter().take_while(|tab| tab.pinned).count()
    }

    /// Width of tabs that are not pinned.
    pub fn tab_width(&self) -> f32 {
        // Room for the new tab button, some space to drag, and the window buttons.
        let free = self.width - TAB_LEFT - 34.0 - 40.0 - 3.0 * CONTROL_WIDTH;
        let pinned = self.pinned();
        let free = free - pinned as f32 * (TAB_PINNED + TAB_GAP);
        let count = (self.tabs.len() - pinned).max(1);
        let width = (free / count as f32 - TAB_GAP).clamp(TAB_MIN, TAB_MAX);
        self.moving.widest.map_or(width, |widest| width.min(widest))
    }

    /// Place of a tab, ignoring that it may be moving.
    pub fn slot(&self, index: usize) -> Rect {
        let pinned = self.pinned();
        let start = TAB_LEFT + index.min(pinned) as f32 * (TAB_PINNED + TAB_GAP);
        if index < pinned {
            return rect(start, TAB_TOP, TAB_PINNED, TAB_HEIGHT);
        }
        let width = self.tab_width();
        let x = start + (index - pinned) as f32 * (width + TAB_GAP);
        rect(x, TAB_TOP, width, TAB_HEIGHT)
    }

    fn tab(&self, index: usize) -> Rect {
        let slot = self.slot(index);
        match self.dragged {
            Some((dragged, x)) if dragged == index => rect(x, slot.y, slot.width, slot.height),
            _ => match self.moving.tabs.get(index) {
                Some((x, width)) => rect(*x, slot.y, *width, slot.height),
                None => slot,
            },
        }
    }

    /// Where a dragged tab belongs when its left edge is at `x`. It stays in its group.
    pub fn drop_place(&self, index: usize, x: f32) -> usize {
        let pinned = self.pinned();
        let group = if index < pinned {
            0..pinned
        } else {
            pinned..self.tabs.len()
        };
        let distance = |other: &usize| (self.slot(*other).x - x).abs();
        group
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
            .unwrap_or(index)
    }

    fn tab_close(&self, index: usize) -> Option<Rect> {
        let tab = self.tab(index);
        let pinned = self.tabs.get(index).is_some_and(|tab| tab.pinned);
        (!pinned && (tab.width >= TAB_CLOSE_MIN || index == self.active))
            .then(|| rect(tab.x + tab.width - 26.0, tab.y + 6.0, 20.0, 20.0))
    }

    fn new_tab(&self) -> Rect {
        let x = self.moving.end;
        let x = x.unwrap_or_else(|| self.slot(self.tabs.len()).x);
        rect(x + 3.0, TAB_TOP + 2.0, BUTTON, BUTTON)
    }

    /// `slot` counts from the right: close, maximize, minimize.
    fn control(&self, slot: usize) -> Rect {
        let x = self.width - (slot + 1) as f32 * CONTROL_WIDTH;
        rect(x, 0.0, CONTROL_WIDTH, STRIP_HEIGHT)
    }

    fn bookmark_button(&self) -> Rect {
        self.button(self.address().x - 23.0)
    }

    fn button(&self, center: f32) -> Rect {
        let y = STRIP_HEIGHT + (TOOLBAR_HEIGHT - BUTTON) / 2.0;
        rect(center - BUTTON / 2.0, y, BUTTON, BUTTON)
    }

    fn address(&self) -> Rect {
        // Centred, like in the reference design, until the window gets narrow.
        let margin = (self.width * 0.205).clamp(132.0, 225.0);
        let width = (self.width - 2.0 * margin).clamp(120.0, 1100.0);
        let x = ((self.width - width) / 2.0).max(132.0);
        rect(x, STRIP_HEIGHT + 4.0, width, 32.0)
    }

    /// The sign for the connection, with its text. Pages of the browser itself have none.
    fn site_button(&self, fonts: &Fonts) -> Option<Rect> {
        if self.editing || self.security == Security::Internal {
            return None;
        }
        let area = self.address();
        let end = draw::address_text(self, fonts).x;
        Some(rect(area.x + 3.0, area.y + 3.0, end - area.x - 6.0, 26.0))
    }

    fn menu_button(&self) -> Rect {
        self.button(self.width - 20.0)
    }

    /// The sign of a private window, left of the buttons at the end. Its words come only if there
    /// is room for them. `None` if not even the sign fits.
    fn private_sign(&self, fonts: &Fonts) -> Option<Rect> {
        let name = self.private?;
        let address = self.address();
        let end = self.width - 70.0;
        let room = end - address.x - address.width - 8.0;
        let words = PRIVATE_SIGN + text_width(fonts, Type::Small, name).ceil() + 8.0;
        let width = [words, PRIVATE_SIGN].into_iter().find(|w| *w <= room)?;
        Some(rect(end - width, STRIP_HEIGHT + 7.0, width, 26.0))
    }

    /// The places on the bookmark bar.
    fn bar_places(&self, fonts: &Fonts) -> Vec<(Rect, Hit)> {
        let Some(bar) = &self.bar else {
            return Vec::new();
        };
        let y = HEIGHT + 2.0;
        let width = |title: &str, folder: bool| {
            let icon = if folder { 0.0 } else { 20.0 };
            let arrow = if folder { 14.0 } else { 0.0 };
            16.0 + icon + arrow + text_width(fonts, Type::Small, title).min(BAR_TEXT_MAX)
        };
        let mut places = Vec::new();
        let mut end = self.width - BAR_LEFT;
        if let Some(other) = bar.other {
            end -= width(other, true);
            places.push((rect(end, y, width(other, true), BAR_ITEM), Hit::BarOther));
            end -= 8.0;
        }
        let mut x = BAR_LEFT;
        for (index, item) in bar.items.iter().enumerate() {
            let width = width(item.title, item.folder);
            // Keep room for the button that shows the rest.
            let last = index + 1 == bar.items.len();
            if x + width > end - if last { 0.0 } else { BUTTON } {
                places.push((rect(x, y, BUTTON, BAR_ITEM), Hit::BarMore(index)));
                break;
            }
            places.push((rect(x, y, width, BAR_ITEM), Hit::BarItem(index)));
            x += width + 2.0;
        }
        places
    }

    /// The area of a button, tab or bookmark, to open a menu next to it.
    pub fn area(&self, hit: Hit, fonts: &Fonts) -> Option<Rect> {
        match hit {
            Hit::Bookmark => Some(self.bookmark_button()),
            Hit::Menu => Some(self.menu_button()),
            Hit::Address => Some(self.address()),
            Hit::Site => self.site_button(fonts),
            Hit::Shields => self.shields_button(),
            Hit::Key => self.key_button(),
            Hit::Downloads => self.downloads_button(),
            _ => {
                let mut places = self.bar_places(fonts).into_iter();
                places
                    .find(|(_, other)| *other == hit)
                    .map(|(area, _)| area)
            }
        }
    }

    /// Finds what is at a position. `None` means the page.
    pub fn hit(&self, fonts: &Fonts, x: f32, y: f32) -> Option<Hit> {
        if y >= self.height() {
            return None;
        }
        if y >= HEIGHT {
            let mut places = self.bar_places(fonts).into_iter();
            let found = places.find(|(area, _)| area.contains(x, y));
            return Some(found.map_or(Hit::Nothing, |(_, hit)| hit));
        }
        if y < STRIP_HEIGHT {
            for (slot, hit) in [Hit::Close, Hit::Maximize, Hit::Minimize]
                .into_iter()
                .enumerate()
            {
                if self.control(slot).contains(x, y) {
                    return Some(hit);
                }
            }
            for index in 0..self.tabs.len() {
                if self
                    .tab_close(index)
                    .is_some_and(|rect| rect.contains(x, y))
                {
                    return Some(Hit::CloseTab(index));
                }
                if self.tab(index).contains(x, y) {
                    return Some(Hit::Tab(index));
                }
            }
            return Some(match self.new_tab().contains(x, y) {
                true => Hit::NewTab,
                false => Hit::Strip,
            });
        }
        if self
            .site_button(fonts)
            .is_some_and(|rect| rect.contains(x, y))
        {
            return Some(Hit::Site);
        }
        if self
            .shields_button()
            .is_some_and(|rect| rect.contains(x, y))
        {
            return Some(Hit::Shields);
        }
        if self.key_button().is_some_and(|rect| rect.contains(x, y)) {
            return Some(Hit::Key);
        }
        let downloads = self.downloads_button();
        if downloads.is_some_and(|rect| rect.contains(x, y)) {
            return Some(Hit::Downloads);
        }
        let buttons = [
            (self.button(20.0), Hit::Back),
            (self.button(50.0), Hit::Forward),
            (self.button(80.0), Hit::Reload),
            (self.bookmark_button(), Hit::Bookmark),
            (self.address(), Hit::Address),
            (self.menu_button(), Hit::Menu),
        ];
        let found = buttons.into_iter().find(|(rect, _)| rect.contains(x, y));
        Some(found.map_or(Hit::Nothing, |(_, hit)| hit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TAB: TabView = TabView {
        title: "Işık",
        loading: false,
        asleep: false,
        icon: None,
        pinned: false,
    };

    fn state<'a>(tabs: &'a [TabView<'a>], width: f32, address: &'a TextField) -> State<'a> {
        State {
            width,
            tabs,
            active: 0,
            spin: 0.0,
            address,
            editing: false,
            engine: None,
            placeholder: "",
            not_secure: "",
            private: None,
            security: Security::Secure,
            can_back: false,
            can_forward: false,
            bookmarked: Some(false),
            maximized: false,
            glow: &[],
            menu_open: false,
            shields: None,
            shields_open: false,
            key: None,
            downloads: None,
            bar: None,
            dragged: None,
            moving: Moving::default(),
        }
    }

    fn with_state<T>(tabs: usize, width: f32, run: impl Fn(State) -> T) -> T {
        let tabs: Vec<_> = (0..tabs).map(|_| TAB).collect();
        run(state(&tabs, width, &TextField::default()))
    }

    #[test]
    fn matches_the_reference_layout() {
        let fonts = Fonts::new();
        with_state(2, 1100.0, |state| {
            assert_eq!(state.tab(1), rect(252.0, 4.0, 242.0, 32.0));
            assert_eq!(state.address(), rect(225.0, 44.0, 650.0, 32.0));
            for (x, y, hit) in [
                (100.0, 20.0, Hit::Tab(0)),
                (232.0, 20.0, Hit::CloseTab(0)),
                (300.0, 20.0, Hit::Tab(1)),
                (515.0, 20.0, Hit::NewTab),
                (700.0, 20.0, Hit::Strip),
                (985.0, 20.0, Hit::Minimize),
                (1031.0, 20.0, Hit::Maximize),
                (1099.0, 0.0, Hit::Close),
                (20.0, 60.0, Hit::Back),
                (50.0, 60.0, Hit::Forward),
                (80.0, 60.0, Hit::Reload),
                (202.0, 60.0, Hit::Bookmark),
                (240.0, 60.0, Hit::Site),
                (600.0, 60.0, Hit::Address),
                (1080.0, 60.0, Hit::Menu),
                (150.0, 60.0, Hit::Nothing),
            ] {
                assert_eq!(state.hit(&fonts, x, y), Some(hit), "{x} {y}");
            }
            assert_eq!(state.hit(&fonts, 500.0, 300.0), None);
            assert_eq!(state.hit(&fonts, 500.0, HEIGHT), None);
        });
    }

    #[test]
    fn only_web_pages_tell_about_their_connection() {
        let fonts = Fonts::new();
        let address = TextField::default();
        let mut state = state(&[TAB], 1100.0, &address);
        let hit = |state: &State, x| state.hit(&fonts, x, 60.0);
        assert_eq!(hit(&state, 280.0), Some(Hit::Address));
        state.not_secure = "Not secure";
        state.security = Security::NotSecure;
        assert_eq!(hit(&state, 280.0), Some(Hit::Site));
        state.editing = true;
        assert_eq!(hit(&state, 240.0), Some(Hit::Address));
        state.editing = false;
        state.security = Security::Internal;
        assert_eq!(hit(&state, 240.0), Some(Hit::Address));
    }

    #[test]
    fn the_shields_are_at_the_end_of_the_address() {
        let fonts = Fonts::new();
        let address = TextField::default();
        for width in [330.0, 400.0, 1100.0, 3000.0] {
            let mut state = state(&[TAB], width, &address);
            state.security = Security::NotSecure;
            let end = state.address().x + state.address().width;
            assert_eq!(state.hit(&fonts, end - 15.0, 60.0), Some(Hit::Address));
            let room = draw::address_text(&state, &fonts);
            let count = u32::MAX;
            state.shields = Some(ShieldsView { on: true, count });
            assert_eq!(state.hit(&fonts, end - 15.0, 60.0), Some(Hit::Shields));
            let button = state.area(Hit::Shields, &fonts).unwrap();
            let text = draw::address_text(&state, &fonts);
            assert!(text.width < room.width && text.x + text.width <= button.x);
        }
    }

    #[test]
    fn the_key_is_left_of_the_shields() {
        let fonts = Fonts::new();
        let address = TextField::default();
        for width in [330.0, 400.0, 1100.0, 3000.0] {
            let mut state = state(&[TAB], width, &address);
            state.key = Some(false);
            for shields in [None, Some(ShieldsView { on: true, count: 5 })] {
                state.shields = shields;
                let key = state.area(Hit::Key, &fonts).unwrap();
                let middle = key.x + key.width / 2.0;
                assert_eq!(state.hit(&fonts, middle, 60.0), Some(Hit::Key));
                let text = draw::address_text(&state, &fonts);
                assert!(text.x + text.width <= key.x, "{width}");
                let end = state.shields_button().map_or(f32::MAX, |shields| shields.x);
                assert!(key.x + key.width <= end, "{width}");
            }
        }
    }

    #[test]
    fn the_private_sign_never_covers_anything() {
        let fonts = Fonts::new();
        let address = TextField::default();
        let widths = [330.0, 400.0, 600.0, 1100.0, 3000.0].map(|width| {
            let mut state = state(&[TAB], width, &address);
            assert_eq!(state.private_sign(&fonts), None);
            state.private = Some("Private");
            let sign = state.private_sign(&fonts)?;
            assert!(
                sign.x > state.address().x + state.address().width,
                "{width}"
            );
            assert!(
                sign.x + sign.width <= width - 50.0 - BUTTON / 2.0,
                "{width}"
            );
            Some(sign.width)
        });
        assert_eq!(widths[..2], [None, Some(PRIVATE_SIGN)]);
        assert!(widths[3] > Some(PRIVATE_SIGN) && widths[3] == widths[4]);
    }

    #[test]
    fn the_downloads_are_left_of_the_menu() {
        let fonts = Fonts::new();
        let address = TextField::default();
        for width in [330.0, 400.0, 1100.0, 3000.0] {
            let mut state = state(&[TAB], width, &address);
            let hit = |state: &State| state.hit(&fonts, width - 50.0, 60.0);
            assert_eq!(hit(&state), Some(Hit::Nothing), "{width}");
            state.downloads = Some(DownloadsView {
                progress: Some(0.5),
                alert: false,
                open: false,
            });
            assert_eq!(hit(&state), Some(Hit::Downloads), "{width}");
            let button = state.area(Hit::Downloads, &fonts).unwrap();
            assert!(state.address().x + state.address().width <= button.x);
            assert!(button.x + button.width <= state.menu_button().x);
        }
    }

    #[test]
    fn many_tabs_stay_left_of_the_window_buttons() {
        for (tabs, width) in [(1, 300.0), (5, 900.0), (20, 1100.0), (15, 1000.0)] {
            with_state(tabs, width, |state| {
                let end = state.new_tab().x + BUTTON;
                assert!(end <= width - 3.0 * CONTROL_WIDTH, "{tabs} tabs: {end}");
            });
        }
    }

    #[test]
    fn buttons_never_overlap() {
        for width in [400.0, 500.0, 700.0, 1100.0, 3000.0] {
            with_state(1, width, |state| {
                let bookmark = state.bookmark_button();
                assert!(bookmark.x >= state.button(80.0).x + BUTTON, "{width}");
                assert!(bookmark.x + BUTTON <= state.address().x, "{width}");
            });
        }
    }

    #[test]
    fn pinned_tabs_are_narrow_and_keep_apart() {
        let pinned = TabView {
            pinned: true,
            ..TAB
        };
        let tabs = [pinned, TabView { ..TAB }, TabView { ..TAB }];
        let address = TextField::default();
        let state = state(&tabs, 1100.0, &address);
        assert_eq!(state.tab(0).width, TAB_PINNED);
        assert_eq!(state.tab(1).x, 46.0);
        assert_eq!(state.tab_close(0), None);
        assert_eq!(state.drop_place(0, 900.0), 0);
        assert_eq!(state.drop_place(2, 0.0), 1);
        assert_eq!(state.drop_place(1, 300.0), 2);
    }

    #[test]
    fn bookmarks_that_do_not_fit_go_behind_a_button() {
        let fonts = Fonts::new();
        let items: Vec<_> = (0..30)
            .map(|_| BarItem {
                title: "Bookmark",
                folder: false,
                icon: None,
            })
            .collect();
        let address = TextField::default();
        let mut state = state(&[TAB], 600.0, &address);
        state.bar = Some(Bar {
            items: &items,
            other: Some("Other bookmarks"),
            hint: "",
        });
        let y = HEIGHT + 10.0;
        assert_eq!(state.hit(&fonts, 20.0, y), Some(Hit::BarItem(0)));
        assert_eq!(state.hit(&fonts, 580.0, y), Some(Hit::BarOther));
        assert_eq!(state.hit(&fonts, 500.0, state.height()), None);
        let places = state.bar_places(&fonts);
        let Some((more, Hit::BarMore(first))) = places.last() else {
            panic!("no button for the rest");
        };
        assert_eq!(*first, places.len() - 2);
        assert!(more.x + more.width <= places[0].0.x);
    }
}
