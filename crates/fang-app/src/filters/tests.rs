use super::*;
use crate::test::{TempDir, serve};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

fn list(rules: &str) -> String {
    format!("[Adblock Plus 2.0]\n! Title: Test\n{rules}")
}

/// Only these lists and rules, none of the known ones.
fn only(lists: &[String], rules: &[&str]) -> Filters {
    let mut filters = Filters::default();
    for list in LISTS.iter().filter(|list| Filters::default().is_on(list)) {
        filters.toggle(list);
    }
    for list in lists {
        assert!(filters.add_list(list));
    }
    for rule in rules {
        assert!(filters.add_rule(rule));
    }
    filters
}

fn blocks(loader: &Loader, address: &str) -> bool {
    let url = Url::parse(address).unwrap();
    let decision = loader.shields().decide(&fang_shields::Request {
        url: &url,
        top: &Url::parse("https://page.test/").unwrap(),
        source: None,
        kind: fang_shields::Kind::Image,
        method: "GET",
        log: None,
    });
    decision == fang_shields::Decision::Block
}

/// Makes everything that was downloaded look old.
fn grow_old(folder: &Path, days: u64) {
    for entry in fs::read_dir(folder.join("filters")).unwrap().flatten() {
        let file = File::options().write(true).open(entry.path()).unwrap();
        let time = SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60);
        file.set_modified(time).unwrap();
    }
}

#[test]
fn takes_only_what_can_be_a_list_or_rule() {
    let mut filters = Filters::default();
    assert!(!filters.add_list("http://lists.test/a.txt"), "not secure");
    assert!(!filters.add_list("file:///C:/a.txt"));
    assert!(!filters.add_list("lists"));
    assert!(!filters.add_list(LISTS[0].url), "it is there already");
    assert!(filters.add_list(" https://lists.test/a.txt "));
    assert!(!filters.add_list("https://lists.test/a.txt"), "twice");
    for number in filters.lists.len()..MAX_OWN_LISTS {
        assert!(filters.add_list(&format!("https://lists.test/{number}")));
    }
    assert!(!filters.add_list("https://lists.test/more"));

    assert!(filters.add_rule("||ads.test^"));
    assert!(!filters.add_rule("||ads.test^"), "twice");
    assert!(!filters.add_rule(""));
    assert!(!filters.add_rule("! a comment"));
    assert!(!filters.add_rule(&"a".repeat(MAX_LINE + 1)));
}

#[test]
fn remembers_the_choice() {
    let dir = TempDir::new();
    let mut store = Store::open(dir.path()).unwrap().store;
    let mut filters = Filters::default();
    let regional = LISTS.iter().find(|list| !filters.is_on(list)).unwrap();
    let standard = LISTS.iter().find(|list| filters.is_on(list)).unwrap();
    filters.toggle(regional);
    filters.toggle(standard);
    filters.toggle(standard);
    assert!(filters.add_list("https://lists.test/a.txt"));
    assert!(filters.add_rule("||ads.test^"));
    filters.write(&mut store).unwrap();
    let back = Filters::read(&store).unwrap();
    assert_eq!(back, filters);
    assert!(back.is_on(regional) && back.is_on(standard));
    assert_eq!(back.chosen.len(), 1, "defaults can change later");
}

#[test]
fn downloads_keeps_and_forgets_lists() {
    let dir = TempDir::new();
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    let site = serve(move |path| {
        count.fetch_add(1, Ordering::Relaxed);
        match path {
            "/a.txt" => list("||a.test^\n"),
            _ => list("||b.test^\n"),
        }
    });
    let lists = [format!("{site}/a.txt"), format!("{site}/b.txt")];
    let loader = Loader::in_folder(dir.path());
    let filters = only(&lists, &["||own.test^"]);
    update(&loader, &filters, false, true);
    for host in ["a", "b", "own"] {
        assert!(blocks(&loader, &format!("https://{host}.test/x")), "{host}");
    }
    assert!(matches!(status(&lists[0]), Some(Status::Loaded(_))));
    assert_eq!(asked.load(Ordering::Relaxed), 2);

    // Nothing is loaded or read again.
    let written = fs::metadata(dir.path().join("filters.dat")).unwrap();
    update(&loader, &filters, false, true);
    assert_eq!(asked.load(Ordering::Relaxed), 2);
    let after = fs::metadata(dir.path().join("filters.dat")).unwrap();
    assert_eq!(written.modified().unwrap(), after.modified().unwrap());

    // Without the second list, the first one does not come again.
    update(&loader, &only(&lists[..1], &[]), false, true);
    assert!(blocks(&loader, "https://a.test/x"));
    assert!(!blocks(&loader, "https://b.test/x") && !blocks(&loader, "https://own.test/x"));
    assert_eq!(asked.load(Ordering::Relaxed), 2);

    grow_old(dir.path(), 20);
    update(&loader, &only(&lists[..1], &[]), false, true);
    assert_eq!(asked.load(Ordering::Relaxed), 3);
    update(&loader, &only(&lists[..1], &[]), true, true);
    assert_eq!(asked.load(Ordering::Relaxed), 4);
}

#[test]
fn keeps_the_old_list_when_the_new_one_is_broken() {
    let dir = TempDir::new();
    let full = list(
        &(0..200)
            .map(|n| format!("||a{n}.test^\n"))
            .collect::<String>(),
    );
    let answer = Arc::new(Mutex::new(full.clone()));
    let now = answer.clone();
    let site = serve(move |_| now.lock().unwrap().clone());
    let lists = [format!("{site}/a.txt")];
    let loader = Loader::in_folder(dir.path());
    let filters = only(&lists, &[]);
    update(&loader, &filters, false, true);
    assert!(blocks(&loader, "https://a7.test/x"));
    for bad in [
        "<!DOCTYPE html><title>Sign in to the network</title>".to_owned(),
        String::new(),
        list("||a1.test^\n"),
        ">http://lists.test/moved.txt".to_owned(),
    ] {
        *answer.lock().unwrap() = bad.clone();
        update(&loader, &filters, true, true);
        assert!(blocks(&loader, "https://a7.test/x"), "{bad}");
        assert!(
            matches!(status(&lists[0]), Some(Status::Failed(_))),
            "{bad}"
        );
    }
    // After a long time, the list is really shorter.
    grow_old(dir.path(), 40);
    *answer.lock().unwrap() = list("||a1.test^\n");
    update(&loader, &filters, false, true);
    assert!(!blocks(&loader, "https://a7.test/x"));
    assert!(blocks(&loader, "https://a1.test/x"));
}

#[test]
fn works_without_a_profile() {
    let site = serve(|_| list("||a.test^\n"));
    let loader = Loader::new();
    update(&loader, &only(&[format!("{site}/a.txt")], &[]), false, true);
    assert!(blocks(&loader, "https://a.test/x"));
}
