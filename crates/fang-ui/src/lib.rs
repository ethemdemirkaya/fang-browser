//! The browser's own interface: tab strip, toolbar and menu.
//!
//! All positions are in logical pixels. The caller owns the state; this crate only
//! draws it and says what is under the mouse.

mod draw;
mod field;
pub mod icons;

pub use draw::{address_offset, draw};
use fang_layout::Rect;
pub use field::{Move, TextField};

pub const STRIP_HEIGHT: f32 = 40.0;
pub const TOOLBAR_HEIGHT: f32 = 40.0;
/// Height of everything above the page.
pub const HEIGHT: f32 = STRIP_HEIGHT + TOOLBAR_HEIGHT + 1.0;

const TAB_LEFT: f32 = 6.0;
const TAB_TOP: f32 = 4.0;
const TAB_HEIGHT: f32 = 32.0;
const TAB_GAP: f32 = 4.0;
const TAB_MAX: f32 = 242.0;
const TAB_MIN: f32 = 36.0;
/// Narrower tabs only show their close button when they are active.
const TAB_CLOSE_MIN: f32 = 72.0;
const CONTROL_WIDTH: f32 = 46.0;
const BUTTON: f32 = 28.0;
const MENU_WIDTH: f32 = 280.0;
const MENU_ROW: f32 = 32.0;
const MENU_PADDING: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Tab(usize),
    CloseTab(usize),
    NewTab,
    Back,
    Forward,
    Reload,
    Address,
    Menu,
    MenuItem(usize),
    Minimize,
    Maximize,
    Close,
    /// Empty part of the tab strip, used to move the window.
    Strip,
    /// Empty part of the toolbar or menu.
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
}

pub struct MenuItem<'a> {
    pub label: &'a str,
    pub shortcut: &'a str,
}

pub struct State<'a> {
    pub width: f32,
    pub tabs: &'a [TabView<'a>],
    pub active: usize,
    /// How far the sign of loading tabs has turned, from 0 to 1.
    pub spin: f32,
    pub address: &'a TextField,
    pub editing: bool,
    /// Shown in the empty address bar.
    pub placeholder: &'a str,
    pub not_secure: &'a str,
    pub security: Security,
    pub can_back: bool,
    pub can_forward: bool,
    pub maximized: bool,
    pub hover: Option<Hit>,
    pub menu: Option<&'a [MenuItem<'a>]>,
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
    fn tab_width(&self) -> f32 {
        // Room for the new tab button, some space to drag, and the window buttons.
        let free = self.width - TAB_LEFT - 34.0 - 40.0 - 3.0 * CONTROL_WIDTH;
        (free / self.tabs.len().max(1) as f32 - TAB_GAP).clamp(TAB_MIN, TAB_MAX)
    }

    fn tab(&self, index: usize) -> Rect {
        let width = self.tab_width();
        let x = TAB_LEFT + index as f32 * (width + TAB_GAP);
        rect(x, TAB_TOP, width, TAB_HEIGHT)
    }

    fn tab_close(&self, index: usize) -> Option<Rect> {
        let tab = self.tab(index);
        (tab.width >= TAB_CLOSE_MIN || index == self.active)
            .then(|| rect(tab.x + tab.width - 26.0, tab.y + 6.0, 20.0, 20.0))
    }

    fn new_tab(&self) -> Rect {
        let x = self.tab(self.tabs.len()).x;
        rect(x + 3.0, TAB_TOP + 2.0, BUTTON, BUTTON)
    }

    /// `slot` counts from the right: close, maximize, minimize.
    fn control(&self, slot: usize) -> Rect {
        let x = self.width - (slot + 1) as f32 * CONTROL_WIDTH;
        rect(x, 0.0, CONTROL_WIDTH, STRIP_HEIGHT)
    }

    fn button(&self, center: f32) -> Rect {
        let y = STRIP_HEIGHT + (TOOLBAR_HEIGHT - BUTTON) / 2.0;
        rect(center - BUTTON / 2.0, y, BUTTON, BUTTON)
    }

    fn address(&self) -> Rect {
        // Centred, like in the reference design, until the window gets narrow.
        let margin = (self.width * 0.205).clamp(110.0, 225.0);
        let width = (self.width - 2.0 * margin).clamp(120.0, 1100.0);
        let x = ((self.width - width) / 2.0).max(110.0);
        rect(x, STRIP_HEIGHT + 4.0, width, 32.0)
    }

    fn menu_button(&self) -> Rect {
        self.button(self.width - 20.0)
    }

    fn menu_box(&self) -> Option<Rect> {
        let height = self.menu?.len() as f32 * MENU_ROW + 2.0 * MENU_PADDING;
        let x = self.width - MENU_WIDTH - 6.0;
        Some(rect(
            x,
            STRIP_HEIGHT + TOOLBAR_HEIGHT - 2.0,
            MENU_WIDTH,
            height,
        ))
    }

    fn menu_row(&self, index: usize) -> Option<Rect> {
        let menu = self.menu_box()?;
        let y = menu.y + MENU_PADDING + index as f32 * MENU_ROW;
        Some(rect(menu.x, y, menu.width, MENU_ROW))
    }

    /// Finds what is at a position. `None` means the page.
    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if let (Some(items), Some(menu)) = (self.menu, self.menu_box())
            && menu.contains(x, y)
        {
            let row = (0..items.len())
                .find(|row| self.menu_row(*row).is_some_and(|rect| rect.contains(x, y)));
            return Some(row.map_or(Hit::Nothing, Hit::MenuItem));
        }
        if y >= HEIGHT {
            return None;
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
        let buttons = [
            (self.button(20.0), Hit::Back),
            (self.button(50.0), Hit::Forward),
            (self.button(80.0), Hit::Reload),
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

    fn with_state<T>(tabs: usize, width: f32, run: impl Fn(State) -> T) -> T {
        let tabs: Vec<_> = (0..tabs)
            .map(|_| TabView {
                title: "Işık",
                loading: false,
            })
            .collect();
        let items = [MenuItem {
            label: "a",
            shortcut: "",
        }];
        run(State {
            width,
            tabs: &tabs,
            active: 0,
            spin: 0.0,
            address: &TextField::default(),
            editing: false,
            placeholder: "",
            not_secure: "",
            security: Security::Secure,
            can_back: false,
            can_forward: false,
            maximized: false,
            hover: None,
            menu: Some(&items),
        })
    }

    #[test]
    fn matches_the_reference_layout() {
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
                (600.0, 60.0, Hit::Address),
                (1080.0, 60.0, Hit::Menu),
                (150.0, 60.0, Hit::Nothing),
                (1000.0, 100.0, Hit::MenuItem(0)),
            ] {
                assert_eq!(state.hit(x, y), Some(hit), "{x} {y}");
            }
            assert_eq!(state.hit(500.0, 300.0), None);
        });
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
}
