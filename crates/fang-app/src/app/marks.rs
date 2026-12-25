//! Bookmarks: the button, the bubble that edits one, and the page that shows all.

use super::view::{Panel, mark_title, rect};
use super::{Action, App, Focus, Inner, Overlay};
use crate::profile::erased;
use crate::strings::strings;
use crate::tabs::is_web;
use fang_store::{Bookmark, Folder, OTHER, TOOLBAR, now};
use fang_ui::{Button, Hit, Look, TextField, Type, icons};

const WIDTH: f32 = 340.0;
const LINE: f32 = 40.0;
const LABEL: f32 = 70.0;
const CHOICE: f32 = 28.0;
/// Folders that are visible at once while choosing one.
const CHOICES: usize = 7;
const HEADER: f32 = 116.0;
const ROW: f32 = 38.0;
const MAX_FOUND: u32 = 500;
/// More than any bookmark file; it only keeps a wrong file from filling the memory.
const MAX_IMPORT: u64 = 64 << 20;

/// The bubble that changes a bookmark or folder.
pub struct Editor {
    id: i64,
    title: &'static str,
    name: TextField,
    /// Only shown when the bookmark is not the page that is open.
    link: Option<TextField>,
    /// The address as it was.
    url: Option<String>,
    folder: i64,
    moved: bool,
    folders: Vec<Folder>,
    /// The first folder in the open list of folders.
    choosing: Option<usize>,
}

#[derive(Default)]
pub struct MarksPage {
    search: TextField,
    /// 0 for the two top folders.
    folder: i64,
    /// The folders that lead here, from the top.
    path: Vec<(i64, String)>,
    marks: Vec<Bookmark>,
    ready: bool,
}

impl MarksPage {
    pub fn height(&self) -> f32 {
        HEADER + self.marks.len() as f32 * ROW + 24.0
    }
}

fn folder_name(id: i64, title: &str) -> &str {
    match id {
        TOOLBAR => strings().bar_folder,
        OTHER => strings().other_folder,
        _ => title,
    }
}

impl App {
    /// The bookmark of the page that is shown.
    pub fn current_mark(&self) -> Option<i64> {
        let (url, mark) = &self.marked;
        mark.filter(|_| url.as_ref() == self.tabs.current().url())
    }

    /// Looks up whether the page is a bookmark, if that is not known yet.
    pub fn find_mark(&mut self) {
        let url = self.tabs.current().url().filter(|url| is_web(url));
        if url.is_none() || url == self.marked.0.as_ref() {
            return;
        }
        let Some(url) = url.cloned() else {
            return;
        };
        self.marked = (Some(url.clone()), None);
        self.worker.ask_kept(
            {
                let url = url.clone();
                move |store| store.find_bookmark(url.as_str())
            },
            |app, mark| {
                // By now another page may be asked for.
                if app.marked.0 == Some(url) {
                    app.marked.1 = mark;
                }
            },
        );
    }

    /// Reads everything again that shows bookmarks.
    pub fn marks_changed(&mut self) {
        self.marked = (None, None);
        self.find_mark();
        self.worker.ask_kept(
            |store| {
                Ok((
                    store.bookmarks(TOOLBAR)?,
                    store.bookmarks(OTHER)?.is_empty(),
                ))
            },
            |app, (bar, no_other)| {
                app.bar = bar;
                app.has_other = !no_other;
                app.want_bar_icons();
            },
        );
        if matches!(self.inner, Some(Inner::Bookmarks(_))) {
            self.read_marks();
        }
    }

    /// Opens a bookmark. The database knows its address, so that nothing else has to.
    pub fn open_mark(&mut self, id: i64, new_tab: bool) {
        self.worker.ask_kept(
            move |store| store.bookmark(id),
            move |app, found| {
                if let Some(url) = found.and_then(|(mark, _)| mark.url) {
                    app.open_saved(&url, new_tab);
                }
            },
        );
    }

    /// Adds the page that is shown, or edits its bookmark.
    pub fn bookmark_page(&mut self) {
        let tab = self.tabs.current();
        let Some(url) = tab.url().filter(|url| is_web(url)) else {
            return;
        };
        let (url, title) = (url.to_string(), tab.title().unwrap_or_default().to_owned());
        self.worker.ask_kept(
            move |store| {
                let old = store.find_bookmark(&url)?;
                let id = match old {
                    Some(id) => id,
                    None => store.add_bookmark(TOOLBAR, &title, Some(&url), now())?,
                };
                Ok((store.bookmark(id)?, store.folders()?, old.is_none()))
            },
            |app, (found, folders, new)| {
                app.edit_found(found, folders, new, false);
                app.marks_changed();
            },
        );
    }

    pub fn edit_mark(&mut self, id: i64) {
        self.worker.ask_kept(
            move |store| Ok((store.bookmark(id)?, store.folders()?)),
            |app, (found, folders)| app.edit_found(found, folders, false, true),
        );
    }

    fn edit_found(
        &mut self,
        found: Option<(Bookmark, i64)>,
        mut folders: Vec<Folder>,
        new: bool,
        with_link: bool,
    ) {
        let Some((mark, folder)) = found else {
            return;
        };
        let text = strings();
        let mut name = TextField::default();
        name.set(&mark.title);
        name.select_all();
        let link = mark.url.as_ref().filter(|_| with_link).map(|url| {
            let mut link = TextField::default();
            link.set(url);
            link
        });
        if let Some(own) = folders.iter().position(|folder| folder.id == mark.id) {
            // A folder cannot move into itself.
            let depth = folders[own].depth;
            let inside = folders[own + 1..].iter();
            let inside = inside.take_while(|folder| folder.depth > depth).count();
            folders.drain(own..=own + inside);
        }
        self.overlay = Overlay::Editor(Editor {
            id: mark.id,
            title: match &mark.url {
                _ if new => text.bookmark_added,
                Some(_) => text.edit_bookmark,
                None => text.edit_folder,
            },
            name,
            link,
            url: mark.url,
            folder,
            moved: false,
            folders,
            choosing: None,
        });
        self.focus = Focus::Name;
    }

    pub fn editor_field(&mut self) -> Option<&mut TextField> {
        let editor = match &mut self.overlay {
            Overlay::Editor(editor) => editor,
            Overlay::Engine(dialog) => return Some(dialog.field(self.focus)),
            Overlay::Filter(dialog) => return Some(&mut dialog.field),
            Overlay::Awake(dialog) => return Some(&mut dialog.site),
            Overlay::Password(dialog) => return Some(dialog.field(self.focus)),
            Overlay::Login => return Some(&mut self.logins.offer.as_mut()?.user),
            _ => return None,
        };
        match self.focus {
            Focus::Link => editor.link.as_mut(),
            _ => Some(&mut editor.name),
        }
    }

    /// Goes to the other field of the bubble. Returns whether there is one.
    pub fn next_field(&mut self) -> bool {
        self.focus = match (&self.overlay, self.focus) {
            (Overlay::Editor(editor), Focus::Name) if editor.link.is_some() => Focus::Link,
            (Overlay::Password(dialog), focus) => dialog.next(focus),
            (Overlay::Engine(_), Focus::Name) => Focus::Keyword,
            (Overlay::Engine(_), Focus::Keyword) => Focus::Link,
            (
                Overlay::Editor(_) | Overlay::Engine(_) | Overlay::Awake(_) | Overlay::Filter(_),
                _,
            ) => Focus::Name,
            _ => return false,
        };
        if let Some(field) = self.editor_field() {
            field.select_all();
        }
        self.redraw();
        true
    }

    pub fn choose_folder(&mut self) {
        if let Overlay::Editor(editor) = &mut self.overlay {
            editor.choosing = match editor.choosing {
                Some(_) => None,
                None => {
                    let mut folders = editor.folders.iter();
                    let at = folders.position(|folder| folder.id == editor.folder);
                    let last = editor.folders.len().saturating_sub(CHOICES);
                    Some(at.unwrap_or(0).saturating_sub(CHOICES / 2).min(last))
                }
            };
        }
    }

    pub fn move_to_folder(&mut self, folder: i64) {
        if let Overlay::Editor(editor) = &mut self.overlay {
            editor.moved |= editor.folder != folder;
            editor.folder = folder;
            editor.choosing = None;
        }
    }

    /// Turns the wheel over the list of folders. Returns whether a bubble is open.
    pub fn scroll_folders(&mut self, steps: f32) -> bool {
        let Overlay::Editor(editor) = &mut self.overlay else {
            return false;
        };
        if let Some(first) = &mut editor.choosing {
            let last = editor.folders.len().saturating_sub(CHOICES);
            *first = if steps > 0.0 {
                (*first + 1).min(last)
            } else {
                first.saturating_sub(1)
            };
            self.redraw();
        }
        true
    }

    /// Closes the bubble and keeps the changes.
    pub fn save_mark(&mut self) {
        let Overlay::Editor(editor) = std::mem::replace(&mut self.overlay, Overlay::None) else {
            return;
        };
        self.focus = Focus::Page;
        let url = editor.url.map(|old| {
            // An address that cannot be opened is not taken.
            let typed = editor.link.and_then(|link| {
                let url = crate::instance::web_address(link.text().trim())?;
                Some(String::from(url))
            });
            typed.unwrap_or(old)
        });
        let title = editor.name.text().trim().to_owned();
        self.worker.ask_kept(
            move |store| {
                // It may be gone, for example after a click on "delete" elsewhere.
                if store.bookmark(editor.id)?.is_some() {
                    store.edit_bookmark(editor.id, &title, url.as_deref())?;
                    if editor.moved {
                        store.move_bookmark(editor.id, editor.folder, usize::MAX)?;
                    }
                }
                Ok(())
            },
            |app, ()| app.marks_changed(),
        );
        self.redraw();
    }

    pub fn delete_mark(&mut self, id: i64) {
        if matches!(self.overlay, Overlay::Editor(_)) {
            self.close_overlay();
        }
        self.worker.ask_kept(
            move |store| Ok(store.bookmarks(id)?.len()),
            move |app, count| {
                if count > 0 {
                    app.overlay = Overlay::DeleteFolder(id, count);
                    app.focus = Focus::Page;
                } else {
                    app.delete_mark_now(id);
                }
            },
        );
    }

    /// Without asking, even if it is a folder with something in it.
    pub fn delete_mark_now(&mut self, id: i64) {
        self.worker.ask_kept(
            move |store| erased(store.remove_bookmark(id)),
            |app, erased| {
                app.warn_unless(erased);
                app.marks_changed();
            },
        );
    }

    /// Says so if deleted data is not gone from the disk yet.
    pub fn warn_unless(&mut self, erased: bool) {
        if !erased {
            self.trouble(&crate::profile::Trouble::NotErased);
        }
    }

    pub fn move_mark(&mut self, id: i64, up: bool) {
        self.worker.ask_kept(
            move |store| {
                let Some((_, folder)) = store.bookmark(id)? else {
                    return Ok(());
                };
                let order = store.bookmarks(folder)?;
                let at = order.iter().position(|mark| mark.id == id).unwrap_or(0);
                let to = if up { at.saturating_sub(1) } else { at + 1 };
                store.move_bookmark(id, folder, to)
            },
            |app, ()| app.marks_changed(),
        );
    }

    pub fn editor_panel<'a>(&'a self, editor: &'a Editor, panel: &mut Panel<'a>) {
        let text = strings();
        let rows = if editor.link.is_some() { 3.0 } else { 2.0 };
        let shown = editor.folders.len().min(CHOICES);
        let list = match editor.choosing {
            Some(_) => shown as f32 * CHOICE + 8.0,
            None => 0.0,
        };
        let height = 48.0 + rows * LINE + list + 52.0;
        let width = WIDTH.min(self.size.0 - 16.0);
        let (x, y) = if editor.link.is_some() || editor.url.is_none() {
            let x = (self.size.0 - width) / 2.0;
            (x, ((self.size.1 - height) / 3.0).max(8.0))
        } else {
            let (x, y) = self.menu_place(Hit::Bookmark);
            (x.min(self.size.0 - width - 8.0), y)
        };
        panel.add(rect(x, y, width, height), Look::Box, None);
        let (left, inside) = (x + 16.0, width - 32.0);
        panel.text(
            rect(left, y + 8.0, inside, 32.0),
            editor.title,
            Type::Heading,
        );
        let (field, room) = (left + LABEL, inside - LABEL);
        let mut line = y + 48.0;
        panel.dim(rect(left, line, LABEL, 32.0), text.name);
        let area = rect(field, line, room, 32.0);
        panel.field(area, &editor.name, "", Focus::Name, self.focus);
        line += LINE;
        if let Some(link) = &editor.link {
            panel.dim(rect(left, line, LABEL, 32.0), text.address);
            let area = rect(field, line, room, 32.0);
            panel.field(area, link, "", Focus::Link, self.focus);
            line += LINE;
        }
        panel.dim(rect(left, line, LABEL, 32.0), text.folder);
        let mut folders = editor.folders.iter();
        let folder = folders.find(|folder| folder.id == editor.folder);
        let name = folder.map_or("", |folder| folder_name(folder.id, &folder.title));
        let area = rect(field, line, room, 32.0);
        panel.button(area, name, Button::Plain, Action::ChooseFolder);
        line += LINE;
        if let Some(first) = editor.choosing {
            for folder in editor.folders.iter().skip(first).take(shown) {
                let indent = folder.depth.min(8) as f32 * 14.0;
                let action = Some(Action::MoveToFolder(folder.id));
                panel.add(rect(left, line, inside, CHOICE), Look::Row, action);
                let area = rect(left + 10.0 + indent, line, inside - 20.0 - indent, CHOICE);
                let name = folder_name(folder.id, &folder.title);
                let kind = if folder.id == editor.folder {
                    Type::Heading
                } else {
                    Type::Normal
                };
                panel.text(area, name, kind);
                line += CHOICE;
            }
        }
        let bottom = y + height - 46.0;
        let width = self.button_width(text.remove);
        let area = rect(left, bottom, width, 32.0);
        let remove = Action::DeleteMark(editor.id);
        panel.button(area, text.remove, Button::Plain, remove);
        let width = self.button_width(text.done);
        let area = rect(left + inside - width, bottom, width, 32.0);
        panel.button(area, text.done, Button::Primary, Action::SaveMark);
    }

    // The page with all bookmarks.

    /// Reads what the page shows.
    pub fn read_marks(&mut self) {
        let Some(Inner::Bookmarks(page)) = &self.inner else {
            return;
        };
        let (folder, search) = (page.folder, page.search.text().to_owned());
        let wanted = search.clone();
        self.worker.ask_kept(
            move |store| {
                if !search.trim().is_empty() {
                    return Ok((
                        folder,
                        Vec::new(),
                        store.search_bookmarks(&search, MAX_FOUND)?,
                    ));
                }
                // The way to the folder, which may have been deleted.
                let mut path = Vec::new();
                let mut up = folder;
                while up > OTHER {
                    let Some((mark, parent)) = store.bookmark(up)? else {
                        path.clear();
                        break;
                    };
                    path.insert(0, (up, mark.title));
                    up = parent;
                }
                if up == 0 || up > OTHER {
                    let top = |id| Bookmark {
                        id,
                        title: folder_name(id, "").to_owned(),
                        url: None,
                        added: 0,
                    };
                    return Ok((0, path, vec![top(TOOLBAR), top(OTHER)]));
                }
                path.insert(0, (up, folder_name(up, "").to_owned()));
                Ok((folder, path, store.bookmarks(folder)?))
            },
            move |app, (folder, path, marks)| {
                if let Some(Inner::Bookmarks(page)) = &mut app.inner
                    && page.search.text() == wanted
                {
                    page.folder = folder;
                    page.path = path;
                    let urls = marks.iter().filter_map(|mark| mark.url.clone());
                    let urls: Vec<_> = urls.collect();
                    page.marks = marks;
                    page.ready = true;
                    app.want_icons(urls.iter().map(String::as_str));
                    app.scroll_by(0.0);
                }
            },
        );
    }

    pub fn enter_folder(&mut self, folder: i64) {
        if let Some(Inner::Bookmarks(page)) = &mut self.inner {
            page.folder = folder;
            page.search.set("");
            self.tabs.current_mut().scroll = 0.0;
            self.read_marks();
        }
    }

    /// Whether the visible list of bookmarks is a folder, in which they can move.
    pub fn can_order_marks(&self) -> bool {
        matches!(&self.inner, Some(Inner::Bookmarks(page)) if page.search.text().trim().is_empty())
    }

    pub fn add_folder(&mut self) {
        let Some(Inner::Bookmarks(page)) = &self.inner else {
            return;
        };
        let folder = if page.folder == 0 {
            TOOLBAR
        } else {
            page.folder
        };
        self.worker.ask_kept(
            move |store| store.add_bookmark(folder, strings().new_folder, None, now()),
            |app, id| {
                app.marks_changed();
                app.edit_mark(id);
            },
        );
    }

    pub fn marks_panel<'a>(&'a self, page: &'a MarksPage, panel: &mut Panel<'a>) {
        let text = strings();
        let (x, width) = self.column();
        let view = self.viewport().height;
        let scroll = self.tabs.current().scroll;
        let searching = !page.search.text().trim().is_empty();
        for (index, mark) in page.marks.iter().enumerate() {
            let y = HEADER + index as f32 * ROW - scroll;
            if y + ROW < HEADER || y > view {
                continue;
            }
            let action = match mark.url {
                Some(_) => Action::OpenMark(mark.id),
                None => Action::EnterFolder(mark.id),
            };
            panel.add(rect(x, y, width, ROW - 2.0), Look::Row, Some(action));
            let own = mark.id > OTHER;
            let end = x + width - if own { 100.0 } else { 40.0 };
            let title = rect(x + 40.0, y, (width - 148.0) * 0.55, ROW - 2.0);
            match &mark.url {
                Some(url) => {
                    let icon = rect(x + 12.0, y + 10.0, 16.0, 16.0);
                    panel.add(icon, Look::Site(self.site_icon(url)), None);
                    panel.text(title, mark_title(mark), Type::Normal);
                    let left = title.x + title.width + 12.0;
                    panel.dim(rect(left, y, end - left - 8.0, ROW - 2.0), url.as_str());
                }
                None => {
                    let title = rect(x + 12.0, title.y, title.width, title.height);
                    panel.text(title, mark_title(mark), Type::Heading);
                    panel.dim(rect(end - 20.0, y, 20.0, ROW - 2.0), "›");
                }
            }
            if own {
                let area = rect(end, y + 5.0, 62.0, 26.0);
                panel.button(area, text.edit, Button::Plain, Action::EditMark(mark.id));
                let area = rect(end + 68.0, y + 5.0, 26.0, 26.0);
                panel.icon(area, icons::BIN, 0, Action::DeleteMark(mark.id));
            }
        }
        if page.ready && page.marks.is_empty() {
            let note = if searching {
                text.nothing_found
            } else {
                text.empty_folder
            };
            panel.dim(rect(x + 12.0, HEADER, width, ROW), note);
        }

        self.inner_header(text.bookmarks, HEADER - 8.0, panel);
        let mut end = x + width;
        for (label, action) in [
            (text.export, Action::Export),
            (text.import, Action::Import),
            (text.new_folder, Action::AddFolder),
        ] {
            let width = self.button_width(label);
            panel.button(
                rect(end - width, 20.0, width, 32.0),
                label,
                Button::Plain,
                action,
            );
            end -= width + 8.0;
        }
        let field = rect(x, 62.0, width.min(300.0), 32.0);
        panel.field(
            field,
            &page.search,
            text.search_bookmarks,
            Focus::Search,
            self.focus,
        );
        // The way back up.
        let mut left = field.x + field.width + 12.0;
        if !searching && !page.path.is_empty() {
            let all = [(0, text.bookmarks)];
            let path = page.path.iter().map(|(id, title)| (*id, title.as_str()));
            for (id, title) in all.into_iter().chain(path) {
                let label = format!("{title} ›");
                let width = self.button_width(&label).min(x + width - left);
                if width < 40.0 {
                    break;
                }
                let kind = if id == page.folder {
                    Button::Chosen
                } else {
                    Button::Plain
                };
                let area = rect(left, 64.0, width, 28.0);
                panel.button(area, label, kind, Action::EnterFolder(id));
                left += width + 6.0;
            }
        }
    }

    // Files.

    pub fn import(&mut self) {
        self.pick_file(
            (strings().html_file, &["html", "htm"]),
            None,
            |app, path| {
                app.import_from(path);
            },
        );
    }

    /// Adds the bookmarks of an exported file.
    pub fn import_from(&mut self, path: std::path::PathBuf) {
        self.worker.ask_kept(
            move |store| {
                Ok(match read_limited(&path) {
                    Ok(text) => Ok(store.import_bookmarks(&text)?),
                    Err(error) => Err(error.to_string()),
                })
            },
            |app, result| {
                let text = strings();
                app.notify(match result {
                    Ok(count) => text.imported.replace("{}", &count.to_string()),
                    Err(error) => text.not_imported.replace("{}", &error),
                });
                app.marks_changed();
            },
        );
    }

    pub fn export(&mut self) {
        self.pick_file(
            (strings().html_file, &["html", "htm"]),
            Some("bookmarks.html"),
            |app, path| {
                app.export_to(path);
            },
        );
    }

    pub fn export_to(&mut self, path: std::path::PathBuf) {
        self.worker.ask_kept(
            move |store| {
                let html = store.export_bookmarks()?;
                Ok(std::fs::write(path, html).map_err(|error| error.to_string()))
            },
            |app, result| {
                let text = strings();
                app.notify(match result {
                    Ok(()) => text.exported.into(),
                    Err(error) => text.not_exported.replace("{}", &error),
                });
            },
        );
    }

    /// Asks Windows for a file of a kind, or for the place of a new file with the name `save`.
    /// The dialog runs on its own thread.
    pub fn pick_file(
        &self,
        (kind, endings): (&'static str, &'static [&'static str]),
        save: Option<&'static str>,
        then: impl FnOnce(&mut App, std::path::PathBuf) + Send + 'static,
    ) {
        let Some(window) = &self.window else {
            return;
        };
        let dialog = rfd::FileDialog::new()
            .set_parent(window)
            .add_filter(kind, endings);
        let send = self.send.clone();
        std::thread::spawn(move || {
            let path = match save {
                Some(name) => dialog.set_file_name(name).save_file(),
                None => dialog.pick_file(),
            };
            if let Some(path) = path {
                send(super::Event::Answer(Box::new(|app| then(app, path))));
            }
        });
    }

    /// The search field of the browser's own page that is shown.
    pub fn search_field(&mut self) -> Option<&mut TextField> {
        match &mut self.inner {
            Some(Inner::History(page)) => Some(&mut page.search),
            Some(Inner::Bookmarks(page)) => Some(&mut page.search),
            Some(Inner::Downloads(page)) => Some(&mut page.search),
            Some(Inner::Passwords(page)) => Some(&mut page.search),
            Some(Inner::Settings(page)) => Some(&mut page.search),
            Some(Inner::Start(page)) => Some(&mut page.search),
            None => None,
        }
    }

    pub fn search_changed(&mut self) {
        self.tabs.current_mut().scroll = 0.0;
        self.refresh_inner();
    }
}

fn read_limited(path: &std::path::Path) -> std::io::Result<String> {
    if std::fs::metadata(path)?.len() > MAX_IMPORT {
        return Err(std::io::Error::other("> 64 MB"));
    }
    Ok(String::from_utf8_lossy(&std::fs::read(path)?).into_owned())
}
