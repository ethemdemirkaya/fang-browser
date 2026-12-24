mod common;

use common::{TempDir, open};
use fang_store::*;

const DAY: Time = 86_400_000;

#[test]
fn ranks_suggestions() {
    let mut store = Store::private().unwrap();
    let now = 1000 * DAY;
    let mut visit = |url: &str, title: &str, times: i64, age: i64, typed| {
        for _ in 0..times {
            store.add_visit(url, title, now - age * DAY, typed).unwrap();
        }
    };
    visit("https://news.example/", "Haberler", 5, 1, false);
    visit("https://old-news.example/", "News archive", 5, 200, false);
    visit("https://shop.example/news", "Shop", 5, 1, false);
    visit("https://www.isik.example/", "Işık", 1, 1, true);
    visit("http://isik.example", "Işık", 1, 1, true);
    let id = store
        .add_bookmark(TOOLBAR, "Newspaper", Some("https://paper.example/"), now)
        .unwrap();
    let suggest = |store: &Store, text: &str| -> Vec<(String, bool)> {
        let found = store.suggest(text, now, 10).unwrap();
        found.into_iter().map(|s| (s.url, s.bookmarked)).collect()
    };
    let list = [
        ("https://news.example/", false),
        ("https://shop.example/news", false),
        ("https://paper.example/", true),
        ("https://old-news.example/", false),
    ]
    .map(|(url, marked)| (url.to_owned(), marked));
    assert_eq!(suggest(&store, "news"), list);
    assert_eq!(suggest(&store, "https://www.news.ex")[0], list[0]);
    // Both spellings of the site are one suggestion.
    for text in ["ışık", "ISIK", "İSİK"] {
        assert_eq!(suggest(&store, text).len(), 1, "{text}");
    }
    assert_eq!(suggest(&store, "").len(), 5);
    assert_eq!(store.suggest("", now, 2).unwrap().len(), 2);

    store.set_setting(&keys::SUGGEST_HISTORY, &false).unwrap();
    assert_eq!(suggest(&store, "news"), [list[2].clone()]);
    store.remove_bookmark(id).unwrap();
    assert!(suggest(&store, "news").is_empty());
}

#[test]
fn remembers_settings_and_engines() {
    let dir = TempDir::new();
    let mut store = open(&dir);
    assert!(!store.setting(&keys::SEARCH_SUGGESTIONS).unwrap());
    store.set_setting(&keys::SEARCH_SUGGESTIONS, &true).unwrap();
    store
        .set_setting(&keys::SEARCH_ENGINE, &"duckduckgo".into())
        .unwrap();
    drop(store);
    let mut store = open(&dir);
    assert!(store.setting(&keys::SEARCH_SUGGESTIONS).unwrap());
    let search = |store: &Store, text: &str| store.search_url(text).unwrap();
    assert_eq!(
        search(&store, "çay & kahve %s"),
        "https://duckduckgo.com/?q=%C3%A7ay+%26+kahve+%25s"
    );
    assert_eq!(
        search(&store, "!g rust"),
        "https://www.google.com/search?q=rust"
    );
    assert_eq!(
        search(&store, "!G rust a"),
        "https://www.google.com/search?q=rust+a"
    );
    assert_eq!(
        search(&store, "e ticaret"),
        "https://duckduckgo.com/?q=e+ticaret"
    );
    assert_eq!(search(&store, "g"), "https://duckduckgo.com/?q=g");

    let id = store
        .add_search_engine("Mine", "G", "https://my.example/%s")
        .unwrap();
    assert_eq!(search(&store, "g rust"), "https://my.example/rust");
    store.set_setting(&keys::SEARCH_ENGINE, &id).unwrap();
    assert_eq!(search(&store, "rust"), "https://my.example/rust");
    assert_eq!(store.search_engines().unwrap().len(), 8);
    store.remove_search_engine(&id).unwrap();
    // The chosen engine is gone, so the first one is used.
    assert_eq!(
        search(&store, "rust"),
        "https://search.brave.com/search?q=rust"
    );
    for (keyword, url) in [
        ("", "https://a.example/%s"),
        ("a b", "https://a.example/%s"),
        ("a", "https://a.example/"),
        ("a", "javascript:%s"),
    ] {
        assert!(store.add_search_engine("x", keyword, url).is_err());
    }
}

#[test]
fn finds_the_sites_that_are_used_most() {
    let mut store = Store::private().unwrap();
    let mut visit = |url: &str, times: i64| {
        for _ in 0..times {
            store.add_visit(url, url, DAY, false).unwrap();
        }
    };
    visit("https://www.a.example/x", 2);
    visit("https://a.example/y", 3);
    visit("https://b.example/", 4);
    let hosts = |store: &Store| -> Vec<_> {
        let sites = store.top_sites(DAY, 5).unwrap();
        sites
            .into_iter()
            .map(|site| (site.host, site.url))
            .collect()
    };
    let (a, b) = (
        ("a.example".to_owned(), "https://a.example/y".to_owned()),
        ("b.example".to_owned(), "https://b.example/".to_owned()),
    );
    assert_eq!(hosts(&store), [a.clone(), b]);
    store.hide_top_site("b.example").unwrap();
    store.hide_top_site("b.example").unwrap();
    assert_eq!(hosts(&store), [a]);
}
