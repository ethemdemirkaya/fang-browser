//! The menus of the right mouse button for pages, text fields and downloads. What is under the
//! mouse on a page is told by its process, which can lie. So nothing happens before the person
//! chooses something, and only web addresses are taken.

use super::downloads::Act;
use super::forms::take_fresh;
use super::popup::Item;
use super::{Action, App, Focus};
use crate::page::Reload;
use crate::strings::strings;
use crate::tabs::{is_web, shown_address, typed_address};
use fang_net::Url;
use fang_sandbox::forms::{Input, Key as PageKey};
use fang_sandbox::target::{Field, Target};
use std::time::Instant;

/// Letters of the selected text or an address that a row shows.
const SHOWN: usize = 24;
/// Search engines refuse longer questions.
const MAX_WORDS: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Back,
    Forward,
    SavePage,
    OpenLink,
    OpenPrivate,
    SaveLink,
    CopyLink,
    OpenPicture,
    SavePicture,
    CopyPicture,
    SearchPicture,
    GoTo,
    Search,
    Copy,
    Cut,
    Paste,
    PasteAndGo,
    SelectAll,
    Undo,
    Redo,
}

/// The menu of a page.
#[derive(Default)]
pub struct Context {
    /// Number of the last question to a page.
    number: u32,
    /// When it was asked, and where the menu will be.
    asked: Option<Instant>,
    place: (f32, f32),
    target: Target,
}

fn web(address: Option<&String>) -> Option<Url> {
    Url::parse(address?).ok().filter(is_web)
}

/// A short form on one line. Signs that cannot be seen or that turn the text around could make
/// a row look like another one.
fn short(text: &str) -> String {
    let words: Vec<_> = text.split_whitespace().collect();
    let hidden = |c: &char| {
        c.is_control()
            || matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}')
            || matches!(c, '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    let text = words.join(" ");
    let mut letters = text.chars().filter(|c| !hidden(c));
    let mut short: String = letters.by_ref().take(SHOWN).collect();
    if letters.next().is_some() {
        short.truncate(short.trim_end().len());
        short.push('…');
    }
    short
}

fn row(label: impl Into<String>, detail: &'static str, choice: Choice) -> Option<Item> {
    Some(Item::new(label, detail, Action::Context(choice)))
}

/// Rows in groups, with lines between them.
fn grouped(groups: Vec<Vec<Option<Item>>>) -> Vec<Option<Item>> {
    let mut items = Vec::new();
    for group in groups.into_iter().filter(|group| !group.is_empty()) {
        if !items.is_empty() {
            items.push(None);
        }
        items.extend(group);
    }
    items
}

impl App {
    /// Asks the page what is under the mouse. The menu opens with the answer.
    pub fn ask_for_menu(&mut self) {
        let (x, y) = self.page_mouse();
        self.context.place = self.mouse;
        self.context.target = Target::default();
        let loaded = self.tabs.current_mut().loaded.as_mut();
        let Some(loaded) = loaded.filter(|loaded| loaded.problem.is_none()) else {
            return self.open_page_menu();
        };
        self.context.number = self.context.number.wrapping_add(1);
        self.context.asked = Some(Instant::now());
        let number = self.context.number;
        loaded.input(Input::Menu { number, x, y });
        self.show_page(super::input::LINK_TIME);
    }

    /// The person did something else in the meantime.
    pub fn forget_menu(&mut self) {
        self.context.asked = None;
    }

    pub fn menu_answered(&mut self, number: u32, target: Target) {
        if number == self.context.number && take_fresh(&mut self.context.asked) {
            self.context.target = target;
            self.open_page_menu();
        }
    }

    fn open_page_menu(&mut self) {
        let text = strings();
        let target = &self.context.target;
        let tab = self.tabs.current();
        let mut groups = Vec::new();
        let link = web(target.link.as_ref());
        let picture = web(target.picture.as_ref());
        if link.is_some() {
            let mut group = vec![row(text.open_link_in_tab, "", Choice::OpenLink)];
            if !self.private {
                group.push(row(text.open_link_private, "", Choice::OpenPrivate));
            }
            groups.push(group);
            groups.push(vec![
                row(text.save_link, "", Choice::SaveLink),
                row(text.copy_link, "", Choice::CopyLink),
            ]);
        }
        if let Some(picture) = &picture {
            groups.push(vec![
                row(text.open_picture, "", Choice::OpenPicture),
                row(text.save_picture, "", Choice::SavePicture),
                row(text.copy_picture_address, "", Choice::CopyPicture),
            ]);
            let engine = self.engines.default_engine();
            if engine.search_picture(picture.as_str()).is_some() {
                let label = text.search_picture.replace("{}", &engine.name);
                groups.push(vec![row(label, "", Choice::SearchPicture)]);
            }
        }
        let selected = target.selected.0.trim();
        if let Some(field) = target.field {
            groups.extend(field_groups(field));
        } else if !selected.is_empty() {
            let mut group = vec![row(text.copy, "Ctrl+C", Choice::Copy)];
            match typed_address(selected).filter(is_web) {
                Some(url) => {
                    let label = text.go_to.replace("{}", &short(shown_address(&url)));
                    group.push(row(label, "", Choice::GoTo));
                }
                None => {
                    let name = &self.engines.default_engine().name;
                    let label = text.search_selection.replacen("{}", name, 1);
                    let label = label.replacen("{}", &short(selected), 1);
                    group.push(row(label, "", Choice::Search));
                }
            }
            groups.push(group);
        }
        if groups.is_empty() {
            let mut group = Vec::new();
            if tab.can_travel(false) {
                group.push(row(text.back, "Alt+←", Choice::Back));
            }
            if tab.can_travel(true) {
                group.push(row(text.forward, "Alt+→", Choice::Forward));
            }
            if tab.url().is_some() {
                let reload = Action::ReloadTab(self.tabs.active(), Reload::Page);
                group.push(Some(Item::new(text.reload, "Ctrl+R", reload)));
            }
            groups.push(group);
            if self.page_to_save().is_some() {
                groups.push(vec![row(text.save_page, "", Choice::SavePage)]);
            }
            if tab.has_page() {
                groups.push(vec![row(text.select_all, "Ctrl+A", Choice::SelectAll)]);
            }
        }
        let items = grouped(groups);
        if !items.is_empty() {
            self.open_popup(self.context.place, items);
        }
    }

    /// The menu of a text field of the browser itself. It gets the focus first.
    pub fn open_field_menu(&mut self, focus: Focus) {
        if self.focus != focus {
            self.click_field(focus, false);
            self.drag = super::input::Drag::None;
            if focus == Focus::Address {
                self.address.select_all();
            }
        }
        self.reset_omnibox();
        let opens = self.is_typing();
        let Some(field) = self.field() else { return };
        let mut groups = field_groups(Field {
            editable: true,
            filled: !field.text().is_empty(),
            selected: !field.selected().is_empty(),
            secret: field.is_secret(),
        });
        // These fields do not remember what they were.
        groups.remove(0);
        if opens {
            groups[0].push(row(strings().paste_and_go, "", Choice::PasteAndGo));
        }
        self.show_popup(self.mouse, grouped(groups));
    }

    pub fn open_download_menu(&mut self, id: u64) {
        let text = strings();
        let item = |label: &str, act| Some(Item::new(label, "", Action::Download(id, act)));
        let mut groups = Vec::new();
        if self.is_saved(id) {
            groups.push(vec![
                item(text.open, Act::Open),
                item(text.show_in_folder, Act::Show),
            ]);
        }
        groups.push(vec![item(text.copy_link, Act::CopyLink)]);
        groups.push(vec![item(text.remove_from_list, Act::Remove)]);
        self.open_popup(self.mouse, grouped(groups));
    }

    pub fn open_site_menu(&mut self, index: usize) {
        let text = strings();
        let items = vec![
            Some(Item::new(text.open, "", Action::OpenSite(index))),
            Some(Item::new(
                text.open_in_tab,
                "",
                Action::OpenSiteInTab(index),
            )),
            None,
            Some(Item::new(text.remove, "", Action::HideSite(index))),
        ];
        self.open_popup(self.mouse, items);
    }

    /// The address of the page and the name of its file. Not for answers to forms, which would
    /// have to be sent again, and not with a password in the address.
    fn page_to_save(&self) -> Option<(Url, Option<String>)> {
        let tab = self.tabs.current();
        let loaded = tab.loaded.as_ref()?;
        let own = web(self.context.target.picture.as_ref()) == Some(loaded.url.clone());
        let can = tab.has_page() && !loaded.posted && !tab.is_secret() && !own;
        let title = loaded.title.trim();
        let name = (!title.is_empty()).then(|| format!("{title}.html"));
        (can && is_web(&loaded.url)).then(|| (loaded.url.clone(), name))
    }

    /// Opens an address in a new tab and shows it. It does not learn about this page.
    fn open_beside(&mut self, url: Url) {
        let index = self.tabs.open(Some(url), false);
        self.load(index, Some(false), Reload::Nothing);
        self.shown_tab_changed();
        self.changed();
    }

    pub fn choose_in_menu(&mut self, choice: Choice) {
        if self.focus != Focus::Page {
            return self.choose_in_field(choice);
        }
        let target = std::mem::take(&mut self.context.target);
        let link = web(target.link.as_ref());
        let picture = web(target.picture.as_ref());
        let page = self.tabs.current().loaded.as_ref();
        let page = page.map(|loaded| loaded.url.clone());
        match choice {
            Choice::Back => self.travel(false),
            Choice::Forward => self.travel(true),
            Choice::SavePage => {
                if let Some((url, name)) = self.page_to_save() {
                    self.save_link(url, name, false, true);
                }
            }
            Choice::OpenLink => {
                if let Some(url) = link {
                    self.open(url, page, true);
                }
            }
            Choice::OpenPrivate => {
                if link.is_some() {
                    self.open_private(link);
                }
            }
            Choice::SaveLink => {
                if let Some(url) = link {
                    self.save_link(url, target.save, false, true);
                }
            }
            Choice::CopyLink | Choice::CopyPicture => {
                let copied = [link, picture];
                let index = usize::from(choice == Choice::CopyPicture);
                if let Some(url) = &copied[index] {
                    self.copy_text(url.as_str());
                }
            }
            Choice::OpenPicture => {
                if let Some(url) = picture {
                    self.open(url, page, true);
                }
            }
            Choice::SavePicture => {
                if let Some(url) = picture {
                    self.save_link(url, None, true, true);
                }
            }
            Choice::SearchPicture => {
                let engine = self.engines.default_engine();
                let search = picture.and_then(|url| engine.search_picture(url.as_str()));
                if let Some(url) = search.and_then(|url| Url::parse(&url).ok()) {
                    self.open_beside(url);
                }
            }
            Choice::GoTo => {
                if let Some(url) = typed_address(&target.selected.0).filter(is_web) {
                    self.open_beside(url);
                }
            }
            Choice::Search => {
                let words: Vec<_> = target.selected.0.split_whitespace().collect();
                let words: String = words.join(" ").chars().take(MAX_WORDS).collect();
                let url = self.engines.default_engine().search(&words);
                if let Ok(url) = Url::parse(&url) {
                    self.open_beside(url);
                }
            }
            Choice::Copy => self.edit_page(PageKey::Copy),
            Choice::Cut => self.edit_page(PageKey::Cut),
            Choice::SelectAll => self.edit_page(PageKey::SelectAll),
            Choice::Undo => self.edit_page(PageKey::Undo),
            Choice::Redo => self.edit_page(PageKey::Redo),
            Choice::Paste => self.paste_into_page(),
            Choice::PasteAndGo => {}
        }
    }

    fn choose_in_field(&mut self, choice: Choice) {
        let letter = match choice {
            Choice::Cut => "x",
            Choice::Copy => "c",
            Choice::Paste => "v",
            Choice::SelectAll => "a",
            Choice::PasteAndGo => {
                let Some(text) = self.paste_text() else {
                    return;
                };
                if let Some(url) = self.typed(&text) {
                    self.go(url, None, true);
                }
                return;
            }
            _ => return,
        };
        if self.clipboard(letter) {
            self.edited(false);
        }
        self.redraw();
    }

    #[cfg(test)]
    pub fn menu_number(&self) -> u32 {
        self.context.number
    }
}

/// What can be done with a text field. The first group is for its earlier texts.
fn field_groups(field: Field) -> Vec<Vec<Option<Item>>> {
    let text = strings();
    let mut earlier = Vec::new();
    let mut group = Vec::new();
    if field.editable {
        earlier.push(row(text.undo, "Ctrl+Z", Choice::Undo));
        earlier.push(row(text.redo, "Ctrl+Y", Choice::Redo));
    }
    // A password stays in its field.
    if field.selected && !field.secret {
        if field.editable {
            group.push(row(text.cut, "Ctrl+X", Choice::Cut));
        }
        group.push(row(text.copy, "Ctrl+C", Choice::Copy));
    }
    if field.editable {
        group.push(row(text.paste, "Ctrl+V", Choice::Paste));
    }
    let mut all = Vec::new();
    if field.filled {
        all.push(row(text.select_all, "Ctrl+A", Choice::SelectAll));
    }
    vec![earlier, group, all]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortens_what_a_page_says() {
        assert_eq!(short(" a \n b\t"), "a b");
        assert_eq!(
            short("abcdefghijklmnopqrstuvwxyz"),
            "abcdefghijklmnopqrstuvwx…"
        );
        assert_eq!(short("a\u{202e}b\u{200b}c\u{7}"), "abc");
        assert_eq!(short("exe\u{ad}"), "exe");
    }
}
