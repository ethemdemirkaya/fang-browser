mod common;

use common::TempDir;
use fang_store::{AreaChange, AreaLimits, Areas, now};
use std::fs;

const LIMITS: AreaLimits = AreaLimits {
    origin: 100,
    site: 150,
};
const A: (&str, &str) = ("a.test", "https://a.test");
const B: (&str, &str) = ("a.test", "https://b.a.test");

fn set<'a>(name: &'a str, value: &'a [u8]) -> AreaChange<'a> {
    (Some(name.as_bytes()), Some(value))
}

fn read(areas: &Areas, (site, origin): (&str, &str)) -> Vec<(String, usize)> {
    let pairs = areas.read(site, origin).unwrap().into_iter();
    let mut all: Vec<_> = pairs
        .map(|(name, value)| (String::from_utf8(name).unwrap(), value.len()))
        .collect();
    all.sort();
    all
}

#[test]
fn keeps_what_sites_write() {
    let dir = TempDir::new();
    assert!(!Areas::exist(dir.path()));
    let mut areas = Areas::open(dir.path()).unwrap();
    let steps = [set("a", b"1"), set("a", b"\xed\xa0\x80"), set("b", b"2")];
    assert!(areas.change(A, steps, LIMITS).unwrap());
    assert!(areas.change(B, [set("a", b"")], LIMITS).unwrap());
    assert!(areas.change(A, [(Some(&b"b"[..]), None)], LIMITS).unwrap());
    drop(areas);
    let mut areas = Areas::open(dir.path()).unwrap();
    assert_eq!(read(&areas, A), [("a".to_owned(), 3)]);
    assert_eq!(read(&areas, B), [("a".to_owned(), 0)]);
    assert!(areas.read("other.test", A.1).unwrap().is_empty());
    assert!(areas.change(A, [(None, None)], LIMITS).unwrap());
    assert!(read(&areas, A).is_empty());
    assert!(areas.has("a.test").unwrap());
}

#[test]
fn has_limits() {
    let mut areas = Areas::private().unwrap();
    assert!(areas.change(A, [set("a", &[1; 90])], LIMITS).unwrap());
    assert!(!areas.change(A, [set("b", &[1; 20])], LIMITS).unwrap());
    assert!(!areas.change(B, [set("b", &[1; 70])], LIMITS).unwrap());
    assert_eq!(read(&areas, A), [("a".to_owned(), 90)]);
    assert!(read(&areas, B).is_empty());
}

#[test]
fn deleted_values_are_gone_from_the_disk() {
    let dir = TempDir::new();
    let mut areas = Areas::open(dir.path()).unwrap();
    let start = now();
    areas
        .change(A, [set("name", b"very secret")], LIMITS)
        .unwrap();
    areas
        .change(
            ("c.test", "https://c.test"),
            [set("x", b"also hidden")],
            LIMITS,
        )
        .unwrap();
    let has = |word: &[u8]| {
        let files = fs::read_dir(dir.path()).unwrap();
        let mut all = files.map(|file| fs::read(file.unwrap().path()).unwrap_or_default());
        all.any(|bytes| bytes.windows(word.len()).any(|part| part == word))
    };
    assert!(has(b"very secret"));
    areas.forget_site("a.test").unwrap();
    assert_eq!(areas.sites().unwrap(), ["c.test"]);
    assert!(!has(b"very secret") && has(b"also hidden"));
    areas.forget(start).unwrap();
    assert!(areas.sites().unwrap().is_empty() && !has(b"also hidden"));
}

#[test]
fn starts_again_when_the_file_is_damaged() {
    let dir = TempDir::new();
    fs::write(dir.path().join("storage.db"), [7; 5000]).unwrap();
    let mut areas = Areas::open(dir.path()).unwrap();
    assert!(areas.change(A, [set("a", b"1")], LIMITS).unwrap());
}
