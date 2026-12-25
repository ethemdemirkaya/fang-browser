//! The page with all saved passwords. The list has no passwords in memory: each one is read
//! only when the person wants to see, copy or change it, after Windows has asked who is there.

use super::logins::{Do, trouble_text, user_name};
use super::view::{Panel, rect};
use super::{Action, App, Focus, Inner, Overlay};
use crate::profile::Settings;
use crate::strings::strings;
use fang_store::{fold, now};
use fang_ui::{Button, Look, TextField, Type, icons};
use fang_vault::{Error, Id, Login, Secret, Site};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

const HEADER: f32 = 116.0;
const ROW: f32 = 54.0;
const NEVER: f32 = 38.0;
/// More than any file with passwords; it only keeps a wrong file from filling the memory.
const MAX_IMPORT: u64 = 64 << 20;
/// Narrower rows have no room for all buttons. The others are in the dialog.
const WIDE: f32 = 620.0;
const FIELD: f32 = 62.0;

#[derive(Default)]
pub struct PasswordsPage {
    pub search: TextField,
    all: Vec<Login>,
    /// The places in `all` that fit the search.
    found: Vec<usize>,
    /// Sites whose passwords are never saved.
    never: Vec<(Id, Site)>,
    /// The only password that can be seen.
    shown: Option<(Id, Secret)>,
    unreadable: usize,
    trouble: Option<Error>,
    ready: bool,
}

impl PasswordsPage {
    pub fn height(&self) -> f32 {
        let never = match self.never.len() {
            0 => 0.0,
            count => (count + 1) as f32 * NEVER + 16.0,
        };
        HEADER + self.found.len() as f32 * ROW + never + 40.0
    }

    fn search(&mut self) {
        let wanted = fold(self.search.text().trim());
        let fits = |login: &Login| {
            fold(&login.user).contains(&wanted) || login.site.to_string().contains(&wanted)
        };
        let all = self.all.iter().enumerate();
        self.found = all
            .filter(|(_, login)| fits(login))
            .map(|(at, _)| at)
            .collect();
    }
}

/// The dialog that changes an account, or adds one.
pub struct LoginDialog {
    /// `None` for a new one.
    id: Option<Id>,
    site: TextField,
    user: TextField,
    password: TextField,
    problem: &'static str,
}

impl LoginDialog {
    pub fn field(&mut self, focus: Focus) -> &mut TextField {
        match focus {
            Focus::Link if self.id.is_none() => &mut self.site,
            Focus::Keyword => &mut self.password,
            _ => &mut self.user,
        }
    }

    pub fn next(&self, focus: Focus) -> Focus {
        match focus {
            Focus::Link => Focus::Name,
            Focus::Name => Focus::Keyword,
            _ if self.id.is_none() => Focus::Link,
            _ => Focus::Name,
        }
    }

    /// The letters can be seen again only after a click.
    pub fn reveal(&mut self) {
        self.password.hide(!self.password.is_hidden());
    }
}

/// What the person has to agree to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Question {
    Delete(Id),
    /// Writes all passwords into a file that everybody can read.
    Export,
    DeleteAll,
}

impl App {
    fn passwords_page(&mut self) -> Option<&mut PasswordsPage> {
        match &mut self.inner {
            Some(Inner::Passwords(page)) => Some(page),
            _ => None,
        }
    }

    pub fn manage_login(&mut self, what: Do) {
        // A private window changes nothing.
        if !self.can_save_logins() && !matches!(what, Do::Show(_) | Do::Copy(_)) {
            return;
        }
        match what {
            Do::Show(id) => self.show_login(id),
            Do::Copy(id) => self.with_secret(id, |app, secret| {
                app.copy_secret(secret.show());
            }),
            Do::Edit(id) => self.edit_login(id),
            Do::Add => {
                self.open_login_dialog(None, "", "", &Secret::default());
                self.focus = Focus::Link;
            }
            Do::Delete(id) => self.ask_about_logins(Question::Delete(id)),
            Do::Export => self.ask_about_logins(Question::Export),
            Do::DeleteAll => self.ask_about_logins(Question::DeleteAll),
            Do::AllowAgain(id) => {
                if let Some(dir) = self.vault() {
                    self.change_vault(dir, move |vault| {
                        vault.remove(id);
                        Ok(())
                    });
                }
            }
            Do::Import => self.pick_file(
                (strings().csv_file, &["csv"]),
                None,
                App::import_logins_from,
            ),
            Do::Reveal => match &mut self.overlay {
                Overlay::Password(dialog) => dialog.reveal(),
                _ => self.reveal_offer(),
            },
            Do::Generate => {
                if let Overlay::Password(dialog) = &mut self.overlay
                    && let Ok(Some(password)) = fang_vault::generate(usize::MAX)
                {
                    dialog.password = TextField::secret(password.show());
                    dialog.password.hide(false);
                }
            }
            _ => {}
        }
    }

    // Reading.

    /// Reads the list, or only searches in it.
    pub fn read_passwords(&mut self) {
        let Some(page) = self.passwords_page() else {
            return;
        };
        if page.ready {
            page.search();
        } else {
            self.logins_changed();
        }
    }

    /// Reads the list again, if it is visible.
    pub fn logins_changed(&mut self) {
        let dir = self.vault();
        if self.passwords_page().is_none() {
            return;
        }
        let Some(dir) = dir else {
            if let Some(page) = self.passwords_page() {
                page.ready = true;
            }
            return;
        };
        self.worker.ask(
            move |_| {
                Ok(fang_vault::read(&dir, |vault| {
                    let never = vault.never().collect::<Vec<_>>();
                    Ok((vault.logins(), never, vault.unreadable()))
                }))
            },
            |app, found| {
                let Some(page) = app.passwords_page() else {
                    return;
                };
                page.ready = true;
                page.trouble = None;
                match found {
                    Ok((all, never, unreadable)) => {
                        (page.all, page.never, page.unreadable) = (all, never, unreadable);
                    }
                    Err(error) => {
                        (page.all, page.never) = (Vec::new(), Vec::new());
                        page.trouble = Some(error);
                    }
                }
                let all = &page.all;
                let is_there = |id| all.iter().any(|login| login.id == id);
                if page.shown.as_ref().is_some_and(|(id, _)| !is_there(*id)) {
                    page.shown = None;
                }
                page.search();
                let sites: Vec<_> = page.all.iter().map(|login| login.site.clone()).collect();
                app.want_icons(sites.iter().map(Site::address));
                app.scroll_by(0.0);
            },
        );
    }

    /// Reads one password, after Windows has asked who is there.
    fn with_secret(&mut self, id: Id, then: impl FnOnce(&mut App, Secret) + Send + 'static) {
        self.verified(strings().verify_password, move |app| {
            let Some(dir) = app.vault() else {
                return;
            };
            app.worker.ask(
                move |_| {
                    let secret = fang_vault::read(&dir, |vault| vault.login_secret(id));
                    Ok(secret.map(|secret| secret.password))
                },
                |app, secret| match secret {
                    Ok(secret) => then(app, secret),
                    Err(error) => app.vault_trouble(&error),
                },
            );
        });
    }

    fn show_login(&mut self, id: Id) {
        let Some(page) = self.passwords_page() else {
            return;
        };
        if page.shown.take_if(|(shown, _)| *shown == id).is_some() {
            return;
        }
        self.with_secret(id, move |app, secret| {
            // The person may have left the page while Windows asked.
            if let Some(page) = app.passwords_page() {
                page.shown = Some((id, secret));
            }
        });
    }

    // Changing.

    fn open_login_dialog(&mut self, id: Option<Id>, site: &str, user: &str, password: &Secret) {
        let (mut address, mut name) = (TextField::default(), TextField::default());
        address.set(site);
        name.set(user);
        self.overlay = Overlay::Password(Box::new(LoginDialog {
            id,
            site: address,
            user: name,
            password: TextField::secret(password.show()),
            problem: "",
        }));
        self.focus = Focus::Name;
    }

    fn edit_login(&mut self, id: Id) {
        self.with_secret(id, move |app, secret| {
            let Some(page) = app.passwords_page() else {
                return;
            };
            if let Some(login) = page.all.iter().find(|login| login.id == id).cloned() {
                let site = login.site.to_string();
                app.open_login_dialog(Some(id), &site, &login.user, &secret);
            }
        });
    }

    /// Saves the account of the dialog, or shows the dialog again if something is wrong.
    pub fn save_login_dialog(&mut self, mut dialog: Box<LoginDialog>) {
        let Some(dir) = self.vault() else { return };
        let text = strings();
        let address = dialog.site.text().trim();
        let site = match address.contains("://") {
            true => Site::parse(address),
            false => Site::parse(&format!("https://{address}")),
        };
        let password = Secret::from(dialog.password.text());
        dialog.problem = match &site {
            None => text.login_no_site,
            Some(_) if password.is_empty() => text.login_no_password,
            Some(_) => "",
        };
        let Some(site) = site.filter(|_| dialog.problem.is_empty()) else {
            self.overlay = Overlay::Password(dialog);
            return;
        };
        let (id, user) = (dialog.id, dialog.user.text().trim().to_owned());
        self.worker.ask(
            move |_| {
                Ok(fang_vault::change(&dir, |vault| match id {
                    Some(id) => vault.edit_login(id, &user, &password, now()),
                    None => vault.new_login(&site, &user, &password, now()).map(|_| ()),
                }))
            },
            move |app, result| match result {
                Err(Error::NotAllowed) => {
                    dialog.problem = strings().login_twin;
                    app.overlay = Overlay::Password(dialog);
                    app.focus = Focus::Name;
                }
                result => {
                    app.focus = Focus::Page;
                    if let Err(error) = result {
                        app.vault_trouble(&error);
                    }
                    if let Some(page) = app.passwords_page() {
                        page.shown = None;
                    }
                    app.logins_changed();
                }
            },
        );
    }

    fn ask_about_logins(&mut self, question: Question) {
        self.overlay = Overlay::AskLogins(question);
        self.focus = Focus::Page;
    }

    /// The person has agreed.
    pub fn answer_about_logins(&mut self, question: Question) {
        let Some(dir) = self.vault() else { return };
        match question {
            Question::Delete(id) => self.change_vault(dir, move |vault| {
                vault.remove(id);
                Ok(())
            }),
            Question::Export => {
                // That somebody looked at one password a moment ago is not enough for all.
                self.trust_nobody();
                self.verified(strings().verify_export, |app| {
                    let kind = (strings().csv_file, &["csv"][..]);
                    app.pick_file(kind, Some("passwords.csv"), App::export_logins_to);
                });
            }
            Question::DeleteAll => self.worker.ask(
                move |_| Ok(fang_vault::erase(&dir)),
                |app, result| {
                    if let Err(error) = result {
                        app.vault_trouble(&error);
                    }
                    app.logins_changed();
                },
            ),
        }
    }

    pub fn question_panel(&self, question: Question, panel: &mut Panel) {
        let text = strings();
        let (title, detail, confirm) = match question {
            Question::Delete(_) => (text.delete_login, text.delete_login_note, text.delete),
            Question::Export => (text.export_logins, text.export_logins_note, text.export),
            Question::DeleteAll => (text.delete_logins, text.delete_logins_note, text.delete),
        };
        self.form_panel(title, detail, confirm, panel);
    }

    // Files.

    pub fn import_logins_from(&mut self, path: PathBuf) {
        let Some(dir) = self.vault() else { return };
        self.worker.ask(
            move |_| Ok(import(&dir, &path)),
            |app, result| {
                let text = strings();
                app.notify(match result {
                    Ok(import) => {
                        let numbers = [import.added, import.same, import.kept, import.skipped];
                        let mut message = text.logins_imported.to_owned();
                        for number in numbers {
                            message = message.replacen("{}", &number.to_string(), 1);
                        }
                        message
                    }
                    Err(error) => text.logins_not_imported.replace("{}", &error),
                });
                app.logins_changed();
            },
        );
    }

    pub fn export_logins_to(&mut self, path: PathBuf) {
        let Some(dir) = self.vault() else { return };
        self.worker.ask(
            move |_| {
                let table = fang_vault::read(&dir, fang_vault::export);
                let table = table.map_err(|error| trouble_text(&error));
                Ok(table.and_then(|table| {
                    std::fs::write(path, table.show()).map_err(|error| error.to_string())
                }))
            },
            |app, result| {
                let text = strings();
                app.notify(match result {
                    Ok(()) => text.logins_exported.into(),
                    Err(error) => text.logins_not_exported.replace("{}", &error),
                });
            },
        );
    }

    // Drawing.

    pub fn passwords_panel<'a>(&'a self, page: &'a PasswordsPage, panel: &mut Panel<'a>) {
        let text = strings();
        let (x, width) = self.column();
        let view = self.viewport().height;
        let scroll = self.tabs.current().scroll;
        let changes = self.can_save_logins();
        for (index, login) in page.found.iter().map(|at| &page.all[*at]).enumerate() {
            let y = HEADER + index as f32 * ROW - scroll;
            if y + ROW >= HEADER && y <= view {
                self.login_row(page, login, rect(x, y, width, ROW - 2.0), changes, panel);
            }
        }
        let mut y = HEADER + page.found.len() as f32 * ROW - scroll;
        let note = match &page.trouble {
            Some(error) => trouble_text(error),
            None if page.unreadable > 0 => {
                let count = page.unreadable.to_string();
                text.logins_unreadable.replace("{}", &count)
            }
            None if !page.ready || !page.found.is_empty() => String::new(),
            None if page.all.is_empty() => text.no_logins.into(),
            None => text.nothing_found.into(),
        };
        if !note.is_empty() {
            panel.dim(rect(x + 12.0, y, width - 12.0, 30.0), note);
            if page.trouble.is_some() && changes {
                let width = self.button_width(text.delete_logins);
                let area = rect(x + 12.0, y + 36.0, width, 32.0);
                let action = Action::Login(Do::DeleteAll);
                panel.button(area, text.delete_logins, Button::Plain, action);
            }
        }
        if !page.never.is_empty() {
            y += 40.0;
            let area = rect(x + 12.0, y, width, NEVER);
            panel.text(area, text.never_saved, Type::Heading);
            for (id, site) in &page.never {
                y += NEVER;
                if y + NEVER < HEADER || y > view {
                    continue;
                }
                let area = rect(x + 12.0, y, width - 56.0, NEVER);
                panel.text(area, site.to_string(), Type::Normal);
                if changes {
                    let area = rect(x + width - 32.0, y + 6.0, 26.0, 26.0);
                    let action = Action::Login(Do::AllowAgain(*id));
                    panel.icon(area, icons::BIN, 0, action);
                }
            }
        }
        self.passwords_header(page, panel);
    }

    fn login_row<'a>(
        &'a self,
        page: &'a PasswordsPage,
        login: &'a Login,
        row: fang_layout::Rect,
        changes: bool,
        panel: &mut Panel<'a>,
    ) {
        let text = strings();
        let (x, y, width) = (row.x, row.y, row.width);
        panel.add(row, Look::Row, None);
        let icon = rect(x + 12.0, y + 18.0, 16.0, 16.0);
        let icon_look = Look::Site(self.site_icon(login.site.address()));
        panel.add(icon, icon_look, None);
        let mut end = x + width - 6.0;
        let shown = page.shown.as_ref().filter(|(id, _)| *id == login.id);
        if changes {
            end -= 26.0;
            let action = Action::Login(Do::Delete(login.id));
            panel.icon(rect(end, y + 13.0, 26.0, 26.0), icons::BIN, 0, action);
            end -= 6.0;
        }
        let mut button = |label: &'static str, width: f32, what| {
            end -= width;
            let area = rect(end, y + 12.0, width, 28.0);
            panel.button(area, label, Button::Plain, Action::Login(what));
            end -= 6.0;
        };
        if changes {
            button(text.edit, self.button_width(text.edit), Do::Edit(login.id));
        }
        if width >= WIDE || !changes {
            button(text.copy, self.button_width(text.copy), Do::Copy(login.id));
            let label = if shown.is_some() {
                text.hide
            } else {
                text.show
            };
            button(label, self.reveal_width(), Do::Show(login.id));
        }
        let (left, room) = (x + 40.0, end - x - 48.0);
        let names = if shown.is_some() { room * 0.5 } else { room };
        let area = rect(left, y + 6.0, names, 22.0);
        panel.text(area, login.site.to_string(), Type::Normal);
        let area = rect(left, y + 27.0, names, 18.0);
        panel.dim(area, user_name(&login.user));
        if let Some((_, secret)) = shown {
            let area = rect(left + names + 8.0, y, room - names - 8.0, ROW - 2.0);
            panel.text(area, secret.show(), Type::Normal);
        }
    }

    fn passwords_header<'a>(&'a self, page: &'a PasswordsPage, panel: &mut Panel<'a>) {
        let text = strings();
        let (x, width) = self.column();
        self.inner_header(text.passwords, HEADER - 8.0, panel);
        let field = rect(x, 62.0, width.min(300.0), 32.0);
        let hint = text.search_passwords;
        panel.field(field, &page.search, hint, Focus::Search, self.focus);
        if !self.can_save_logins() {
            let area = rect(x + 312.0, 62.0, width - 312.0, 32.0);
            if self.private {
                panel.dim(area, text.private_passwords);
            }
            return;
        }
        let mut end = x + width;
        for (label, what) in [
            (text.export, Do::Export),
            (text.import, Do::Import),
            (text.add, Do::Add),
        ] {
            let width = self.button_width(label);
            let area = rect(end - width, 20.0, width, 32.0);
            panel.button(area, label, Button::Plain, Action::Login(what));
            end -= width + 8.0;
        }
        let change = Settings {
            offer_passwords: !self.settings.offer_passwords,
            ..self.settings
        };
        let on = self.settings.offer_passwords;
        let area = rect(x + 316.0, 64.0, width - 316.0, 28.0);
        panel.check(area, text.offer_passwords, on, Action::Set(change));
    }

    pub fn login_panel<'a>(&'a self, dialog: &'a LoginDialog, panel: &mut Panel<'a>) {
        let text = strings();
        let inside = self.dialog_box(460.0, 324.0, panel);
        let (x, y, width) = (inside.x, inside.y, inside.width);
        let title = match dialog.id {
            Some(_) => text.edit_login,
            None => text.add_login,
        };
        panel.text(rect(x, y, width, 28.0), title, Type::Title);
        let top = y + 36.0;
        panel.dim(rect(x, top, width, 18.0), text.site);
        let area = rect(x, top + 20.0, width, 32.0);
        match dialog.id {
            // An account belongs to its site.
            Some(_) => panel.text(area, dialog.site.text(), Type::Normal),
            None => {
                let example = "https://example.com";
                panel.field(area, &dialog.site, example, Focus::Link, self.focus);
            }
        }
        let top = top + FIELD;
        panel.dim(rect(x, top, width, 18.0), text.user_name);
        let area = rect(x, top + 20.0, width, 32.0);
        panel.field(area, &dialog.user, "", Focus::Name, self.focus);
        let top = top + FIELD;
        panel.dim(rect(x, top, width, 18.0), text.password);
        let (reveal, make) = (self.reveal_width(), self.button_width(text.generate));
        let room = width - reveal - make - 16.0;
        let area = rect(x, top + 20.0, room, 32.0);
        panel.field(area, &dialog.password, "", Focus::Keyword, self.focus);
        let area = rect(x + room + 8.0, top + 20.0, reveal, 32.0);
        self.reveal_button(area, dialog.password.is_hidden(), panel);
        let area = rect(x + width - make, top + 20.0, make, 32.0);
        let action = Action::Login(Do::Generate);
        panel.button(area, text.generate, Button::Plain, action);
        if !dialog.problem.is_empty() {
            let area = rect(x, top + 58.0, width, 18.0);
            panel.text(area, dialog.problem, Type::Small);
        }
        self.dialog_buttons(inside, text.save, panel);
    }
}

/// Reads a file from another browser. Its text is only in memory for a moment, but the file
/// itself stays, and the person is told so.
fn import(dir: &Path, path: &Path) -> Result<fang_vault::Import, String> {
    let read = || -> std::io::Result<Vec<u8>> {
        if std::fs::metadata(path)?.len() > MAX_IMPORT {
            return Err(std::io::Error::other("> 64 MB"));
        }
        std::fs::read(path)
    };
    let bytes = Zeroizing::new(read().map_err(|error| error.to_string())?);
    let wrong = || strings().not_a_login_file.to_owned();
    let text = std::str::from_utf8(&bytes).map_err(|_| wrong())?;
    let rows = fang_vault::parse(text).map_err(|_| wrong())?;
    let import = fang_vault::change(dir, |vault| fang_vault::import(vault, &rows, now()));
    import.map_err(|error| trouble_text(&error))
}
