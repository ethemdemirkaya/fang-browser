//! Saving, filling in and managing passwords. All of them are made up, and nobody is asked by
//! Windows: `verify` answers what the test wants.

use super::*;
use crate::test::{Asked, serve_all, traces};
use crate::verify::ANSWER;
use fang_vault::Site;
use std::time::SystemTime;

const NONE: ModifiersState = ModifiersState::empty();
const SECRET: &str = "korkuluk-Sakiz7";
const ROWS: &str = "<style>body, form { margin: 0 } input, button { display: block; margin: 0; \
    width: 300px; height: 30px; box-sizing: border-box }</style>";
const LOGIN: &str = "<form method=post action=/in><input name=user><input name=pass \
    type=password><button>Giriş</button></form>";
const SIGN_UP: &str = "<form method=post action=/in><input name=user autocomplete=username>\
    <input name=pass type=password autocomplete=new-password maxlength=12>\
    <input name=again type=password autocomplete=new-password><button>Ol</button></form>";

type Log = Arc<Mutex<Vec<String>>>;

/// A site with a form. Returns its address and the forms it gets.
fn server(form: &str) -> (String, Log) {
    let (page, log) = (format!("<title>Form</title>{ROWS}{form}"), Log::default());
    let seen = log.clone();
    let address = serve_all(move |asked: &Asked| {
        if asked.method == "POST" {
            seen.lock().unwrap().push(asked.body.clone());
        }
        let html = "200 OK\r\nContent-Type: text/html; charset=utf-8";
        let body = match &*asked.path {
            "/" => page.clone(),
            path => format!("<title>{path}</title><p>ok"),
        };
        (html.into(), body)
    });
    (address, log)
}

fn site(address: &str) -> Site {
    Site::parse(address).unwrap()
}

/// Puts an account into the vault.
fn keep(dir: &TempDir, address: &str, user: &str, password: &str) {
    fang_vault::change(dir.path(), |vault| {
        vault.save_login(&site(address), user, &password.into(), 1)
    })
    .unwrap();
}

/// All accounts as "site user password".
fn kept(dir: &TempDir) -> Vec<String> {
    fang_vault::read(dir.path(), |vault| {
        let logins = vault.logins().into_iter();
        let lines = logins.map(|login| {
            let secret = vault.login_secret(login.id)?.password;
            Ok(format!("{} {} {}", login.site, login.user, secret.show()))
        });
        lines.collect()
    })
    .unwrap()
}

impl Browser {
    /// Clicks a control of the page, counted from the top.
    fn click_control(&mut self, row: u8) {
        let y = self.app.top() + 15.0 + 30.0 * f32::from(row);
        self.click((20.0, y), Button::Left);
    }

    fn log_in(&mut self, user: &str, password: &str) {
        self.click_control(0);
        self.type_text(user);
        self.click_control(1);
        self.type_text(password);
        self.press(NONE, "Enter");
    }

    fn offers_to_save(&self) -> bool {
        matches!(self.app.overlay, Overlay::Login)
    }

    fn has_menu(&self) -> bool {
        matches!(self.app.overlay, Overlay::Accounts(_))
    }

    /// Chooses a row of the menu under a field, after the time in which it takes no clicks.
    fn choose(&mut self, row: &str) {
        self.app.settle_accounts(true);
        self.click_on(row);
    }

    /// Clicks what belongs to an account in the list.
    fn click_in_row(&mut self, user: &str, button: &str) {
        let (_, y) = self.find(user).unwrap();
        let mut places = self.places(button).into_iter();
        let place = places.find(|(_, other)| (other - y).abs() < 20.0);
        self.click(place.unwrap(), Button::Left);
    }
}

fn answer_with(yes: bool) {
    ANSWER.set((yes, 0));
}

fn asked() -> u32 {
    ANSWER.get().1
}

#[test]
fn saves_and_updates_after_a_login() {
    let (dir, text) = (TempDir::new(), strings());
    let (address, _) = server(LOGIN);
    let since = SystemTime::now();
    let mut browser = Browser::start(dir.path(), Some(&address));
    browser.log_in("ali", SECRET);
    // The offer stays although the page is another one now.
    assert_eq!(browser.address(), format!("{address}/in"));
    assert!(browser.offers_to_save());
    assert!(browser.find(text.save_password).is_some());
    browser.picture("password-offer.png");
    assert!(kept(&dir).is_empty());
    browser.click_on(text.save);
    assert!(!browser.offers_to_save());
    assert_eq!(browser.app.key_view(), None);
    assert_eq!(kept(&dir), [format!("{address} ali {SECRET}")]);

    // The same again is no news.
    browser.go(&address);
    browser.log_in("ali", SECRET);
    assert_eq!(browser.app.key_view(), None);

    browser.go(&address);
    browser.log_in("ali", "yeni-Sakiz8");
    assert!(browser.find(text.update_password).is_some());
    browser.picture("password-update.png");
    browser.click_on(text.update);
    assert_eq!(kept(&dir), [format!("{address} ali yeni-Sakiz8")]);
    browser.app.save();
    browser.settle();
    browser.close();
    // No file has one of them in it.
    let words = [SECRET, "yeni-Sakiz8"];
    assert!(traces(&[dir.path()], since, &words).is_empty());
}

#[test]
fn an_offer_can_wait_or_be_refused() {
    let (dir, text) = (TempDir::new(), strings());
    let (address, _) = server(LOGIN);
    let mut browser = Browser::start(dir.path(), Some(&address));
    browser.log_in("ali", SECRET);
    browser.press(NONE, "Escape");
    assert_eq!(browser.app.key_view(), Some(false));
    // It belongs to its tab.
    browser.press(CTRL, "t");
    assert_eq!(browser.app.key_view(), None);
    browser.press(CTRL, "1");
    browser.click_button(Hit::Key);
    assert!(browser.offers_to_save());
    browser.click_button(Hit::Key);
    assert!(!browser.offers_to_save());
    browser.click_button(Hit::Key);
    browser.click_on(text.not_now);
    assert_eq!(browser.app.key_view(), None);

    // Nobody has to answer; after a while it is forgotten.
    browser.go(&address);
    browser.log_in("ali", SECRET);
    assert!(browser.offers_to_save());
    browser.app.age_offer();
    browser.app.tick();
    assert!(!browser.offers_to_save() && browser.app.logins.offer.is_none());

    browser.go(&address);
    browser.log_in("ali", SECRET);
    browser.click_on(text.never);
    browser.go(&address);
    browser.log_in("veli", SECRET);
    assert_eq!(browser.app.key_view(), None);
    assert!(kept(&dir).is_empty());

    // Until the person allows it again.
    browser.go("fang://passwords");
    assert!(browser.find(text.never_saved).is_some());
    let (_, y) = browser.find(&address).unwrap();
    let (x, width) = browser.app.column();
    browser.click((x + width - 19.0, y), Button::Left);
    assert!(browser.find(text.never_saved).is_none());
    browser.go(&address);
    browser.log_in("veli", SECRET);
    assert!(browser.offers_to_save());
}

#[test]
fn the_name_in_an_offer_can_be_changed() {
    let (dir, text) = (TempDir::new(), strings());
    let (address, _) = server(LOGIN);
    let mut browser = Browser::start(dir.path(), Some(&address));
    browser.log_in("ali", SECRET);
    browser.app.focus = Focus::Name;
    browser.press(CTRL, "a");
    browser.type_text("can");
    browser.click_on(text.show);
    assert!(browser.find(text.hide).is_some());
    browser.press(NONE, "Enter");
    assert_eq!(kept(&dir), [format!("{address} can {SECRET}")]);
}

#[test]
fn can_be_switched_off() {
    let dir = TempDir::new();
    let (address, _) = server(LOGIN);
    let mut browser = Browser::start(dir.path(), Some("fang://passwords"));
    browser.go("fang://passwords");
    browser.click_on(strings().offer_passwords);
    browser.go(&address);
    browser.log_in("ali", SECRET);
    assert_eq!(browser.app.key_view(), None);
    browser.close();
    let browser = Browser::start(dir.path(), None);
    assert!(!browser.app.settings.offer_passwords);
}

#[test]
fn fills_in_only_after_a_choice() {
    let dir = TempDir::new();
    let (address, log) = server(&LOGIN.replace("name=user", "name=user autofocus"));
    keep(&dir, &address, "ali", SECRET);
    keep(&dir, &address, "veli", "baska-Sakiz9");
    let mut browser = Browser::start(dir.path(), Some(&address));
    // The page has the focus in its form, but the person did nothing yet.
    let status = browser.app.tabs.current().loaded.as_ref().unwrap().status;
    assert!(status.login.is_some());
    assert!(!browser.has_menu());
    browser.click_control(0);
    assert!(browser.has_menu());
    assert!(!status.filled);
    browser.picture("password-menu.png");
    // A click right after it opened may have been meant for the page.
    browser.app.settle_accounts(false);
    browser.click_on("veli");
    assert!(browser.has_menu());
    browser.choose("veli");
    assert!(!browser.has_menu());
    browser.picture("password-filled.png");
    browser.click_control(2);
    assert_eq!(*log.lock().unwrap(), ["user=veli&pass=baska-Sakiz9"]);
    // It is known already.
    assert_eq!(browser.app.key_view(), None);

    // With the keyboard; the last one comes first now.
    browser.go(&address);
    browser.press(NONE, "Down");
    assert!(browser.has_menu());
    browser.app.settle_accounts(true);
    browser.press(NONE, "Down");
    browser.press(NONE, "Enter");
    browser.click_control(2);
    assert_eq!(log.lock().unwrap()[1], "user=veli&pass=baska-Sakiz9");

    // Who types does not want the menu.
    browser.go(&address);
    browser.click_control(0);
    assert!(browser.has_menu());
    browser.type_text("x");
    assert!(!browser.has_menu());
    browser.click_control(1);
    browser.press(NONE, "Enter");
    assert_eq!(log.lock().unwrap()[2], "user=x&pass=");
}

#[test]
fn accounts_of_other_addresses_need_another_click() {
    let (dir, text) = (TempDir::new(), strings());
    let ((address, log), (other, _)) = (server(LOGIN), server(LOGIN));
    keep(&dir, &other, "ali", SECRET);
    // Neither another site nor one with a secure connection.
    keep(&dir, "https://127.0.0.1", "gizli", SECRET);
    keep(&dir, "http://baska.test", "yabanci", SECRET);
    let mut browser = Browser::start(dir.path(), Some(&address));
    browser.click_control(1);
    assert!(browser.has_menu());
    assert!(browser.find("ali").is_none());
    browser.choose(text.other_accounts);
    assert!(browser.find(&other).is_some());
    assert!(browser.find("gizli").is_none() && browser.find("yabanci").is_none());
    browser.picture("password-related.png");
    browser.choose("ali");
    browser.click_control(2);
    let sent = format!("user=ali&pass={SECRET}");
    assert_eq!(*log.lock().unwrap(), [sent]);
}

#[test]
fn a_page_that_changed_gets_nothing() {
    let dir = TempDir::new();
    let ((address, _), (evil, log)) = (server(LOGIN), server(LOGIN));
    keep(&dir, &address, "ali", SECRET);
    let mut browser = Browser::start(dir.path(), Some(&address));
    browser.click_control(0);
    assert!(browser.has_menu());
    // The answer of the vault comes when another site is there already.
    let fitting = fang_vault::read(dir.path(), |vault| Ok(vault.fitting(&site(&address))));
    let id = fitting.unwrap().exact[0].id;
    let Overlay::Accounts(menu) = std::mem::replace(&mut browser.app.overlay, Overlay::None) else {
        panic!("no menu");
    };
    browser.go(&evil);
    browser.click_control(0);
    browser.app.overlay = Overlay::Accounts(menu);
    browser.app.act(Action::Login(logins::Do::Use(id, false)));
    browser.settle();
    browser.click_control(2);
    assert_eq!(*log.lock().unwrap(), ["user=&pass="]);

    // The menu does not outlive its page.
    browser.go(&address);
    browser.click_control(0);
    assert!(browser.has_menu());
    browser.app.go(Url::parse(&evil).unwrap(), None, false);
    browser.settle();
    assert!(!browser.has_menu());
}

#[test]
fn scripts_hear_of_a_choice_but_cannot_make_one() {
    let dir = TempDir::new();
    let script = "<script>const [user, pass] = document.querySelectorAll('input'); \
        user.focus(); user.click(); let seen = []; \
        for (const field of [user, pass]) field.addEventListener('input', () => { \
        seen.push(field.value); document.title = seen.join() })</script>";
    let (address, _) = server(&format!("{LOGIN}{script}"));
    keep(&dir, &address, "ali", SECRET);
    let mut browser = Browser::start(dir.path(), Some(&address));
    assert!(!browser.has_menu());
    browser.click_control(1);
    assert_eq!(browser.app.tabs.current().title(), Some("Form"));
    browser.choose("ali");
    let title = format!("ali,{SECRET}");
    assert_eq!(browser.app.tabs.current().title(), Some(&*title));
}

#[test]
fn suggests_new_passwords() {
    let (dir, text) = (TempDir::new(), strings());
    let (address, log) = server(SIGN_UP);
    let mut browser = Browser::start(dir.path(), Some(&address));
    browser.click_control(0);
    browser.type_text("ali");
    browser.click_control(1);
    assert!(browser.has_menu());
    browser.picture("password-suggestion.png");
    browser.choose(text.use_strong);
    browser.click_control(3);
    let sent = log.lock().unwrap()[0].clone();
    let sent = Url::parse(&format!("http://a.test/?{sent}")).unwrap();
    let sent: Vec<_> = sent.query_pairs().map(|(_, value)| value).collect();
    assert_eq!(sent[0], "ali");
    // It fits into the field, and is in both.
    assert_eq!(sent[1].chars().count(), 12);
    assert_eq!(sent[1], sent[2]);
    browser.click_on(text.save);
    assert_eq!(kept(&dir), [format!("{address} ali {}", sent[1])]);
}

#[test]
fn a_private_window_fills_in_but_saves_nothing() {
    let _guard = SHARED.lock();
    let (dir, text) = (TempDir::new(), strings());
    let (address, log) = server(LOGIN);
    keep(&dir, &address, "ali", SECRET);
    let file = || std::fs::read(dir.path().join("vault.bin")).unwrap();
    let before = file();
    let mut browser = Browser::start_private(dir.path());
    browser.go(&address);
    browser.click_control(0);
    browser.choose("ali");
    browser.click_control(2);
    assert_eq!(*log.lock().unwrap(), [format!("user=ali&pass={SECRET}")]);
    browser.go(&address);
    browser.log_in("veli", "baska-Sakiz9");
    assert_eq!(browser.app.key_view(), None);
    let (new, _) = server(SIGN_UP);
    browser.go(&new);
    browser.click_control(1);
    assert!(!browser.has_menu());
    browser.go("fang://passwords");
    assert!(browser.find("ali").is_some());
    assert!(browser.find(text.private_passwords).is_some());
    for label in [text.edit, text.add, text.import, text.export] {
        assert!(browser.find(label).is_none(), "{label}");
    }
    browser.app.act(Action::Login(logins::Do::DeleteAll));
    assert!(matches!(browser.app.overlay, Overlay::None));
    browser.close();
    assert!(file() == before);
}

#[test]
fn shows_and_copies_only_for_the_person() {
    let (dir, text) = (TempDir::new(), strings());
    keep(&dir, "https://a.test", "ali", SECRET);
    keep(&dir, "https://b.test", "veli", "baska-Sakiz9");
    let mut browser = Browser::start(dir.path(), None);
    browser.go("fang://passwords");
    browser.picture("passwords.png");
    let copied = || clipboard::COPIED.with_borrow(Clone::clone);

    answer_with(false);
    browser.click_in_row("ali", text.show);
    assert!(browser.find(SECRET).is_none());
    browser.click_in_row("ali", text.copy);
    browser.click_in_row("ali", text.edit);
    assert!(matches!(browser.app.overlay, Overlay::None));
    assert_eq!((copied().0.as_str(), asked()), ("", 3));

    answer_with(true);
    browser.click_in_row("ali", text.show);
    assert!(browser.find(SECRET).is_some());
    browser.picture("passwords-shown.png");
    // Windows does not ask again at once.
    browser.click_in_row("veli", text.copy);
    assert_eq!((copied(), asked()), (("baska-Sakiz9".into(), true), 1));
    browser.app.trust_nobody();
    browser.click_in_row("veli", text.show);
    assert_eq!(asked(), 2);
    assert!(browser.find(SECRET).is_none() && browser.find("baska-Sakiz9").is_some());
    browser.click_in_row("veli", text.hide);
    assert!(browser.find("baska-Sakiz9").is_none());

    browser.app.focus = Focus::Search;
    browser.type_text("B.TE");
    assert!(browser.find("ali").is_none() && browser.find("veli").is_some());
}

#[test]
fn adds_edits_and_deletes() {
    let (dir, text) = (TempDir::new(), strings());
    let mut browser = Browser::start(dir.path(), None);
    browser.go("fang://passwords");
    assert!(browser.find(text.no_logins).is_some());
    browser.click_on(text.add);
    browser.press(NONE, "Enter");
    assert!(browser.find(text.login_no_site).is_some());
    browser.type_text("a.test/login");
    browser.press(NONE, "Tab");
    browser.type_text("ali");
    browser.press(NONE, "Tab");
    browser.type_text(SECRET);
    // A password does not leave its field with the keyboard.
    clipboard::COPIED.take();
    browser.press(CTRL, "a");
    browser.press(CTRL, "c");
    browser.press(CTRL, "x");
    assert!(clipboard::COPIED.with_borrow(|(text, _)| text.is_empty()));
    browser.picture("password-dialog.png");
    browser.press(NONE, "Enter");
    assert_eq!(kept(&dir), [format!("https://a.test ali {SECRET}")]);

    browser.click_on(text.add);
    browser.type_text("a.test");
    browser.press(NONE, "Tab");
    browser.type_text("ali");
    browser.click_on(text.generate);
    browser.click_on(text.save);
    assert!(browser.find(text.login_twin).is_some());
    browser.press(NONE, "Escape");

    answer_with(true);
    browser.click_in_row("ali", text.edit);
    browser.press(NONE, "Tab");
    browser.type_text("yeni-Sakiz8");
    browser.press(NONE, "Enter");
    assert_eq!(kept(&dir), ["https://a.test ali yeni-Sakiz8"]);

    let (_, y) = browser.find("ali").unwrap();
    let (x, width) = browser.app.column();
    browser.click((x + width - 19.0, y - 8.0), Button::Left);
    browser.picture("password-delete.png");
    browser.press(NONE, "Escape");
    assert_eq!(kept(&dir).len(), 1);
    browser.click((x + width - 19.0, y - 8.0), Button::Left);
    browser.click_on(text.delete);
    assert!(kept(&dir).is_empty());
}

#[test]
fn imports_and_exports_tables() {
    let (dir, files, text) = (TempDir::new(), TempDir::new(), strings());
    let table = files.path().join("chrome.csv");
    let csv =
        format!("name,url,username,password,note\r\na.test,https://a.test/,ali,{SECRET},\r\n");
    std::fs::write(&table, csv).unwrap();
    let mut browser = Browser::start(dir.path(), None);
    browser.go("fang://passwords");
    browser.app.import_logins_from(table.clone());
    browser.settle();
    assert_eq!((browser.notices(), kept(&dir).len()), (1, 1));
    assert!(browser.find("ali").is_some());
    std::fs::write(&table, "a,b\r\n1,2\r\n").unwrap();
    browser.app.import_logins_from(table);
    browser.settle();
    assert_eq!((browser.notices(), kept(&dir).len()), (2, 1));

    // First the warning, then Windows asks, even if it did just now.
    answer_with(true);
    browser.click_in_row("ali", text.show);
    answer_with(false);
    browser.click_on(text.export);
    browser.picture("password-export.png");
    assert_eq!(asked(), 0);
    browser.press(NONE, "Enter");
    assert_eq!(asked(), 1);

    let file = files.path().join("passwords.csv");
    browser.app.export_logins_to(file.clone());
    browser.settle();
    assert!(std::fs::read_to_string(file).unwrap().contains(SECRET));
}

#[test]
fn a_damaged_vault_can_be_given_up() {
    let (dir, text) = (TempDir::new(), strings());
    keep(&dir, "https://a.test", "ali", SECRET);
    std::fs::write(dir.path().join("vault.bin"), b"FANG nonsense").unwrap();
    let mut browser = Browser::start(dir.path(), None);
    browser.go("fang://passwords");
    assert!(browser.find(text.no_logins).is_none());
    browser.picture("passwords-damaged.png");
    browser.click_on(text.delete_logins);
    browser.click_on(text.delete);
    assert!(browser.find(text.no_logins).is_some());
    keep(&dir, "https://a.test", "ali", SECRET);
    assert_eq!(kept(&dir).len(), 1);
}
