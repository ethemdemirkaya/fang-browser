mod common;

use common::{TempDir, open};
use fang_store::*;
use std::fs;

const ALL: std::ops::Range<Time> = 0..Time::MAX;

/// Looks for `text` in every file of the profile.
fn on_disk(dir: &TempDir, text: &str) -> bool {
    dir.files().iter().any(|name| {
        let bytes = fs::read(dir.path().join(name)).unwrap();
        bytes
            .windows(text.len())
            .any(|part| part == text.as_bytes())
    })
}

#[test]
fn deleted_data_is_gone_from_the_disk() {
    let dir = TempDir::new();
    let mut store = open(&dir);
    fs::write(dir.path().join("fang.db.broken-1"), "sekret").unwrap();
    for i in 0..3000 {
        let url = format!("https://sekret{i}.example/{}", "p".repeat(i % 300));
        store
            .add_visit(&url, &format!("Sekret {i}"), i as Time, i % 7 == 0)
            .unwrap();
    }
    let tab = Tab {
        url: "https://sekret.example/tab".into(),
        ..Tab::default()
    };
    let window = Window {
        tabs: vec![tab],
        ..Window::default()
    };
    store.save_session(&[window]).unwrap();
    store
        .set_zoom("https://sekret.example", Some(50), 5)
        .unwrap();
    store
        .add_visit("https://keep.example/", "Keep", 9000, false)
        .unwrap();
    store
        .add_bookmark(OTHER, "Keep", Some("https://keep.example/b"), 5)
        .unwrap();
    assert!(on_disk(&dir, "sekret") && on_disk(&dir, "Sekret 42"));

    // One page first.
    let url = "https://sekret1.example/p";
    assert!(on_disk(&dir, url));
    store.delete_page(url).unwrap();
    assert!(!on_disk(&dir, url));

    // Then many, which makes SQLite move the remaining rows between pages.
    store.delete_history(0..1500).unwrap();
    for file in dir.files().iter().filter(|name| !name.contains("broken")) {
        let bytes = fs::read(dir.path().join(file)).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        for part in text.split("sekret").skip(1) {
            let number = part.split('.').next().and_then(|n| n.parse::<u32>().ok());
            assert!(
                number.is_none_or(|number| number >= 1500),
                "{file}: {number:?}"
            );
        }
    }

    let all = Clear {
        history: true,
        downloads: true,
        sites: true,
        cookies: true,
    };
    store.clear(all, 0..9000).unwrap();
    for text in ["sekret", "Sekret"] {
        assert!(!on_disk(&dir, text), "{text}");
    }
    let left = store.history("", ALL, 0, 9).unwrap();
    assert_eq!((left.len(), left[0].title.as_str()), (1, "Keep"));
    assert_eq!(store.bookmarks(OTHER).unwrap().len(), 1);
    let size = fs::metadata(dir.path().join("fang.db")).unwrap().len();
    assert!(size < 200_000, "{size}");
    assert_eq!(
        fs::metadata(dir.path().join("fang.db-wal")).unwrap().len(),
        0
    );
}

#[test]
fn starts_fresh_after_damage() {
    let dir = TempDir::new();
    let path = dir.path().join("fang.db");
    for damaged in [
        &b"this is not a database, but it is long enough"[..],
        &[0xff; 9000],
    ] {
        fs::write(&path, damaged).unwrap();
        let mut opened = Store::open(dir.path()).unwrap();
        let aside = opened.moved_aside.expect("must be reported");
        assert_eq!(fs::read(&aside).unwrap(), damaged);
        opened
            .store
            .add_visit("https://a.example/", "", 1, false)
            .unwrap();
        drop(opened.store);
        // The next start is normal, and only one damaged file is kept.
        assert_eq!(open(&dir).history("", ALL, 0, 9).unwrap().len(), 1);
        assert_eq!(dir.files().len(), 2);
        fs::remove_file(&path).unwrap();
    }
    // An empty file is what a crash at the first start leaves behind.
    fs::write(&path, "").unwrap();
    open(&dir);
}

#[test]
fn survives_damage_anywhere_in_the_file() {
    let dir = TempDir::new();
    let mut store = open(&dir);
    for i in 0..300 {
        let url = format!("https://a.example/{i}");
        store.add_visit(&url, "Title", i, false).unwrap();
        store.add_bookmark(OTHER, "Title", Some(&url), i).unwrap();
    }
    drop(store);
    let path = dir.path().join("fang.db");
    let good = fs::read(&path).unwrap();
    let mut seed = 12345_u32;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize
    };
    let (mut at_start, mut in_use) = (0, 0);
    for round in 0..150 {
        let mut bytes = good.clone();
        if round % 5 == 0 {
            bytes.truncate(random() % good.len());
        }
        for _ in 0..random() % 40 {
            let at = random() % bytes.len().max(1);
            if let Some(byte) = bytes.get_mut(at) {
                *byte = random() as u8;
            }
        }
        fs::write(&path, &bytes).unwrap();
        // Half of the rounds look like a crash, where the whole file is checked at the start.
        if round % 2 == 0 {
            fs::write(dir.path().join("fang.db-wal"), "").unwrap();
        }
        let opened = match Store::open(dir.path()) {
            Ok(opened) => opened,
            // The version number itself can be hit.
            Err(Error::NewerVersion(_)) => continue,
            Err(error) => panic!("{error}"),
        };
        at_start += usize::from(opened.moved_aside.is_some());
        let mut store = opened.store;
        let result = store
            .history("title", ALL, 0, 1000)
            .and_then(|_| store.suggest("a", 1, 10))
            .and_then(|_| store.export_bookmarks())
            .and_then(|_| store.add_visit("https://b.example/", "", 1, false))
            .and_then(|_| {
                store.clear(
                    Clear {
                        history: true,
                        ..Clear::default()
                    },
                    ALL,
                )
            });
        if result.is_err_and(|error| error.is_corrupt()) {
            in_use += 1;
            let fresh = store.reset().unwrap();
            assert!(fresh.moved_aside.is_some());
            assert!(fresh.store.history("", ALL, 0, 9).unwrap().is_empty());
        }
    }
    assert!(at_start > 0 && in_use > 0, "{at_start} {in_use}");
}

#[test]
fn leaves_newer_profiles_alone() {
    let dir = TempDir::new();
    drop(open(&dir));
    let path = dir.path().join("fang.db");
    let mut bytes = fs::read(&path).unwrap();
    // Place of `user_version` in the file header.
    bytes[60..64].copy_from_slice(&99_u32.to_be_bytes());
    fs::write(&path, &bytes).unwrap();
    let result = Store::open(dir.path()).err();
    assert!(matches!(result, Some(Error::NewerVersion(99))));
    assert!(fs::read(&path).unwrap() == bytes);
}
