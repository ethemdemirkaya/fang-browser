//! Filling in and sending forms.

use super::*;
use crate::test::{Asked, serve_all};
use fang_forms::{Encoding, Entry, Value};
use fang_sandbox::forms::{Submission, Wants};

const NONE: ModifiersState = ModifiersState::empty();
const HTML: &str = "200 OK\r\nContent-Type: text/html; charset=utf-8";
/// Every control is one row, so that clicks are easy to aim.
const ROWS: &str = "<style>body, form { margin: 0 } \
    input, button, select, label, textarea { display: block; margin: 0; width: 300px; \
    height: 30px; box-sizing: border-box }</style>";

/// What a server got: method, path, cookies, origin and body.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    method: String,
    path: String,
    cookie: String,
    origin: String,
    kind: String,
    body: String,
}

type Log = Arc<Mutex<Vec<Seen>>>;

/// A server that notes everything and shows `page` at "/". "/login" sets a cookie and leads to
/// "/home", and every other address tells how it was asked.
fn server(page: &str) -> (String, Log) {
    let page = format!("<title>Form</title>{ROWS}{page}");
    let log = Log::default();
    let seen = log.clone();
    let address = serve_all(move |asked: &Asked| {
        seen.lock().unwrap().push(Seen {
            method: asked.method.clone(),
            path: asked.path.clone(),
            cookie: asked.header("cookie").into(),
            origin: asked.header("origin").into(),
            kind: asked.header("content-type").into(),
            body: asked.body.clone(),
        });
        match &*asked.path {
            "/" => (HTML.into(), page.clone()),
            "/login" => {
                let head = "303 See Other\r\nLocation: /home\r\nSet-Cookie: \
                            session=1; Path=/; HttpOnly; SameSite=Lax";
                (head.into(), String::new())
            }
            "/repeat" => ("307 Moved\r\nLocation: /end".into(), String::new()),
            path => {
                let method = &asked.method;
                (HTML.into(), format!("<title>{method} {path}</title><p>ok"))
            }
        }
    });
    (address, log)
}

impl Browser {
    /// Clicks a control, counted from the top.
    fn click_row(&mut self, row: u8) {
        self.click(self.row(row), Button::Left);
    }

    fn row(&self, row: u8) -> (f32, f32) {
        (20.0, self.app.top() + 15.0 + 30.0 * f32::from(row))
    }

    fn wants(&self) -> Wants {
        let loaded = self.app.tabs.current().loaded.as_ref();
        loaded.unwrap().status.wants
    }

    fn title(&self) -> &str {
        self.app.tabs.current().title().unwrap_or_default()
    }
}

/// What was sent to other addresses than the page itself.
fn sent(log: &Log) -> Vec<Seen> {
    let log = log.lock().unwrap();
    let others = log
        .iter()
        .filter(|seen| seen.path != "/" && seen.path != "/favicon.ico");
    others.cloned().collect()
}

fn paths(log: &Log) -> Vec<String> {
    let sent = sent(log);
    sent.iter()
        .map(|seen| format!("{} {}", seen.method, seen.path))
        .collect()
}

#[test]
fn logs_in() {
    let _guard = SHARED.lock();
    let (dir, form) = (
        TempDir::new(),
        "<form method=post action=/login><input name=user autofocus placeholder=Ad>\
         <input name=pass type=password><label><input type=checkbox name=keep value=yes></label>\
         <button name=go value=1>Giriş</button></form>",
    );
    let (site, log) = server(form);
    let mut browser = Browser::start(dir.path(), Some(&site));
    assert_eq!(browser.wants(), Wants::Text);
    browser.type_text("işık & co");
    browser.press(NONE, "Tab");
    browser.type_text("parolam+1");
    browser.picture("form-login.png");
    browser.press(NONE, "Tab");
    browser.press(NONE, "Space");
    browser.press(NONE, "Tab");
    browser.press(NONE, "Enter");
    assert_eq!(browser.address(), format!("{site}/home"));
    let sent = sent(&log);
    assert_eq!(sent[0].method, "POST");
    assert_eq!(sent[0].origin, site);
    assert_eq!(sent[0].kind, "application/x-www-form-urlencoded");
    assert_eq!(
        sent[0].body,
        "user=i%C5%9F%C4%B1k+%26+co&pass=parolam%2B1&keep=yes&go=1"
    );
    // The answer is a page of its own, with the cookie, and can be loaded again.
    assert_eq!((&*sent[1].method, &*sent[1].cookie), ("GET", "session=1"));
    browser.press(NONE, "F5");
    assert_eq!(paths(&log), ["POST /login", "GET /home", "GET /home"]);
    browser.app.travel(false);
    browser.settle();
    assert_eq!(browser.address(), format!("{site}/"));
    assert_eq!(sent_posts(&log), 1);
    browser.close();
    assert_nothing_kept(&dir, "parolam");
    log_out(&site);
}

/// Takes back the cookie of "/login", which other tests would count.
fn log_out(site: &str) {
    Loader::shared().forget_cookies(&Url::parse(site).unwrap());
}

fn sent_posts(log: &Log) -> usize {
    let sent = sent(log);
    sent.iter().filter(|seen| seen.method == "POST").count()
}

/// No file of the profile has this text in it.
fn assert_nothing_kept(dir: &TempDir, secret: &str) {
    let mut folders = vec![dir.path().to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let bytes = std::fs::read(&path).unwrap_or_default();
            let mut parts = bytes.windows(secret.len());
            let found = parts.any(|part| part == secret.as_bytes());
            assert!(!found, "{}", path.display());
        }
    }
}

#[test]
fn knows_whether_something_was_entered() {
    let (site, _) = server("<input name=a value=old autofocus><button type=button>x</button>");
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), Some(&site));
    let has_input = |browser: &Browser| {
        let loaded = browser.app.tabs.current().loaded.as_ref();
        loaded.unwrap().has_input()
    };
    browser.click_row(0);
    browser.click_row(1);
    assert!(!has_input(&browser));
    browser.click_row(0);
    // Before the page could answer, the text counts already.
    browser.app.commit_text("n");
    assert!(has_input(&browser));
    browser.settle();
    assert!(has_input(&browser));
    browser.press(NONE, "Backspace");
    assert!(!has_input(&browser));
}

#[test]
fn searches_with_the_address() {
    let (dir, form) = (
        TempDir::new(),
        "<form action='/find?old=1'><input name=q type=search><input type=hidden name=h value=2>\
         <input type=submit value=Ara></form>",
    );
    let (site, log) = server(form);
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.click_row(0);
    browser.type_text("a b");
    browser.press(NONE, "Enter");
    assert_eq!(browser.address(), format!("{site}/find?q=a+b&h=2"));
    assert_eq!(paths(&log), ["GET /find?q=a+b&h=2"]);
    browser.app.save();
    browser.settle();
    browser.close();
    let visits = store(&dir).history("find", 0..i64::MAX, 0, 9).unwrap();
    assert_eq!(visits.len(), 1);
}

#[test]
fn a_password_in_the_address_is_not_written_down() {
    let (dir, form) = (
        TempDir::new(),
        "<form action=/in><input name=p type=password></form>",
    );
    let (site, _) = server(form);
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.click_row(0);
    browser.type_text("parolam");
    browser.press(NONE, "Enter");
    assert_eq!(browser.address(), format!("{site}/in?p=parolam"));
    browser.press(NONE, "F5");
    browser.app.save();
    browser.settle();
    let session = browser.app.session(true);
    assert_eq!(session.tabs[0].url, format!("{site}/in"));
    browser.close();
    assert_nothing_kept(&dir, "parolam");
}

#[test]
fn asks_before_sending_again() {
    let (dir, form) = (
        TempDir::new(),
        "<form method=post action=/buy><input name=n><button>Al</button></form>",
    );
    let (site, log) = server(form);
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.click_row(0);
    browser.type_text("7");
    browser.click_row(1);
    assert_eq!(browser.title(), "POST /buy");

    browser.press(NONE, "F5");
    assert!(browser.find(strings().send_again).is_some());
    browser.picture("form-resend.png");
    // This Enter could still have been meant for the page.
    browser.app.grants_asked_now();
    browser.press(NONE, "Enter");
    assert_eq!(sent_posts(&log), 1);
    browser.click_on(strings().cancel);
    assert_eq!(sent_posts(&log), 1);
    browser.press(NONE, "F5");
    browser.click_on(strings().send_again);
    assert_eq!(sent_posts(&log), 2);
    assert_eq!(sent(&log)[1].body, "n=7");

    // Neither going back nor going forward sends anything.
    browser.app.travel(false);
    browser.settle();
    browser.app.travel(true);
    browser.settle();
    assert_eq!(sent_posts(&log), 2);
    let notice = browser.app.problem();
    assert!(notice.is_some());
    browser.picture("form-resend-page.png");
    // The same address without a form is another page.
    browser.go(&format!("{site}/buy"));
    assert_eq!(browser.title(), "GET /buy");
    browser.app.travel(false);
    browser.settle();
    browser.app.press_notice_button(0);
    browser.settle();
    assert_eq!(sent_posts(&log), 3);
    // A copy of the tab does not send either.
    browser.app.act(Action::Duplicate(0));
    browser.settle();
    assert_eq!(sent_posts(&log), 3);
    browser.close();

    // And neither does the next start.
    let mut browser = Browser::start(dir.path(), None);
    browser.settle();
    assert_eq!(sent_posts(&log), 3);
}

#[test]
fn forgets_passwords_when_their_page_is_left() {
    let (dir, form) = (
        TempDir::new(),
        "<form method=post action=/in><input name=p type=password></form>",
    );
    let (site, log) = server(form);
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.click_row(0);
    browser.type_text("parolam");
    browser.press(NONE, "Enter");
    assert!(browser.app.tabs.current().would_send());
    browser.app.travel(false);
    browser.settle();
    browser.app.travel(true);
    browser.settle();
    assert!(!browser.app.tabs.current().would_send());
    assert!(browser.app.problem().is_some());
    browser.app.press_notice_button(0);
    browser.settle();
    assert_eq!(paths(&log), ["POST /in", "GET /in"]);
}

#[test]
fn repeats_a_form_that_is_sent_elsewhere() {
    let (dir, form) = (
        TempDir::new(),
        "<form method=post action=/repeat><input name=a></form>",
    );
    let (site, log) = server(form);
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.click_row(0);
    browser.type_text("1");
    browser.press(NONE, "Enter");
    assert_eq!(paths(&log), ["POST /repeat", "POST /end"]);
    assert_eq!(sent(&log)[1].body, "a=1");
    browser.press(NONE, "F5");
    assert!(browser.find(strings().send_again).is_some());
}

#[test]
fn uploads_only_chosen_files() {
    let (dir, form) = (
        TempDir::new(),
        "<form method=post action=/up enctype=multipart/form-data>\
         <input type=file name=f accept='.txt'><input name=t value='x\"y'><button>Yükle</button>\
         </form>",
    );
    let file = dir.path().join("özel not.txt");
    std::fs::write(&file, "content of the file").unwrap();
    let (site, log) = server(form);
    let mut browser = Browser::start(dir.path(), Some(&site));
    // Nobody asked, so nothing happens.
    browser.app.files_chosen(vec![file.clone()]);
    browser.click_row(0);
    browser.app.files_chosen(vec![file]);
    browser.settle();
    browser.picture("form-file.png");
    browser.click_row(2);
    let sent = sent(&log);
    let body = &sent[0].body;
    assert!(sent[0].kind.starts_with("multipart/form-data; boundary="));
    assert!(body.contains("name=\"f\"; filename=\"özel not.txt\"\r\nContent-Type: text/plain"));
    assert!(body.contains("\r\n\r\ncontent of the file\r\n"));
    assert!(body.contains("name=\"t\"\r\n\r\nx\"y\r\n"));
    let folder = dir.path().file_name().unwrap().to_string_lossy();
    assert!(!body.contains(&*folder));
}

#[test]
fn other_sites_get_no_strict_cookies() {
    let _guard = SHARED.lock();
    let dir = TempDir::new();
    let (bank, log) = server("");
    let form = format!("<form method=post action={bank}/pay><button>Ode</button></form>");
    let (evil, _) = server(&form);
    let mut browser = Browser::start(dir.path(), Some(&format!("{bank}/login")));
    browser.go(&evil.replace("127.0.0.1", "localhost"));
    browser.click_row(0);
    let sent = sent(&log);
    let pay = sent.last().unwrap();
    assert_eq!((&*pay.method, &*pay.path), ("POST", "/pay"));
    assert_eq!(pay.cookie, "");
    assert_eq!(pay.origin, evil.replace("127.0.0.1", "localhost"));
    log_out(&bank);
}

#[test]
fn checks_before_sending() {
    let (dir, form) = (
        TempDir::new(),
        "<form action=/go><input name=mail type=email required><button>Git</button></form>",
    );
    let (site, log) = server(form);
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.click_row(1);
    assert!(sent(&log).is_empty());
    browser.picture("form-check.png");
    // The field with the mistake has the focus now.
    assert_eq!(browser.wants(), Wants::Text);
    browser.type_text("a@b.test");
    browser.press(NONE, "Enter");
    assert_eq!(paths(&log), ["GET /go?mail=a%40b.test"]);
}

#[test]
fn uses_lists_labels_and_groups() {
    let (dir, form) = (
        TempDir::new(),
        "<form action=/go><select name=s><option value=1>Bir<option value=2>İki\
         <optgroup label=Grup><option value=3 disabled>Üç<option value=4>Dört</optgroup></select>\
         <label for=c>Kutu</label><input type=checkbox id=c name=c>\
         <input type=radio name=r value=a checked><input type=radio name=r value=b>\
         <textarea name=t></textarea><button formaction=/other name=b value=x>Git</button></form>",
    );
    let (site, log) = server(form);
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.click_row(0);
    browser.picture("form-list.png");
    browser.press(NONE, "Down");
    browser.press(NONE, "Down");
    browser.press(NONE, "Enter");
    browser.click_row(1);
    browser.click_row(3);
    browser.press(NONE, "Down");
    browser.click_row(5);
    browser.type_text("a");
    browser.press(NONE, "Enter");
    browser.type_text("b");
    browser.press(CTRL, "a");
    browser.press(NONE, "Backspace");
    browser.type_text("c d");
    browser.press(CTRL, "z");
    browser.picture("form-controls.png");
    browser.press(CTRL, "y");
    browser.click_row(6);
    assert_eq!(paths(&log), ["GET /other?s=4&c=on&r=b&t=c+d&b=x"]);
}

#[test]
fn opens_a_new_tab_if_wanted() {
    let (dir, form) = (
        TempDir::new(),
        "<form action=/new method=post target=_blank><button>Git</button></form>",
    );
    let (site, log) = server(form);
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.click_row(0);
    assert_eq!(browser.app.tabs.list().len(), 2);
    assert_eq!(browser.address(), format!("{site}/new"));
    assert_eq!(browser.title(), "POST /new");
    assert_eq!(sent_posts(&log), 1);
}

fn submission(url: &str) -> Submission {
    Submission {
        save: None,
        url: url.into(),
        post: true,
        encoding: Encoding::Url,
        entries: Some(vec![Entry {
            name: "a".into(),
            value: Value::Text(b"1".to_vec()),
        }]),
        new_tab: false,
        secret: false,
    }
}

#[test]
fn a_page_without_scripts_sends_nothing_on_its_own() {
    let (site, log) = server("<p>nothing");
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), Some(&site));
    let wish = |browser: &mut Browser, url: &str| {
        let loaded = browser.app.tabs.current_mut().loaded.as_mut().unwrap();
        loaded.scripts = false;
        loaded.wish(submission(url));
        browser.app.follow_wishes();
        browser.settle();
    };
    wish(&mut browser, &format!("{site}/x"));
    assert!(sent(&log).is_empty());
    // A click counts once, and only for web addresses.
    browser.click_row(5);
    wish(&mut browser, "file:///C:/Windows/win.ini");
    wish(&mut browser, &format!("{site}/x"));
    assert!(sent(&log).is_empty());
    browser.click_row(5);
    wish(&mut browser, &format!("{site}/x"));
    assert_eq!(paths(&log), ["POST /x"]);
}

#[test]
fn warns_before_sending_without_protection() {
    let (site, log) = server("<p>nothing");
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.click_row(5);
    let loaded = browser.app.tabs.current_mut().loaded.as_mut().unwrap();
    loaded.url.set_scheme("https").unwrap();
    loaded.wish(submission(&format!("{site}/x")));
    browser.app.follow_wishes();
    assert!(browser.find(strings().send_anyway).is_some());
    browser.picture("form-insecure.png");
    assert!(sent(&log).is_empty());
    browser.click_on(strings().send_anyway);
    assert_eq!(paths(&log), ["POST /x"]);
}

#[test]
fn keys_go_to_the_page_only_when_it_wants_them() {
    let lines = "<p>line".repeat(200);
    let (site, _) = server(&format!("<input name=a>{lines}"));
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.press(NONE, "Space");
    assert!(browser.app.tabs.current().scroll > 0.0);
    browser.app.scroll_to(0.0);
    browser.click_row(0);
    browser.press(NONE, "Space");
    browser.press(NONE, "Down");
    assert_eq!(browser.app.tabs.current().scroll, 0.0);
    // The address bar takes the keys away.
    browser.press(CTRL, "l");
    browser.type_text("x");
    assert_eq!(browser.app.address.text(), "x");
}

/// Nobody can have the address of the form, so nothing leaves the computer.
#[test]
fn a_strict_site_shows_its_warning_before_a_form_goes_out() {
    if !super::shields::alone() {
        return;
    }
    let (text, dir) = (strings(), TempDir::new());
    let (site, _) = server("<p>nothing");
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.app.act(Action::Set(Settings {
        https: fang_shields::Https::Strict,
        ..browser.app.settings
    }));
    browser.click_row(5);
    let loaded = browser.app.tabs.current_mut().loaded.as_mut().unwrap();
    loaded.url.set_scheme("https").unwrap();
    loaded.wish(submission("http://240.0.0.1/x"));
    browser.app.follow_wishes();
    browser.click_on(text.send_anyway);
    // The form asked once. This page is about the site.
    assert!(matches!(browser.app.overlay, Overlay::None));
    let notice = browser.app.problem().unwrap();
    assert_eq!(notice.buttons, [text.go_back, text.continue_insecure]);
    assert!(browser.app.tabs.current().would_send(), "it is still there");
    // Nothing goes out on its own.
    browser.press(NONE, "F5");
    assert!(browser.find(text.send_again).is_some());
    browser.click_on(text.cancel);
    browser.app.press_notice_button(1);
    browser.settle();
    // It was sent without another question, but nobody is there.
    assert!(matches!(browser.app.overlay, Overlay::None));
    let page = browser.app.tabs.current().loaded.as_ref().unwrap();
    let problem = page.problem.as_ref();
    assert!(
        matches!(problem, Some(crate::page::Problem::Load(_))),
        "{problem:?}"
    );
}

#[test]
fn the_shields_note_no_password() {
    if !super::shields::alone() {
        return;
    }
    let dir = TempDir::new();
    let form = "<form action=/in><input name=p type=password></form>";
    let (site, log) = server(form);
    let mut browser = Browser::start(dir.path(), Some(&site));
    let shields = Loader::shared().shields();
    shields.load(["/in?$document\n".to_owned()]).unwrap();
    let mut settings = browser.app.settings;
    settings.blocking = fang_shields::Blocking::Aggressive;
    browser.app.act(Action::Set(settings));
    browser.click_row(0);
    browser.type_text("parolam");
    browser.press(NONE, "Enter");
    assert!(sent(&log).is_empty(), "the page is blocked");
    let page = browser.app.tabs.current().loaded.as_ref().unwrap();
    assert_eq!(page.log.entries()[0].address, format!("{site}/"));
    assert!(!format!("{:?}", page.log).contains("parolam"));
    // Rules for the site are only kept for its host.
    browser.app.open_shields();
    let off = crate::app::shields::Do::Toggle(crate::app::shields::Switch::Shields);
    browser.app.act(Action::Shields(off));
    browser.settle();
    let sites = shields.sites();
    assert_eq!(sites.len(), 1);
    assert_eq!(sites[0].0, "127.0.0.1");
    browser.close();
    assert_nothing_kept(&dir, "parolam");
}

#[test]
fn the_wheel_scrolls_the_box_under_the_mouse() {
    let page = "<style>nav { height: 100px; width: 200px; overflow: auto } nav a { display: \
        block; height: 100px } header { position: fixed; top: 0; right: 0 }</style>\
        <nav><a href='/one'>one</a><a href='/two'>two</a><a href='/three'>three</a></nav>\
        <header>x</header><p style='height: 3000px'>";
    let (dir, (site, _)) = (TempDir::new(), server(page));
    let mut browser = Browser::start(dir.path(), Some(&site));
    let (x, y) = (12.0, browser.app.top() + 50.0);
    let link = |browser: &mut Browser, (x, y): (f32, f32), steps: f32| {
        browser.app.mouse_moved(x, y);
        browser.settle();
        browser.app.wheel(steps);
        browser.settle();
        let link = browser.app.link().map(|link| link.path().to_string());
        link.unwrap_or_default()
    };
    assert_eq!(link(&mut browser, (x, y), 0.0), "/one");
    assert_eq!(link(&mut browser, (x, y), -1.0), "/two");
    assert_eq!(link(&mut browser, (x, y), -1.0), "/three");
    assert_eq!(browser.app.tabs.current().scroll, 0.0);
    // At its end the page goes on. Small steps are shown at once.
    link(&mut browser, (x, y), -0.2);
    assert_eq!(browser.app.tabs.current().scroll, 20.0);
}
