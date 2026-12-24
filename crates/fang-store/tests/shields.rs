mod common;

use common::{TempDir, open};
use fang_store::*;

fn host(name: &str, created: i64) -> SecureHost {
    SecureHost {
        host: name.into(),
        subdomains: true,
        expires: 1000,
        created,
    }
}

#[test]
fn keeps_and_forgets_secure_hosts() {
    let dir = TempDir::new();
    let mut store = open(&dir);
    let all = [host("a.test", 10), host("b.test", 20)];
    // The order does not matter.
    store
        .save_secure_hosts(vec![all[1].clone(), all[0].clone()])
        .unwrap();
    drop(store);
    let mut store = open(&dir);
    assert_eq!(store.secure_hosts().unwrap(), all);
    for what in [
        Clear {
            sites: true,
            downloads: true,
            ..Clear::default()
        },
        // It was made after the first one.
        Clear {
            history: true,
            ..Clear::default()
        },
    ] {
        store.clear(what, 20_500..Time::MAX).unwrap();
    }
    assert_eq!(store.secure_hosts().unwrap(), all[..1]);
    let cookies = Clear {
        cookies: true,
        ..Clear::default()
    };
    store.clear(cookies, 0..Time::MAX).unwrap();
    assert!(store.secure_hosts().unwrap().is_empty());
}

#[test]
fn keeps_shields_of_sites() {
    let dir = TempDir::new();
    let mut store = open(&dir);
    store.set_shields("a.test", Some("off"), 5).unwrap();
    store
        .set_shields("b.test", Some("https=strict"), 6)
        .unwrap();
    store.set_shields("b.test", None, 7).unwrap();
    let row = ("a.test".into(), "shields".into(), "off".into());
    assert_eq!(store.sites().unwrap(), [row]);
    let sites = Clear {
        sites: true,
        ..Clear::default()
    };
    store.clear(sites, 0..Time::MAX).unwrap();
    assert!(store.sites().unwrap().is_empty());
}
