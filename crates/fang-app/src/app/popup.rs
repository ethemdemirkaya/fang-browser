//! Menus: the main one, those of the right mouse button, and bookmark folders.

use super::view::{Panel, mark_title, rect};
use super::{Action, App, Focus, Overlay};
use crate::page::Reload;
use crate::place::Place;
use crate::profile::BarMode;
use crate::strings::strings;
use crate::tabs::is_web;
use fang_store::Bookmark;
use fang_ui::{Hit, Look};

const ROW: f32 = 30.0;
const SEPARATOR: f32 = 9.0;
const PADDING: f32 = 6.0;
const WIDTH: f32 = 290.0;

pub struct Item {
    label: String,
    /// Usually the shortcut.
    detail: &'static str,
    action: Option<Action>,
}

impl Item {
    pub fn new(label: impl Into<String>, detail: &'static str, action: Action) -> Self {
        Self {
            label: label.into(),
            detail,
            action: Some(action),
        }
    }

    /// Text that does nothing.
    fn note(label: &str) -> Self {
        Self {
            label: label.into(),
            detail: "",
            action: None,
        }
    }
}

pub struct Popup {
    x: f32,
    y: f32,
    /// `None` is a line.
    items: Vec<Option<Item>>,
    /// Rows that do not fit are reached with the wheel.
    scroll: f32,
    /// The menu of the button at the end of the toolbar.
    pub main: bool,
}

impl Popup {
    fn height(&self) -> f32 {
        let row = |item: &Option<Item>| if item.is_some() { ROW } else { SEPARATOR };
        self.items.iter().map(row).sum::<f32>() + 2.0 * PADDING
    }
}

/// The lines for the bookmarks of a folder.
fn mark_items(marks: &[Bookmark]) -> Vec<Option<Item>> {
    if marks.is_empty() {
        return vec![Some(Item::note(strings().empty_folder))];
    }
    let items = marks.iter().map(|mark| {
        let title = mark_title(mark);
        Some(match mark.url {
            Some(_) => Item::new(title, "", Action::OpenMark(mark.id)),
            None => Item::new(title, "›", Action::OpenFolder(mark.id)),
        })
    });
    items.collect()
}

impl App {
    pub fn open_popup(&mut self, place: (f32, f32), items: Vec<Option<Item>>) {
        if self.focus == Focus::Address {
            self.focus = Focus::Page;
            self.sync();
        }
        self.show_popup(place, items);
    }

    /// Opens a menu that leaves the focus where it is.
    pub fn show_popup(&mut self, (x, y): (f32, f32), items: Vec<Option<Item>>) {
        self.overlay = Overlay::Popup(Popup {
            x,
            y,
            items,
            scroll: 0.0,
            main: false,
        });
        self.redraw();
    }

    pub fn open_main_menu(&mut self) {
        let text = strings();
        let tab = self.tabs.current();
        let has_page = tab.has_page();
        let has_url = tab.url().is_some();
        let bar = match self.settings.bar {
            BarMode::Always => text.hide_bar,
            _ => text.show_bar,
        };
        let reset = text
            .zoom_reset
            .replace("{}", &self.zoom_percent().to_string());
        let show = Action::Show;
        let private = Item::new(text.new_private, "Ctrl+Shift+N", Action::NewPrivate);
        let mut items = vec![Some(Item::new(text.new_tab, "Ctrl+T", Action::NewTab))];
        if !self.private {
            items.push(Some(private));
        }
        if self.tabs.can_reopen() {
            let item = Item::new(text.reopen_tab, "Ctrl+Shift+T", Action::ReopenTab);
            items.push(Some(item));
        }
        items.extend([
            None,
            Some(Item::new(text.history, "Ctrl+H", show(Place::History))),
            Some(Item::new(
                text.bookmarks,
                "Ctrl+Shift+O",
                show(Place::Bookmarks),
            )),
            Some(Item::new(bar, "Ctrl+Shift+B", Action::ToggleBar)),
            Some(Item::new(text.downloads, "Ctrl+J", show(Place::Downloads))),
            Some(Item::new(text.passwords, "", show(Place::Passwords))),
            None,
        ]);
        if has_page {
            items.push(Some(Item::new(text.find, "Ctrl+F", Action::Find)));
        }
        if has_url {
            items.extend([
                Some(Item::new(text.zoom_in, "Ctrl++", Action::ZoomIn)),
                Some(Item::new(text.zoom_out, "Ctrl+-", Action::ZoomOut)),
                Some(Item::new(reset, "Ctrl+0", Action::ZoomReset)),
            ]);
        }
        items.extend([
            Some(Item::new(text.full_screen, "F11", Action::FullScreen)),
            None,
        ]);
        if !self.private {
            let item = Item::new(text.clear_data, "Ctrl+Shift+Del", Action::ClearData);
            items.push(Some(item));
        }
        items.extend([
            Some(Item::new(text.settings, "", show(Place::Settings))),
            Some(Item::new(text.exit, "Alt+F4", Action::Exit)),
        ]);
        let (x, y) = self.menu_place(Hit::Menu);
        self.open_popup((x + 28.0 - WIDTH, y), items);
        if let Overlay::Popup(popup) = &mut self.overlay {
            popup.main = true;
        }
    }

    pub fn open_tab_menu(&mut self, index: usize) {
        let text = strings();
        let Some(tab) = self.tabs.list().get(index) else {
            return;
        };
        let pin = if tab.pinned { text.unpin } else { text.pin };
        let web = tab.url().is_some();
        let mut items = vec![
            Some(Item::new(text.new_tab, "Ctrl+T", Action::NewTab)),
            None,
        ];
        if web {
            items.push(Some(Item::new(
                text.reload,
                "Ctrl+R",
                Action::ReloadTab(index, Reload::Page),
            )));
        }
        items.extend([
            Some(Item::new(text.duplicate, "", Action::Duplicate(index))),
            Some(Item::new(pin, "", Action::Pin(index))),
        ]);
        if let Some(url) = tab.url().filter(|url| is_web(url)) {
            let label = if self.keeps_awake(url) {
                text.let_sleep
            } else {
                text.keep_awake
            };
            items.push(Some(Item::new(label, "", Action::KeepAwake(index))));
        }
        items.extend([
            None,
            Some(Item::new(text.close_tab, "Ctrl+W", Action::CloseTab(index))),
        ]);
        // Only offer what would close something.
        if !self.tabs.others(index, false).is_empty() {
            let item = Item::new(text.close_others, "", Action::CloseOthers(index));
            items.push(Some(item));
        }
        if !self.tabs.others(index, true).is_empty() {
            let item = Item::new(text.close_right, "", Action::CloseRight(index));
            items.push(Some(item));
        }
        if self.tabs.can_reopen() {
            let item = Item::new(text.reopen_tab, "Ctrl+Shift+T", Action::ReopenTab);
            items.extend([None, Some(item)]);
        }
        self.open_popup(self.mouse, items);
    }

    pub fn open_strip_menu(&mut self) {
        let text = strings();
        let mut items = vec![Some(Item::new(text.new_tab, "Ctrl+T", Action::NewTab))];
        if self.tabs.can_reopen() {
            let item = Item::new(text.reopen_tab, "Ctrl+Shift+T", Action::ReopenTab);
            items.push(Some(item));
        }
        if self.tabs.current().url().is_some_and(is_web) {
            let item = Item::new(text.bookmark_page, "Ctrl+D", Action::Bookmark);
            items.push(Some(item));
        }
        self.open_popup(self.mouse, items);
    }

    /// `ordered`: the menu is for a list in which the bookmark can move.
    pub fn open_mark_menu(&mut self, id: i64, folder: bool, ordered: bool) {
        let text = strings();
        let mut items = Vec::new();
        if !folder {
            items.extend([
                Some(Item::new(text.open, "", Action::OpenMark(id))),
                Some(Item::new(text.open_in_tab, "", Action::OpenMarkInTab(id))),
                None,
            ]);
        }
        // The two top folders cannot be changed.
        if id != fang_store::TOOLBAR && id != fang_store::OTHER {
            items.push(Some(Item::new(text.edit, "", Action::EditMark(id))));
            if ordered {
                items.extend([
                    Some(Item::new(text.move_up, "", Action::MoveMark(id, true))),
                    Some(Item::new(text.move_down, "", Action::MoveMark(id, false))),
                ]);
            }
            items.push(Some(Item::new(text.delete, "", Action::DeleteMark(id))));
        }
        if !items.is_empty() {
            self.open_popup(self.mouse, items);
        }
    }

    pub fn open_visit_menu(&mut self, id: i64) {
        let text = strings();
        let items = vec![
            Some(Item::new(text.open, "", Action::OpenVisit(id))),
            Some(Item::new(text.open_in_tab, "", Action::OpenVisitInTab(id))),
            None,
            Some(Item::new(text.more_from_site, "", Action::MoreFromSite(id))),
            Some(Item::new(text.delete_visit, "", Action::DeleteVisit(id))),
        ];
        self.open_popup(self.mouse, items);
    }

    /// Bookmarks that do not fit on the bar.
    pub fn open_bar_rest(&mut self, from: usize) {
        let items = mark_items(self.bar.get(from..).unwrap_or_default());
        let (x, y) = self.menu_place(Hit::BarMore(from));
        self.open_popup((x + 28.0 - WIDTH, y), items);
    }

    pub fn open_folder(&mut self, folder: i64) {
        // Under its button, or where the mouse is for a folder inside another one.
        let mut bar = self.bar.iter();
        let hit = match bar.position(|mark| mark.id == folder) {
            Some(index) => Hit::BarItem(index),
            None => Hit::BarOther,
        };
        let place = if folder == fang_store::OTHER || hit != Hit::BarOther {
            self.menu_place(hit)
        } else {
            self.mouse
        };
        self.worker.ask_kept(
            move |store| store.bookmarks(folder),
            move |app, marks| app.open_popup(place, mark_items(&marks)),
        );
    }

    /// Moves the rows of an open menu if they do not all fit. Returns whether they moved,
    /// or `None` without a menu.
    pub fn scroll_popup(&mut self, steps: f32) -> Option<bool> {
        let room = self.size.1 - 16.0;
        let Overlay::Popup(popup) = &mut self.overlay else {
            return None;
        };
        let end = (popup.height() - room).max(0.0);
        let scroll = (popup.scroll + steps * 3.0 * ROW).clamp(0.0, end);
        let moved = scroll != popup.scroll;
        popup.scroll = scroll;
        self.redraw();
        Some(moved)
    }

    pub fn popup_panel<'a>(&self, popup: &'a Popup, panel: &mut Panel<'a>) {
        let (width, height) = self.size;
        let tall = popup.height().min(height - 16.0);
        let x = popup.x.min(width - WIDTH - 8.0).max(8.0);
        let y = popup.y.min(height - tall - 8.0).max(8.0);
        panel.add(rect(x, y, WIDTH, tall), Look::Box, None);
        let mut row = y + PADDING - popup.scroll;
        for item in &popup.items {
            let size = if item.is_some() { ROW } else { SEPARATOR };
            // Rows are shown whole or not at all, so nothing sticks out of the box.
            if row >= y + PADDING - 0.5 && row + size <= y + tall - PADDING + 0.5 {
                match item {
                    Some(item) => panel.add(
                        rect(x, row, WIDTH, ROW),
                        Look::Item {
                            label: item.label.as_str().into(),
                            detail: item.detail.into(),
                        },
                        item.action,
                    ),
                    None => {
                        let line = rect(x, row + SEPARATOR / 2.0, WIDTH, 1.0);
                        panel.add(line, Look::Line, None);
                    }
                }
            }
            row += size;
        }
    }
}
