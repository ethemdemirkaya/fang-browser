//! Alone in its file, because it measures what the whole process writes.
#![cfg(windows)]

mod common;

use common::TempDir;
use fang_store::*;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessIoCounters, IO_COUNTERS};

fn bytes_written() -> u64 {
    let mut counters = IO_COUNTERS::default();
    // SAFETY: the handle is always valid and the struct is ours.
    let ok = unsafe { GetProcessIoCounters(GetCurrentProcess(), &mut counters) };
    assert_ne!(ok, 0);
    counters.WriteTransferCount
}

#[test]
fn private_store_never_writes_to_disk() {
    // First make sure that the counter sees what a normal store writes.
    let dir = TempDir::new();
    let before = bytes_written();
    drop(Store::open(dir.path()).unwrap());
    assert!(bytes_written() > before);
    assert_eq!(dir.files(), ["fang.db"]);

    let before = bytes_written();
    let mut store = Store::private().unwrap();
    assert!(store.is_private());
    store.begin_session().unwrap();
    // Enough to go over every cache size, so that SQLite would spill if it could.
    for i in 0..20_000 {
        let url = format!("https://secret.example/{i}/{}", "x".repeat(200));
        store.add_visit(&url, "secret", i, false).unwrap();
    }
    assert_eq!(
        store.history("secret", 0..i64::MAX, 0, 50).unwrap().len(),
        50
    );
    assert_eq!(store.suggest("sec", 20_000, 5).unwrap().len(), 5);
    store
        .set_zoom("https://secret.example", Some(150), 1)
        .unwrap();
    let tab = Tab {
        url: "https://secret.example".into(),
        ..Tab::default()
    };
    let window = Window {
        tabs: vec![tab; 500],
        ..Window::default()
    };
    store.save_session(&[window]).unwrap();
    store.delete_history(0..10_000).unwrap();
    let all = Clear {
        history: true,
        downloads: true,
        sites: true,
        cookies: true,
    };
    store.clear(all, 0..i64::MAX).unwrap();
    assert!(store.reset().unwrap().store.is_private());
    assert_eq!(bytes_written(), before);
}
