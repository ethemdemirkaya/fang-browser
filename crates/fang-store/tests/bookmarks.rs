use fang_store::*;

#[test]
fn orders_bookmarks() {
    let mut store = Store::private().unwrap();
    let a = store
        .add_bookmark(TOOLBAR, "a", Some("https://a.example/"), 1)
        .unwrap();
    let folder = store.add_bookmark(TOOLBAR, "folder", None, 2).unwrap();
    let sub = store.add_bookmark(folder, "sub", None, 3).unwrap();
    let b = store
        .add_bookmark(sub, "b", Some("https://b.example/"), 4)
        .unwrap();
    let ids = |store: &Store, folder| -> Vec<i64> {
        store
            .bookmarks(folder)
            .unwrap()
            .iter()
            .map(|b| b.id)
            .collect()
    };
    store.move_bookmark(b, TOOLBAR, 1).unwrap();
    assert_eq!(ids(&store, TOOLBAR), [a, b, folder]);
    store.move_bookmark(a, TOOLBAR, 99).unwrap();
    assert_eq!(ids(&store, TOOLBAR), [b, folder, a]);

    for (id, folder) in [
        (folder, folder),
        (folder, sub),
        (TOOLBAR, sub),
        (a, b),
        (a, 999),
    ] {
        assert!(matches!(
            store.move_bookmark(id, folder, 0),
            Err(Error::Invalid(_))
        ));
    }
    assert!(store.add_bookmark(a, "x", None, 1).is_err());
    assert!(store.remove_bookmark(TOOLBAR).is_err());

    store
        .edit_bookmark(b, "Çay", Some("https://tea.example/"))
        .unwrap();
    assert!(
        store
            .edit_bookmark(folder, "x", Some("https://x.example"))
            .is_err()
    );
    assert_eq!(
        store.find_bookmark("https://tea.example/").unwrap(),
        Some(b)
    );
    store.move_bookmark(b, sub, 0).unwrap();
    store.remove_bookmark(folder).unwrap();
    assert_eq!(ids(&store, TOOLBAR), [a]);
    assert_eq!(store.find_bookmark("https://tea.example/").unwrap(), None);
}

#[test]
fn exports_and_imports_bookmarks() {
    let mut store = Store::private().unwrap();
    let folder = store
        .add_bookmark(TOOLBAR, "Çay & <Kahve>", None, 5000)
        .unwrap();
    let url = "https://a.example/?a=1&b=\"2\"";
    store
        .add_bookmark(folder, "\"A\"", Some(url), 6000)
        .unwrap();
    store
        .add_bookmark(TOOLBAR, "after", Some("https://c.example/"), 7000)
        .unwrap();
    store
        .add_bookmark(OTHER, "", Some("https://b.example/"), 8000)
        .unwrap();
    let html = store.export_bookmarks().unwrap();

    let mut copy = Store::private().unwrap();
    assert_eq!(copy.import_bookmarks(&html).unwrap(), 3);
    assert_eq!(copy.export_bookmarks().unwrap(), html);
    let bar = copy.bookmarks(TOOLBAR).unwrap();
    assert_eq!(bar[0].title, "Çay & <Kahve>");
    let inside = &copy.bookmarks(bar[0].id).unwrap()[0];
    assert_eq!((inside.url.as_deref(), inside.added), (Some(url), 6000));

    assert_eq!(copy.import_bookmarks("not a bookmark file").unwrap(), 0);
}

#[test]
fn lists_folders_and_finds_bookmarks() {
    let mut store = Store::private().unwrap();
    let outer = store.add_bookmark(TOOLBAR, "Dış", None, 1).unwrap();
    let last = store.add_bookmark(TOOLBAR, "Son", None, 1).unwrap();
    let inner = store.add_bookmark(outer, "İç", None, 1).unwrap();
    let url = "https://a.example/";
    let page = store.add_bookmark(inner, "Işık", Some(url), 2).unwrap();
    let folders: Vec<_> = store
        .folders()
        .unwrap()
        .into_iter()
        .map(|folder| (folder.id, folder.depth))
        .collect();
    let want = [(TOOLBAR, 0), (outer, 1), (inner, 2), (last, 1), (OTHER, 0)];
    assert_eq!(folders, want);

    let (bookmark, folder) = store.bookmark(page).unwrap().unwrap();
    assert_eq!((bookmark.title.as_str(), folder), ("Işık", inner));
    assert_eq!(store.bookmark(TOOLBAR).unwrap(), None);
    assert_eq!(store.bookmark(999).unwrap(), None);

    let find = |text: &str| store.search_bookmarks(text, 10).unwrap();
    assert_eq!(find("ISIK a.ex"), [bookmark]);
    assert_eq!(find("").len(), 1);
    assert!(find("iç").is_empty());
}
