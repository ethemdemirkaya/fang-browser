//! Private windows: what they show and what stays. That nothing else stays after a real process
//! has ended is tested in `tests/private.rs`.

use super::*;
use crate::test::{serve_all, traces};
use fang_store::Time;
use std::time::SystemTime;

const NONE: ModifiersState = ModifiersState::empty();

fn before() -> SystemTime {
    SystemTime::now() - Duration::from_secs(2)
}

#[test]
fn only_bookmarks_stay() {
    let _guard = SHARED.lock();
    let (dir, since) = (TempDir::new(), before());
    let site = serve(|path| {
        let color = if path.ends_with(".svg") { "red" } else { "" };
        match color {
            "" => format!("!<title>baslik-gizli-71</title><h1>{path}</h1>"),
            _ => "<svg xmlns='http://www.w3.org/2000/svg'/>".into(),
        }
    });
    let mut normal = Browser::start(dir.path(), None);
    normal.go(&format!("{site}/acik"));
    normal.close();
    let was = store(&dir).begin_session().unwrap();
    store(&dir).end_session().unwrap();

    for crash in [false, true] {
        let mut browser = Browser::start_private(dir.path());
        let secret = format!("{site}/adres-gizli-71");
        browser.go(&secret);
        assert_eq!(browser.address(), secret);
        browser.app.set_zoom(150);
        browser.app.act(Action::KeepAwake(0));
        browser.click_button(Hit::Shields);
        browser.app.do_shields(Do::Toggle(shields_switch()));
        browser.settle();
        browser.press(CTRL, "t");
        browser.type_text("yazi-gizli-71");
        browser.press(CTRL, "w");
        browser.press(CTRL, "h");
        assert!(browser.find(strings().private_history).is_some());
        assert!(browser.find(strings().clear_data).is_none());
        // Nothing waits to be saved.
        assert_eq!(browser.app.save_at, None);
        browser.app.save();
        match crash {
            true => browser.app.worker.finish(),
            false => browser.close(),
        }
        Loader::shared()
            .shields()
            .set_site_rules("127.0.0.1", fang_shields::SiteRules::default());
        let words = ["adres-gizli-71", "yazi-gizli-71"];
        let found = traces(&[dir.path()], since, &words);
        assert!(found.is_empty(), "{found:?}");
        let mut store = store(&dir);
        assert!(store.sites().unwrap().is_empty());
        assert_eq!(store.history("", 0..Time::MAX, 0, 9).unwrap().len(), 1);
        assert_eq!(store.begin_session().unwrap(), was, "crash: {crash}");
        store.end_session().unwrap();
    }

    let mut browser = Browser::start_private(dir.path());
    browser.go(&format!("{site}/saklanan"));
    browser.press(CTRL, "d");
    browser.press(NONE, "Enter");
    assert!(browser.app.current_mark().is_some());
    browser.app.worker.finish();
    let marks = store(&dir).bookmarks(fang_store::TOOLBAR).unwrap();
    assert_eq!(marks[0].url, Some(format!("{site}/saklanan")));
    // The search finds what is really there.
    assert!(!traces(&[dir.path()], since, &["/saklanan"]).is_empty());
}

fn shields_switch() -> super::super::shields::Switch {
    super::super::shields::Switch::Shields
}

#[test]
fn settings_change_only_on_purpose() {
    let _guard = SHARED.lock();
    let dir = TempDir::new();
    let site = site();
    {
        let mut store = store(&dir);
        store.set_setting(&keys::HISTORY_DAYS, &7).unwrap();
        store
            .set_setting(&keys::PRIVATE_ENGINE, &"duckduckgo".into())
            .unwrap();
        store.set_zoom(&site, Some(150), 1).unwrap();
    }
    let file = || std::fs::read(dir.path().join("fang.db")).unwrap();
    let untouched = file();
    let mut browser = Browser::start_private(dir.path());
    assert_eq!(browser.app.settings.history_days, 7);
    browser.go(&format!("{site}/a"));
    assert_eq!(
        browser.app.zoom_percent(),
        150,
        "rules of the profile count"
    );
    browser.app.focused();
    browser.settle();
    browser.close();
    assert!(file() == untouched, "nothing was written");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

    let mut browser = Browser::start_private(dir.path());
    let search = |browser: &Browser| browser.app.typed("x").map(String::from).unwrap();
    assert_eq!(search(&browser), "https://duckduckgo.com/?q=x");
    browser.app.resized((1100.0, 1400.0));
    browser.go("fang://settings");
    browser.app.act(Action::Chapter(Chapter::Search));
    browser.settle();
    browser.picture("private-settings.png");
    // The second list is the one for private windows.
    browser.click_on("Bing");
    assert_eq!(search(&browser), "https://www.bing.com/search?q=x");
    browser.app.set(Settings {
        clock: false,
        ..browser.app.settings
    });
    // The data of the other windows cannot be deleted by mistake.
    browser.app.act(Action::ClearData);
    assert!(matches!(browser.app.overlay, Overlay::None));
    assert_eq!(browser.notices(), 1);
    browser.close();
    let browser = Browser::start(dir.path(), None);
    assert!(!browser.app.settings.clock);
    assert_eq!(search(&browser), "https://search.brave.com/search?q=x");
    assert_eq!(browser.app.settings.history_days, 7);
}

#[test]
fn both_windows_follow_each_other() {
    let _guard = SHARED.lock();
    let dir = TempDir::new();
    let site = site();
    let mut normal = Browser::start(dir.path(), None);
    normal.go(&format!("{site}/gecmis"));
    let mut private = Browser::start_private(dir.path());
    private.go(&format!("{site}/isaretli"));
    private.press(CTRL, "d");
    private.press(NONE, "Enter");
    private.app.set(Settings {
        numbers: false,
        ..private.app.settings
    });
    private.settle();
    assert!(normal.app.bar.is_empty() && normal.app.settings.numbers);
    normal.app.focused();
    normal.settle();
    assert_eq!(normal.app.bar.len(), 1);
    assert!(!normal.app.settings.numbers);

    normal.app.act(Action::DeleteMark(normal.app.bar[0].id));
    normal.settle();
    normal.settle();
    private.app.focused();
    private.settle();
    assert!(private.app.bar.is_empty());

    // The history of the other window is not offered, bookmarks are.
    store_mark(&dir, "https://gecmis-isaret.test/");
    private.press(CTRL, "l");
    private.type_text("gecmis");
    assert!(private.find("gecmis-isaret.test").is_some());
    assert!(private.find("Sayfa /gecmis").is_none());
}

fn store_mark(dir: &TempDir, url: &str) {
    let mut store = Store::visit(dir.path()).unwrap();
    let folder = fang_store::OTHER;
    store.add_bookmark(folder, "", Some(url), 1).unwrap();
}

#[test]
fn sends_nothing_typed_by_default() {
    let _guard = SHARED.lock();
    let dir = TempDir::new();
    store(&dir)
        .set_setting(&keys::SEARCH_SUGGESTIONS, &true)
        .unwrap();
    let mut browser = Browser::start_private(dir.path());
    browser.type_text("hava");
    assert_eq!(browser.app.omnibox.ask_at(), None);
    browser.app.set(Settings {
        suggest_private: true,
        ..browser.app.settings
    });
    browser.type_text("x");
    assert!(browser.app.omnibox.ask_at().is_some());
}

#[test]
fn has_its_own_look() {
    let _guard = SHARED.lock();
    let dir = TempDir::new();
    let site = serve_all(|_| {
        let head = "200 OK\r\nContent-Type: text/html".to_owned();
        (head, "<title>Page</title><h1>Hello</h1>".into())
    });
    let mut browser = Browser::start_private(dir.path());
    let text = strings();
    for (index, size) in [(1100.0, 750.0), (420.0, 500.0)].into_iter().enumerate() {
        browser.app.resized(size);
        browser.app.edit_address();
        browser.settle();
        browser.picture(&format!("private-{index}.png"));
        for part in [text.private_title, text.private_does, text.private_does_not] {
            assert!(browser.find(part).is_some(), "{part}");
        }
        // Everything can be reached.
        let scrolls = browser.app.page_height() > browser.app.viewport().height;
        assert_eq!(scrolls, index == 1);
    }
    browser.app.resized((1100.0, 750.0));
    browser.app.act(Action::Focus(Focus::Search));
    browser.type_text("x");
    browser.picture("private-typing.png");
    browser.press(NONE, "Escape");
    browser.go(&site);
    let mine = browser.picture("private-page.png");
    browser.app.open_main_menu();
    assert!(browser.find(text.new_private).is_none() && browser.find(text.clear_data).is_none());
    browser.app.act(Action::Cancel);
    // Another private window is another tab here. Pages of the browser cannot be opened so.
    browser.press(CTRL | SHIFT, "n");
    browser.app.open_private(Url::parse(&site).ok());
    browser.settle();
    browser.app.open_private(Url::parse("fang://settings").ok());
    browser.settle();
    let site = format!("{site}/");
    assert_eq!(browser.addresses(), [&site, "", &site, ""]);
    browser.close();

    let mut normal = Browser::start(dir.path(), None);
    normal.app.resized((1100.0, 750.0));
    normal.go(&site);
    let other = normal.picture("private-not.png");
    assert_ne!(mine[600], other[600], "the strip of the tabs");
    normal.app.open_main_menu();
    let private = normal.find(text.new_private).unwrap();
    normal.picture("private-menu.png");
    // Tests cannot start the program, so there is a notice instead.
    normal.click(private, Button::Left);
    assert_eq!(normal.notices(), 1);
}

#[test]
fn works_without_a_usable_profile() {
    let _guard = SHARED.lock();
    let dir = TempDir::new();
    // Nobody has used this profile yet: it is made, so that a bookmark can stay.
    let browser = Browser::start_private(dir.path());
    assert_eq!(browser.notices(), 0);
    browser.close();
    assert!(!store(&dir).begin_session().unwrap().crashed);

    // Another process has just started with it, or it is from a newer Fang.
    let other = TempDir::new();
    let _lock = crate::instance::lock(other.path(), crate::instance::Kind::Normal);
    let mut browser = Browser::start_private(other.path());
    assert_eq!(browser.notices(), 1);
    browser.app.set(Settings {
        clock: false,
        ..browser.app.settings
    });
    let site = site();
    browser.go(&site);
    browser.press(CTRL, "d");
    browser.settle();
    assert!(browser.app.current_mark().is_some());
    assert_eq!(browser.notices(), 1);
    browser.close();
    assert_eq!(std::fs::read_dir(other.path()).unwrap().count(), 1);
}
