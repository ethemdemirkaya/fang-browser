//! What scripts of pages may do to the window.

use super::*;
use crate::test::{Asked, serve_all};
use std::sync::atomic::{AtomicU32, Ordering};

/// A site where every address has its own page.
fn site(page: impl Fn(&str) -> String + Send + Sync + 'static) -> String {
    serve_all(move |asked: &Asked| {
        let head = "200 OK\r\nContent-Type: text/html; charset=utf-8";
        (head.into(), page(&asked.path))
    })
}

impl Browser {
    /// Handles events until `done`.
    fn wait_for(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let end = Instant::now() + LONG;
        while !done(&self.app) {
            assert!(Instant::now() < end, "{what}");
            self.settle();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_for_title(&mut self, title: &str) {
        self.wait_for(title, |app| app.tabs.current().title() == Some(title));
    }
}

const STYLE: &str = "<style>body{margin:0}a,button{display:block;width:300px;height:30px}</style>";

fn row(browser: &Browser, row: u8) -> (f32, f32) {
    (20.0, browser.app.top() + 15.0 + 30.0 * f32::from(row))
}

#[test]
fn scripts_go_on_without_a_step_in_the_history() {
    let site = site(|path| match path {
        "/a" => "<title>a</title><script>location.href = '/b'</script>".into(),
        path => format!("<title>{path}</title><p>text"),
    });
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), Some(&format!("{site}/a")));
    browser.wait_for_title("/b");
    // The way back would only lead here again.
    assert!(!browser.app.tabs.current().can_travel(false));
}

#[test]
fn a_click_makes_a_step_in_the_history() {
    let site = site(|path| match path {
        "/" => format!(
            "<title>first</title>{STYLE}<button onclick=\"location.assign('/b')\">go</button>"
        ),
        path => format!("<title>{path}</title><p>text"),
    });
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.click(row(&browser, 0), Button::Left);
    browser.wait_for_title("/b");
    browser.app.travel(false);
    browser.wait_for_title("first");
}

#[test]
fn pages_do_not_send_each_other_around_without_end() {
    let asked = Arc::new(AtomicU32::new(0));
    let count = asked.clone();
    let site = site(move |path| {
        if path == "/favicon.ico" {
            return String::new();
        }
        let next = count.fetch_add(1, Ordering::SeqCst) + 1;
        format!("<title>x</title><p>x<script>location.replace('/{next}')</script>")
    });
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.wait_for("no page", |_| asked.load(Ordering::SeqCst) >= 11);
    for _ in 0..20 {
        browser.settle();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(asked.load(Ordering::SeqCst), 11);
}

#[test]
fn windows_open_only_after_a_click() {
    let site = site(|path| match path {
        "/" => format!(
            "<title>first</title>{STYLE}<button onclick=\"window.open('/b');window.open('/c')\">\
             go</button><script>window.open('/a'); document.title = 'ready'</script>"
        ),
        path => format!("<title>{path}</title><p>text"),
    });
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.wait_for_title("ready");
    assert_eq!(browser.app.tabs.list().len(), 1);
    browser.click(row(&browser, 0), Button::Left);
    browser.settle();
    assert_eq!(browser.app.tabs.list().len(), 2);
}

#[test]
fn scripts_decide_about_links() {
    let site = site(|path| match path {
        "/" => format!(
            "<title>first</title>{STYLE}<a href=/no>one</a><a href=/yes>two</a><script>\
             document.querySelector('a').addEventListener('click', e => {{ e.preventDefault(); \
             document.title = 'prevented' }})</script>"
        ),
        path => format!("<title>{path}</title><p>text"),
    });
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.click(row(&browser, 0), Button::Left);
    browser.wait_for_title("prevented");
    browser.click(row(&browser, 1), Button::Left);
    browser.wait_for_title("/yes");
}

#[test]
fn a_tab_in_the_background_follows_its_scripts() {
    let site = site(|path| match path {
        "/" => format!("<title>first</title>{STYLE}<a href=/a>one</a>"),
        "/a" => "<title>a</title><script>location.replace('/b')</script>".into(),
        path => format!("<title>{path}</title><p>text"),
    });
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.click(row(&browser, 0), Button::Middle);
    browser.wait_for("no page", |app| {
        app.tabs.list().get(1).and_then(Tab::title) == Some("/b")
    });
    assert_eq!(browser.app.tabs.current().title(), Some("first"));
}

#[test]
fn scripts_scroll_the_page() {
    let page = "<title>-</title><div id=a style=height:5000px>text</div><p id=b>end<script>\
                onscroll = () => document.title = 'at ' + scrollY;\
                onload = () => scrollTo(0, 700)</script>";
    let site = site(move |_| page.into());
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.wait_for_title("at 700");
    assert_eq!(browser.app.tabs.current().scroll, 700.0);
}

#[test]
fn files_without_a_click_are_offered_once_and_with_a_question() {
    let mut tab = Tab::default();
    tab.shown = Some(3);
    let mut files = |visible| {
        tab.limit_files(visible);
        std::mem::take(&mut tab.files)
    };
    assert!(files(false) == Files::Refuse);
    assert!(files(true) == Files::Ask);
    assert!(files(true) == Files::Refuse);
}

#[test]
fn the_switch_turns_scripts_off() {
    if !super::shields::alone() {
        return;
    }
    let page = "<title>off</title><script>document.title = 'on'</script><p>text";
    let site = site(move |_| page.into());
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.wait_for_title("on");
    let settings = Settings {
        no_scripts: true,
        ..browser.app.settings
    };
    browser.app.act(Action::Set(settings));
    browser.press(ModifiersState::empty(), "F5");
    browser.wait_for_title("off");
}
