//! Passwords while browsing: offers to save the one that was just sent, and fills in the one
//! that the person chooses.
//!
//! The page process is hostile. It may say that a login form has the focus and what was sent,
//! but which site this is about always comes from the address that this process has loaded. A
//! page gets a password only after a click on an account in our own menu, and [`fang_vault`]
//! checks once more that the account belongs to that site.

use super::input::Over;
use super::view::{Panel, rect};
use super::{Action, App, Event, Focus, Overlay};
use crate::place::Place;
use crate::strings::strings;
use fang_net::Url;
use fang_sandbox::forms::{Fill, Login as Sent, LoginField, MAX_LOGIN, Private, Wants};
use fang_store::now;
use fang_ui::{Button, Hit, KEY, Look, TextField, Type};
use fang_vault::{Error, Fitting, Id, Judgement, Login, Secret, Site};
use std::time::{Duration, Instant};
use winit::keyboard::{Key, NamedKey};

/// How long after a click a page may say that a login form has the focus.
const GRANT: Duration = Duration::from_secs(5);
/// The menu of accounts takes no click before the person can have seen it.
const SETTLE: Duration = Duration::from_millis(400);
/// A password that nobody wants to save is forgotten after this time.
const OFFER_TIME: Duration = Duration::from_secs(3 * 60);
/// After the person has proved who they are, Windows does not ask again for this time.
const TRUST: Duration = Duration::from_secs(60);

const MENU: f32 = 280.0;
const MENU_ROW: f32 = 44.0;
/// More accounts for one site are on the page with all passwords.
const MAX_ROWS: usize = 6;
const BUBBLE: f32 = 340.0;

/// Everything that can be done with passwords. An account is only named by its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    /// Fills in an account. `true`: it is from another part of the same domain.
    Use(Id, bool),
    /// Shows the accounts of other parts of the domain.
    Others,
    /// Fills in the password that was made up.
    Suggest,
    Save,
    Never,
    NotNow,
    /// Shows or hides the letters of a password field.
    Reveal,
    // On the page with all passwords.
    Show(Id),
    Copy(Id),
    Edit(Id),
    Delete(Id),
    Add,
    /// Makes up a password for the open dialog.
    Generate,
    AllowAgain(Id),
    Import,
    Export,
    DeleteAll,
}

/// The menu under a field.
pub struct Accounts {
    page: u64,
    site: Site,
    field: LoginField,
    fitting: Fitting,
    /// The accounts of other parts of the domain are shown.
    others: bool,
    suggestion: Option<Secret>,
    opened: Instant,
}

/// A password that was sent and is not saved yet.
pub struct Offer {
    /// The tab it was sent from.
    tab: u64,
    site: Site,
    pub user: TextField,
    password: TextField,
    /// The account that has another password until now.
    saved: Option<Login>,
    since: Instant,
}

/// What the window knows about passwords. Except for an offer, no secret stays here.
#[derive(Default)]
pub struct Logins {
    /// When the person last clicked into the page, and where in the window.
    clicked: Option<(Instant, (f32, f32))>,
    pub offer: Option<Offer>,
    trusted: Option<Instant>,
    /// The dialog of Windows is open.
    asking: bool,
}

impl App {
    /// The folder with the vault. `None` if nothing can be saved.
    pub fn vault(&self) -> Option<std::path::PathBuf> {
        self.dir.clone()
    }

    /// Whether passwords can be saved. A private window only fills them in.
    pub fn can_save_logins(&self) -> bool {
        !self.private && self.dir.is_some()
    }

    pub fn do_login(&mut self, what: Do) {
        match what {
            Do::Use(id, related) => self.use_account(id, related),
            Do::Others => {
                if let Overlay::Accounts(menu) = &mut self.overlay {
                    menu.others = true;
                    // The second half of a double click must not choose one of them.
                    menu.opened = Instant::now();
                }
            }
            Do::Suggest => self.use_suggestion(),
            Do::Save => self.save_offer(),
            Do::Never => self.never_save(),
            Do::NotNow => self.forget_offer(),
            _ => self.manage_login(what),
        }
    }

    // Filling in.

    /// The person clicked into the page, and may be about to log in.
    pub fn login_clicked(&mut self) {
        self.logins.clicked = Some((Instant::now(), self.mouse));
    }

    /// Opens the menu if the click has put the focus into a login form.
    pub fn follow_login(&mut self) {
        let Some((at, mouse)) = self.logins.clicked else {
            return;
        };
        let loaded = self.tabs.current().loaded.as_ref();
        if loaded.is_some_and(|loaded| loaded.is_input_open()) && at.elapsed() < GRANT {
            // The page has not seen the click yet.
            return;
        }
        self.logins.clicked = None;
        let Some(field) = loaded.and_then(|loaded| loaded.status.login) else {
            return;
        };
        // A page can say that the field is anywhere, but the menu only opens at the click.
        if at.elapsed() < GRANT && self.field_area(&field).contains(mouse.0, mouse.1) {
            self.find_accounts(field);
        }
    }

    /// An arrow key in a login form opens the menu. Returns whether there is such a form.
    pub fn login_key(&mut self) -> bool {
        let Some(loaded) = &self.tabs.current().loaded else {
            return false;
        };
        let status = loaded.status;
        let field = status
            .login
            .filter(|_| status.wants == Wants::Text && !status.open);
        if let Some(field) = field {
            self.find_accounts(field);
        }
        field.is_some()
    }

    /// Where the page says that the field is, in the window.
    fn field_area(&self, field: &LoginField) -> fang_layout::Rect {
        let zoom = self.zoom();
        let [x, y, width, height] = field.area.map(|side| side * zoom);
        rect(x, y + self.top(), width, height)
    }

    fn page_site(&self) -> Option<(u64, Site)> {
        let tab = self.tabs.current();
        let loaded = tab.loaded.as_ref()?;
        let site = Site::of(&loaded.url).filter(|_| loaded.problem.is_none())?;
        Some((tab.shown?, site))
    }

    fn find_accounts(&mut self, field: LoginField) {
        let (Some(dir), Some((page, site))) = (self.vault(), self.page_site()) else {
            return;
        };
        if !matches!(self.overlay, Overlay::None) || self.focus != Focus::Page {
            return;
        }
        let asked = site.clone();
        self.worker.ask(
            move |_| Ok(fang_vault::read(&dir, |vault| Ok(vault.fitting(&asked)))),
            // What is wrong with the vault is told on the page with the passwords.
            move |app, found| app.open_accounts(page, site, field, found.unwrap_or_default()),
        );
    }

    fn open_accounts(&mut self, page: u64, site: Site, field: LoginField, mut fitting: Fitting) {
        let same = self.page_site() == Some((page, site.clone()));
        if !same || !matches!(self.overlay, Overlay::None) || self.focus != Focus::Page {
            return;
        }
        // A private window would forget it, and then nobody knows it any more.
        let suggests = field.new && self.can_save_logins();
        let suggestion = suggests.then(|| fang_vault::generate(field.longest as usize));
        let suggestion = suggestion.and_then(Result::ok).flatten();
        if field.new {
            fitting = Fitting::default();
        }
        if suggestion.is_none() && fitting == Fitting::default() {
            return;
        }
        self.overlay = Overlay::Accounts(Box::new(Accounts {
            page,
            site,
            field,
            fitting,
            others: false,
            suggestion,
            opened: Instant::now(),
        }));
        // A mouse that only rests there has not chosen anything.
        self.over = Over::Nothing;
        self.redraw();
    }

    /// Whether the menu opened only just now, so that a click may have been meant for the page.
    pub fn is_menu_new(&self) -> bool {
        matches!(&self.overlay, Overlay::Accounts(menu) if menu.opened.elapsed() < SETTLE)
    }

    #[cfg(test)]
    pub fn settle_accounts(&mut self, settled: bool) {
        if let Overlay::Accounts(menu) = &mut self.overlay {
            // A busy computer must not make it settle too early.
            menu.opened = match settled {
                true => Instant::now() - SETTLE,
                false => Instant::now() + GRANT,
            };
        }
    }

    /// Whether keys go to the page although something of ours is open: it came by itself, and
    /// must not take what the person types.
    pub fn keys_reach_page(&self) -> bool {
        match self.overlay {
            Overlay::None => true,
            Overlay::Accounts(_) | Overlay::Login => self.focus == Focus::Page,
            _ => false,
        }
    }

    /// The keys that the menu of accounts or the offer takes nevertheless.
    pub fn is_menu_key(&self, key: &Key) -> bool {
        let menu = matches!(self.overlay, Overlay::Accounts(_));
        match key {
            Key::Named(NamedKey::Escape) => true,
            Key::Named(NamedKey::ArrowDown | NamedKey::ArrowUp) => menu,
            Key::Named(NamedKey::Enter) => menu && !self.is_menu_new() && self.action().is_some(),
            // They type nothing yet.
            Key::Named(NamedKey::Shift | NamedKey::Control | NamedKey::Alt) => true,
            _ => false,
        }
    }

    pub fn leave_soft_overlay(&mut self) {
        if !matches!(self.overlay, Overlay::None) && self.keys_reach_page() {
            self.close_overlay();
        }
    }

    fn take_accounts(&mut self) -> Option<Box<Accounts>> {
        match std::mem::replace(&mut self.overlay, Overlay::None) {
            Overlay::Accounts(menu) => Some(menu),
            other => {
                self.overlay = other;
                None
            }
        }
    }

    fn use_account(&mut self, id: Id, related: bool) {
        let (Some(menu), Some(dir)) = (self.take_accounts(), self.vault()) else {
            return;
        };
        let (site, saves) = (menu.site.clone(), self.can_save_logins());
        self.worker.ask(
            move |_| {
                let found = fang_vault::read(&dir, |vault| vault.password_for(id, &site, related));
                if found.is_ok() && saves {
                    // Only for the order of the menu, so it does not matter if this fails.
                    let _ = fang_vault::change(&dir, |vault| vault.use_login(id, now()));
                }
                Ok(found)
            },
            move |app, found| match found {
                Ok((login, password)) => app.fill(&menu, Some(login.user), &password, false),
                Err(error) => app.vault_trouble(&error),
            },
        );
    }

    fn use_suggestion(&mut self) {
        if let Some(menu) = self.take_accounts()
            && let Some(password) = &menu.suggestion
        {
            self.fill(&menu, None, password, true);
        }
    }

    /// Gives an account to the page, if it is still the one that the menu was opened for.
    fn fill(&mut self, menu: &Accounts, user: Option<String>, password: &Secret, new: bool) {
        if self.page_site().as_ref() != Some(&(menu.page, menu.site.clone())) {
            return;
        }
        let fits = |text: &str| !text.is_empty() && text.len() <= MAX_LOGIN;
        let password = Some(password.show()).filter(|text| menu.field.password && fits(text));
        let fill = Fill {
            user: user.filter(|user| fits(user)).map(Private),
            password: password.map(|text| Private(text.to_owned())),
            new,
        };
        if let Some(loaded) = &mut self.tabs.current_mut().loaded {
            loaded.fill_login(|url| Site::of(url).as_ref() == Some(&menu.site), fill);
        }
        self.redraw();
    }

    pub fn accounts_panel<'a>(&'a self, menu: &'a Accounts, panel: &mut Panel<'a>) {
        let text = strings();
        let field = self.field_area(&menu.field);
        let width = field.width.clamp(MENU, 420.0).min(self.size.0 - 16.0);
        let mut rows = Vec::new();
        for login in menu.fitting.exact.iter().take(MAX_ROWS) {
            let action = Do::Use(login.id, false);
            rows.push((user_name(&login.user), "••••••••".into(), action));
        }
        if let Some(password) = &menu.suggestion {
            rows.push((text.use_strong, password.show().into(), Do::Suggest));
        }
        let related = &menu.fitting.related;
        if menu.others {
            for login in related.iter().take(MAX_ROWS) {
                let action = Do::Use(login.id, true);
                rows.push((user_name(&login.user), login.site.to_string(), action));
            }
        } else if !related.is_empty() {
            let detail = text.other_accounts_note.into();
            rows.push((text.other_accounts, detail, Do::Others));
        }
        let height = rows.len() as f32 * MENU_ROW + 1.0 + 34.0 + 12.0;
        let x = field.x.min(self.size.0 - width - 8.0).max(8.0);
        let below = field.y + field.height + 4.0;
        let above = field.y - height - 4.0;
        let fits = below + height <= self.size.1 - 8.0 || above < self.chrome_height();
        // It never leaves the window, wherever the page says that its field is.
        let y = if fits { below } else { above };
        let y = y.min(self.size.1 - height - 8.0).max(self.chrome_height());
        panel.add(rect(x, y, width, height), Look::Box, None);
        let mut top = y + 6.0;
        for (label, detail, action) in rows {
            let area = rect(x + 6.0, top, width - 12.0, MENU_ROW);
            panel.add(area, Look::Row, Some(Action::Login(action)));
            let icon = rect(x + 14.0, top + 12.0, 20.0, 20.0);
            panel.add(icon, Look::Icon(KEY, 0), None);
            let (left, room) = (x + 44.0, width - 56.0);
            panel.text(rect(left, top + 3.0, room, 20.0), label, Type::Normal);
            panel.dim(rect(left, top + 22.0, room, 18.0), detail);
            top += MENU_ROW;
        }
        panel.add(rect(x, top, width, 1.0), Look::Line, None);
        let area = rect(x + 6.0, top + 4.0, width - 12.0, 32.0);
        let manage = Action::Show(Place::Passwords);
        panel.add(area, Look::Row, Some(manage));
        let area = rect(x + 14.0, top + 4.0, width - 28.0, 32.0);
        panel.text(area, text.manage_passwords, Type::Small);
    }

    // Saving.

    /// A form with a password is on its way. `from` is the page with the form.
    pub fn login_sent(&mut self, from: &Url, sent: Sent) {
        if !self.can_save_logins() || !self.settings.offer_passwords {
            return;
        }
        let (Some(dir), Some(site)) = (self.vault(), Site::of(from)) else {
            return;
        };
        let tab = self.tabs.current().id;
        let (user, password) = (sent.user.0, Secret::from(sent.password.0));
        let old = Secret::from(sent.old.0);
        self.worker.ask(
            move |_| {
                let judged =
                    fang_vault::read(&dir, |vault| vault.judge(&site, &user, &password, &old));
                Ok((judged, site, user, password))
            },
            move |app, (judged, site, user, password)| {
                let saved = match judged {
                    Ok(Judgement::New) => None,
                    Ok(Judgement::Changed(login)) => Some(login),
                    // It could not be saved either, and the person did not ask for anything.
                    Ok(Judgement::Never | Judgement::Known(_)) | Err(_) => return,
                };
                app.offer_login(tab, site, &user, &password, saved);
            },
        );
    }

    fn offer_login(
        &mut self,
        tab: u64,
        site: Site,
        user: &str,
        password: &Secret,
        saved: Option<Login>,
    ) {
        let mut name = TextField::default();
        name.set(saved.as_ref().map_or(user, |login| &login.user));
        self.logins.offer = Some(Offer {
            tab,
            site,
            user: name,
            password: TextField::secret(password.show()),
            saved,
            since: Instant::now(),
        });
        if matches!(self.overlay, Overlay::None) && self.focus == Focus::Page {
            self.open_offer();
        }
        self.redraw();
    }

    fn offer_here(&self) -> Option<&Offer> {
        let offer = self.logins.offer.as_ref()?;
        (offer.tab == self.tabs.current().id).then_some(offer)
    }

    /// Whether the button in the address bar is there, and whether its bubble is open.
    pub fn key_view(&self) -> Option<bool> {
        self.offer_here()?;
        Some(matches!(self.overlay, Overlay::Login))
    }

    pub fn open_offer(&mut self) {
        if self.offer_here().is_some() {
            self.overlay = Overlay::Login;
            self.redraw();
        }
    }

    pub fn forget_offer(&mut self) {
        self.logins.offer = None;
        if matches!(self.overlay, Overlay::Login) {
            self.close_overlay();
        }
    }

    /// Closes what belongs to another tab or page by now, and forgets an old offer.
    pub fn close_old_logins(&mut self) {
        if let Some(offer) = &self.logins.offer {
            let mut tabs = self.tabs.list().iter();
            let is_open = tabs.any(|tab| tab.id == offer.tab);
            if !is_open || offer.since.elapsed() >= OFFER_TIME {
                self.forget_offer();
            }
        }
        let is_old = match &self.overlay {
            Overlay::Login => self.offer_here().is_none(),
            Overlay::Accounts(menu) => {
                self.page_site().as_ref() != Some(&(menu.page, menu.site.clone()))
            }
            _ => false,
        };
        if is_old {
            self.close_overlay();
        }
    }

    pub fn offer_ends(&self) -> Option<Instant> {
        Some(self.logins.offer.as_ref()?.since + OFFER_TIME)
    }

    #[cfg(test)]
    pub fn age_offer(&mut self) {
        if let Some(offer) = &mut self.logins.offer {
            offer.since -= OFFER_TIME;
        }
    }

    fn save_offer(&mut self) {
        let (Some(offer), Some(dir)) = (self.logins.offer.take(), self.vault()) else {
            return;
        };
        self.close_overlay();
        self.change_vault(dir, move |vault| {
            let user = offer.user.text().trim();
            let password = Secret::from(offer.password.text());
            match &offer.saved {
                // Also accounts without a user name.
                Some(login) if login.user == user => {
                    vault.edit_login(login.id, user, &password, now())
                }
                _ => vault
                    .save_login(&offer.site, user, &password, now())
                    .map(|_| ()),
            }
        });
    }

    fn never_save(&mut self) {
        let (Some(offer), Some(dir)) = (self.logins.offer.take(), self.vault()) else {
            return;
        };
        self.close_overlay();
        self.change_vault(dir, move |vault| vault.set_never(&offer.site));
    }

    /// Changes the vault on the thread that is for slow things, and shows the result.
    pub fn change_vault(
        &mut self,
        dir: std::path::PathBuf,
        change: impl FnOnce(&mut fang_vault::Vault) -> fang_vault::Result<()> + Send + 'static,
    ) {
        self.worker.ask(
            move |_| Ok(fang_vault::change(&dir, change)),
            |app, result| {
                if let Err(error) = result {
                    app.vault_trouble(&error);
                }
                app.logins_changed();
            },
        );
    }

    pub fn vault_trouble(&mut self, error: &Error) {
        self.notify(trouble_text(error));
    }

    /// Shows or hides the password in the bubble.
    pub fn reveal_offer(&mut self) {
        if let Some(offer) = &mut self.logins.offer {
            offer.password.hide(!offer.password.is_hidden());
        }
    }

    pub fn offer_panel<'a>(&'a self, panel: &mut Panel<'a>) {
        let (text, Some(offer)) = (strings(), self.offer_here()) else {
            return;
        };
        let width = BUBBLE.min(self.size.0 - 16.0);
        let area = self.chrome_area(Hit::Key).unwrap_or_default();
        let x = (area.x + area.width - width).max(8.0);
        let (y, height) = (area.y + area.height + 6.0, 214.0);
        panel.add(rect(x, y, width, height), Look::Box, None);
        let (left, inside) = (x + 18.0, width - 36.0);
        let title = match offer.saved {
            Some(_) => text.update_password,
            None => text.save_password,
        };
        panel.text(rect(left, y + 12.0, inside, 26.0), title, Type::Heading);
        panel.dim(rect(left, y + 36.0, inside, 18.0), offer.site.to_string());
        let (label, line) = (96.0, y + 64.0);
        panel.dim(rect(left, line, label, 32.0), text.user_name);
        let field = rect(left + label, line, inside - label, 32.0);
        panel.field(field, &offer.user, "", Focus::Name, self.focus);
        let line = line + 40.0;
        panel.dim(rect(left, line, label, 32.0), text.password);
        let button = self.reveal_width();
        let field = rect(left + label, line, inside - label - button - 8.0, 32.0);
        let look = Look::Field {
            field: &offer.password,
            focused: false,
            placeholder: "",
        };
        panel.add(field, look, None);
        let area = rect(left + inside - button, line, button, 32.0);
        self.reveal_button(area, offer.password.is_hidden(), panel);
        let line = y + height - 48.0;
        let mut end = left + inside;
        let confirm = match offer.saved {
            Some(_) => text.update,
            None => text.save,
        };
        let mut button = |label: &'static str, kind, what| {
            let width = self.button_width(label);
            end -= width;
            panel.button(
                rect(end, line, width, 32.0),
                label,
                kind,
                Action::Login(what),
            );
            end -= 8.0;
        };
        button(confirm, Button::Primary, Do::Save);
        button(text.not_now, Button::Plain, Do::NotNow);
        if offer.saved.is_none() {
            button(text.never, Button::Plain, Do::Never);
        }
    }

    /// The button changes its words, but not its size.
    pub fn reveal_width(&self) -> f32 {
        let text = strings();
        self.button_width(text.show)
            .max(self.button_width(text.hide))
    }

    pub fn reveal_button(&self, area: fang_layout::Rect, hidden: bool, panel: &mut Panel) {
        let label = if hidden {
            strings().show
        } else {
            strings().hide
        };
        panel.button(area, label, Button::Plain, Action::Login(Do::Reveal));
    }

    // Who is there?

    /// Goes on only after Windows has made sure who is at the computer.
    pub fn verified(
        &mut self,
        message: &'static str,
        then: impl FnOnce(&mut App) + Send + 'static,
    ) {
        if self.logins.trusted.is_some_and(|at| at.elapsed() < TRUST) {
            return then(self);
        }
        if std::mem::replace(&mut self.logins.asking, true) {
            return;
        }
        let send = self.send.clone();
        crate::verify::ask(self.owner(), message, move |yes| {
            send(Event::Answer(Box::new(move |app| {
                app.logins.asking = false;
                if yes {
                    app.logins.trusted = Some(Instant::now());
                    then(app);
                }
            })));
        });
    }

    /// The window that dialogs of Windows belong to.
    fn owner(&self) -> crate::verify::Owner {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let window = self.window.as_ref();
        let handle = window.and_then(|window| Some(window.window_handle().ok()?.as_raw()));
        crate::verify::Owner(match handle {
            Some(RawWindowHandle::Win32(handle)) => handle.hwnd.get() as _,
            _ => std::ptr::null_mut(),
        })
    }

    /// Windows asks again the next time.
    pub fn trust_nobody(&mut self) {
        self.logins.trusted = None;
    }
}

pub fn user_name(user: &str) -> &str {
    match user {
        "" => strings().no_user_name,
        user => user,
    }
}

pub fn trouble_text(error: &Error) -> String {
    let text = strings();
    match error {
        Error::Locked => text.vault_locked.into(),
        Error::Damaged => text.vault_damaged.into(),
        Error::Newer => text.vault_newer.into(),
        error => text.vault_failed.replace("{}", &error.to_string()),
    }
}
