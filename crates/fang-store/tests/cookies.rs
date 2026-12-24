mod common;

use common::{TempDir, open};
use fang_store::{Clear, Cookie, SameSite, Store};
use std::fs;

fn cookie(name: &str, value: &str, created: i64) -> Cookie {
    Cookie {
        name: name.into(),
        value: value.into(),
        domain: "a.example".into(),
        host_only: true,
        path: "/".into(),
        secure: true,
        http_only: false,
        same_site: SameSite::Lax,
        expires: 5_000,
        created,
        partition: Some("https://b.example".into()),
    }
}

fn names(store: &Store) -> Vec<String> {
    let cookies = store.cookies().unwrap().into_iter();
    let mut names: Vec<_> = cookies.map(|cookie| cookie.name).collect();
    names.sort();
    names
}

#[test]
fn keeps_cookies_in_step() {
    let dir = TempDir::new();
    let mut store = open(&dir);
    let strict = Cookie {
        same_site: SameSite::Strict,
        partition: None,
        ..cookie("c", "\u{ff}ü", 1)
    };
    let all = vec![cookie("a", "1", 1), cookie("b", "1", 1), strict.clone()];
    store.save_cookies(all).unwrap();
    // "a" changes and "b" is gone.
    store
        .save_cookies(vec![cookie("a", "2", 1), strict.clone()])
        .unwrap();
    drop(store);
    let mut saved = open(&dir).cookies().unwrap();
    saved.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(saved, [cookie("a", "2", 1), strict]);
}

#[test]
fn clears_cookies_by_time() {
    let dir = TempDir::new();
    let mut store = open(&dir);
    let all = vec![cookie("old", "x", 10), cookie("new", "sekret", 20)];
    store.save_cookies(all).unwrap();
    let what = Clear {
        cookies: true,
        ..Clear::default()
    };
    // In milliseconds, and in the middle of a second.
    store.clear(what, 20_500..i64::MAX).unwrap();
    assert_eq!(names(&store), ["old"]);
    for file in dir.files() {
        let bytes = fs::read(dir.path().join(&file)).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("sekret"));
    }
}

#[test]
fn upgrades_an_older_profile() {
    let dir = TempDir::new();
    let mut store = open(&dir);
    store.add_visit("https://a.example/", "", 1, false).unwrap();
    drop(store);
    let db = rusqlite::Connection::open(dir.path().join("fang.db")).unwrap();
    db.execute_batch(
        "DROP TABLE cookies; DROP TABLE icons; DROP TABLE secure_hosts;
         ALTER TABLE downloads DROP COLUMN source; ALTER TABLE downloads DROP COLUMN once;
         PRAGMA user_version = 1;",
    )
    .unwrap();
    drop(db);
    let store = open(&dir);
    assert!(store.cookies().unwrap().is_empty());
    assert_eq!(store.history("", 0..9, 0, 9).unwrap().len(), 1);
}
