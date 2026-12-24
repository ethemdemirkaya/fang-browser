//! What a private window does with the profile while another process has it.

mod common;

use common::{TempDir, open};
use fang_store::*;

const SITE: &str = "https://a.example/";

#[test]
fn a_private_window_takes_over_choices_but_no_traces() {
    let dir = TempDir::new();
    let mut store = open(&dir);
    store.begin_session().unwrap();
    store.add_visit(SITE, "visited", now(), true).unwrap();
    store.hide_top_site("hidden.example").unwrap();
    store.set_setting(&keys::HISTORY_DAYS, &7).unwrap();
    store.set_setting(&keys::BLOCKED, &99).unwrap();
    let own = store
        .add_search_engine("Wiki", "w", "https://w.example/?q=%s")
        .unwrap();
    store.set_setting(&keys::PRIVATE_ENGINE, &own).unwrap();
    store.set_zoom(SITE, Some(150), 1).unwrap();
    store.set_shields("a.example", Some("off"), 1).unwrap();
    store.set_awake(SITE, true, 1).unwrap();
    store
        .set_permission(SITE, Permission::Camera, Decision::Allow, 1)
        .unwrap();

    let mut private = Store::private().unwrap();
    for _ in 0..2 {
        private.adopt(&Store::visit(dir.path()).unwrap()).unwrap();
    }
    assert_eq!(private.setting(&keys::HISTORY_DAYS).unwrap(), 7);
    let engines = private.search_engines().unwrap();
    assert_eq!(engines, store.search_engines().unwrap());
    assert_eq!(engines.list[engines.private].id, own);
    assert_ne!(engines.chosen, engines.private);
    let names: Vec<_> = private.sites().unwrap();
    let names: Vec<_> = names.iter().map(|(_, name, _)| name.as_str()).collect();
    assert_eq!(names, ["awake", "shields", "zoom"]);
    let camera = private.permission(SITE, Permission::Camera).unwrap();
    assert_eq!(camera, Decision::Ask);

    assert_eq!(private.setting(&keys::BLOCKED).unwrap(), 0);
    assert_eq!(private.setting(&keys::START_HIDDEN).unwrap(), "");
    assert!(private.history("", 0..Time::MAX, 0, 9).unwrap().is_empty());
    assert!(!private.begin_session().unwrap().crashed);
}

#[test]
fn a_visit_changes_only_what_it_should() {
    let dir = TempDir::new();
    // Nothing is created, repaired or replaced.
    assert!(Store::visit(dir.path()).is_err());
    assert!(dir.files().is_empty());
    std::fs::write(dir.path().join("fang.db"), "x".repeat(9000)).unwrap();
    assert!(Store::visit(dir.path()).is_err());
    assert_eq!(dir.files(), ["fang.db"]);
    std::fs::remove_file(dir.path().join("fang.db")).unwrap();

    let mut store = open(&dir);
    store.begin_session().unwrap();
    store.add_visit(SITE, "", now(), true).unwrap();
    assert!(!store.changed_elsewhere().unwrap());
    let mut visit = Store::visit(dir.path()).unwrap();
    assert!(!visit.is_private());
    visit
        .add_bookmark(TOOLBAR, "kept", Some("https://b.example/"), 1)
        .unwrap();
    // The bookmark is offered, the history is not.
    let found = visit.suggest_bookmarks("example", now(), 9).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(visit.suggest("example", now(), 9).unwrap().len(), 2);
    drop(visit);
    assert!(store.changed_elsewhere().unwrap());
    assert!(!store.changed_elsewhere().unwrap());
    assert_eq!(store.bookmarks(TOOLBAR).unwrap().len(), 1);
    // A delete still removes the last traces while both have the file.
    let mut visit = Store::visit(dir.path()).unwrap();
    let id = visit.find_bookmark("https://b.example/").unwrap().unwrap();
    visit.remove_bookmark(id).unwrap();
    drop(visit);
    let last = open(&dir).begin_session().unwrap();
    assert!(
        last.crashed,
        "a visit does not end the session of the other"
    );
}

#[test]
fn an_older_or_newer_profile_is_left_alone() {
    let dir = TempDir::new();
    drop(open(&dir));
    let path = dir.path().join("fang.db");
    for version in [1, 1000] {
        let db = rusqlite::Connection::open(&path).unwrap();
        db.pragma_update(None, "user_version", version).unwrap();
        drop(db);
        assert!(Store::visit(dir.path()).is_err(), "{version}");
        let db = rusqlite::Connection::open(&path).unwrap();
        let left: i32 = db
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(left, version);
    }
}
