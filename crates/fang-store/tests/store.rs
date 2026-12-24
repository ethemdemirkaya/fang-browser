mod common;

use common::{TempDir, open};
use fang_store::*;

const ALL: std::ops::Range<Time> = 0..Time::MAX;
const DAY: Time = 86_400_000;

fn urls(visits: &[Visit]) -> Vec<&str> {
    visits.iter().map(|visit| visit.url.as_str()).collect()
}

#[test]
fn keeps_and_searches_history() {
    let dir = TempDir::new();
    let mut store = open(&dir);
    let ist = "https://tr.example.org/wiki/%C4%B0stanbul";
    assert!(store.add_visit(ist, "", 1, false).unwrap());
    store
        .set_title(ist, "ISPARTA ve İstanbul Şehirleri")
        .unwrap();
    store
        .add_visit("https://b.example/100%", "Bee", 2, true)
        .unwrap();
    // No title must not remove the one we have.
    store.add_visit(ist, "", 3, false).unwrap();
    for skipped in ["data:text/html,x", "about:blank", "fang://ayarlar", ""] {
        assert!(!store.add_visit(skipped, "", 4, false).unwrap());
    }
    drop(store);

    let mut store = open(&dir);
    let find = |store: &Store, text: &str| store.history(text, ALL, 0, 100).unwrap();
    assert_eq!(
        urls(&find(&store, "")),
        [ist, "https://b.example/100%", ist]
    );
    for text in [
        "ısparta",
        "isparta",
        "ISTANBUL sehir",
        "şehirleri org/wiki",
        "wiki/ist",
    ] {
        assert_eq!(find(&store, text).len(), 2, "{text}");
    }
    assert!(find(&store, "%").iter().all(|visit| visit.title == "Bee"));
    assert!(find(&store, "' OR 1=1 --").is_empty());
    assert_eq!(store.history("", 2..3, 0, 9).unwrap().len(), 1);
    assert_eq!(store.history("", ALL, 1, 1).unwrap()[0].time, 2);

    let newest = find(&store, "")[0].id;
    store.delete_visit(newest).unwrap();
    store.delete_visit(12345).unwrap();
    assert_eq!(find(&store, "istanbul").len(), 1);
    store.delete_history(0..2).unwrap();
    assert!(find(&store, "istanbul").is_empty());
    store.delete_page("https://b.example/100%").unwrap();
    assert!(find(&store, "").is_empty());
}

#[test]
fn removes_passwords_from_addresses() {
    let mut store = Store::private().unwrap();
    let secret = "https://me:hunter2@a.example/x";
    store.add_visit(secret, "", 1, false).unwrap();
    store.add_bookmark(OTHER, "a", Some(secret), 1).unwrap();
    assert_eq!(
        store.history("", ALL, 0, 9).unwrap()[0].url,
        "https://a.example/x"
    );
    assert_eq!(
        store.bookmarks(OTHER).unwrap()[0].url.as_deref(),
        Some("https://a.example/x")
    );
    assert!(store.find_bookmark(secret).unwrap().is_some());
}

#[test]
fn expires_old_history() {
    let mut store = Store::private().unwrap();
    let today = 200 * DAY;
    store
        .add_visit("https://old.example/", "", today - 91 * DAY, false)
        .unwrap();
    store
        .add_visit("https://new.example/", "", today - 89 * DAY, false)
        .unwrap();
    store.set_setting(&keys::HISTORY_DAYS, &0).unwrap();
    store.expire_history(today).unwrap();
    assert_eq!(store.history("", ALL, 0, 9).unwrap().len(), 2);
    store.reset_setting(&keys::HISTORY_DAYS).unwrap();
    store.expire_history(today).unwrap();
    assert_eq!(
        urls(&store.history("", ALL, 0, 9).unwrap()),
        ["https://new.example/"]
    );
}

#[test]
fn restores_the_session() {
    let dir = TempDir::new();
    let mut store = open(&dir);
    assert_eq!(store.begin_session().unwrap(), LastSession::default());
    let tab = |url: &str, scroll| Tab {
        url: url.into(),
        title: "Başlık".into(),
        scroll,
        pinned: scroll > 0.0,
    };
    let windows = [
        Window {
            active: 1,
            x: -8,
            y: 20,
            width: 800,
            height: 600,
            maximized: true,
            tabs: vec![tab("https://a.example/", 0.0), tab("about:blank", 1234.5)],
        },
        Window {
            tabs: vec![tab("https://b.example/", 3.0)],
            ..Window::default()
        },
    ];
    let file = NewDownload {
        url: "https://a.example/f.zip",
        path: "C:/f.zip".as_ref(),
        total: Some(100),
        started: 5,
        validator: "\"etag\"",
        source: "https://user:pass@a.example/",
        once: true,
    };
    let id = store.add_download(&file).unwrap();
    store.save_session(&[Window::default()]).unwrap();
    store.save_session(&windows).unwrap();
    // Closed without `end_session`, like after a crash.
    drop(store);

    let mut store = open(&dir);
    let last = store.begin_session().unwrap();
    assert!(last.crashed);
    assert_eq!(last.windows, windows);
    let list = store.downloads().unwrap();
    assert_eq!(list[0].state, DownloadState::Interrupted);
    assert_eq!(
        (list[0].total, list[0].validator.as_str()),
        (Some(100), "\"etag\"")
    );
    assert_eq!(
        (&*list[0].source, list[0].once),
        ("https://a.example/", true)
    );
    let mut done = list[0].clone();
    (done.state, done.received, done.total) = (DownloadState::Asks, 100, None);
    (done.path, done.validator) = ("C:/g.zip".into(), String::new());
    store.update_download(&done).unwrap();
    store.end_session().unwrap();
    drop(store);

    let mut store = open(&dir);
    assert!(!store.begin_session().unwrap().crashed);
    assert_eq!(store.downloads().unwrap(), [done]);
    store.remove_download(id).unwrap();
    assert!(store.downloads().unwrap().is_empty());

    let odd = Tab {
        url: "data:,".to_owned() + &"x".repeat(100_000),
        scroll: f64::NAN,
        ..Tab::default()
    };
    let window = Window {
        active: 7,
        tabs: vec![odd],
        ..Window::default()
    };
    store.save_session(&[window]).unwrap();
    let window = &store.begin_session().unwrap().windows[0];
    assert_eq!(
        (window.active, window.tabs[0].url.as_str()),
        (0, "about:blank")
    );
}

#[test]
fn remembers_choices_per_site() {
    let mut store = Store::private().unwrap();
    let site = "https://a.example/page?x";
    let get = |store: &Store, url: &str| store.permission(url, Permission::Camera).unwrap();
    assert_eq!(get(&store, site), Decision::Ask);
    store
        .set_permission(site, Permission::Camera, Decision::Allow, 1)
        .unwrap();
    assert_eq!(get(&store, "https://a.example/other"), Decision::Allow);
    for other in [
        "http://a.example/",
        "https://a.example:8443/",
        "https://b.a.example/",
    ] {
        assert_eq!(get(&store, other), Decision::Ask, "{other}");
    }
    assert_eq!(
        store.permission(site, Permission::Microphone).unwrap(),
        Decision::Ask
    );
    store
        .set_permission(site, Permission::Camera, Decision::Ask, 1)
        .unwrap();
    assert!(store.sites().unwrap().is_empty());
    let nowhere = store.set_permission("data:,x", Permission::Camera, Decision::Allow, 1);
    assert!(matches!(nowhere, Err(Error::Invalid(_))));

    store.set_setting(&keys::ZOOM, &110).unwrap();
    store.set_zoom(site, Some(9999), 1).unwrap();
    assert_eq!(store.zoom("http://a.example/").unwrap(), 500);
    assert_eq!(store.zoom("about:blank").unwrap(), 110);
    store.set_zoom(site, None, 1).unwrap();
    assert_eq!(store.zoom(site).unwrap(), 110);

    store
        .set_site_setting(site, "shields", Some("off"), 1)
        .unwrap();
    assert_eq!(
        store.site_setting(site, "shields").unwrap().as_deref(),
        Some("off")
    );
}

#[test]
fn two_windows_can_share_a_profile() {
    let dir = TempDir::new();
    let mut first = open(&dir);
    let mut second = open(&dir);
    first.add_visit("https://a.example/", "", 1, false).unwrap();
    second
        .add_visit("https://b.example/", "", 2, false)
        .unwrap();
    assert_eq!(first.history("", ALL, 0, 9).unwrap().len(), 2);
    second.delete_history(ALL).unwrap();
    assert!(first.history("", ALL, 0, 9).unwrap().is_empty());
}

#[test]
fn profile_folder_takes_only_plain_names() {
    for bad in ["", "..", "a/b", "a\\b", "C:", "a.b", " a", "a\0"] {
        assert_eq!(profile_dir(bad), None, "{bad:?}");
    }
    if let Some(path) = profile_dir("İş 2") {
        assert!(path.ends_with("Fang/İş 2"));
    }
}

#[test]
fn tells_the_local_time_of_visits() {
    let dir = TempDir::new();
    let mut store = open(&dir);
    let time = 1_800_000_000_000;
    store
        .add_visit("https://a.example/", "", time, false)
        .unwrap();
    let visit = store.history("", ALL, 0, 1).unwrap().remove(0);
    assert_eq!(visit.local, store.local_time(time).unwrap());
    // No place is more than 14 hours away from UTC, and all are whole quarters.
    assert!((visit.local - time).abs() <= 14 * 3_600_000);
    assert_eq!((visit.local - time) % 900_000, 0);
}
