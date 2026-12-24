//! Shows how much memory the filter engine needs:
//!
//! `cargo run --release -p fang-shields --example memory -- easylist.txt easyprivacy.txt`

use fang_shields::{Kind, Log, Request, Shields, compile};
use std::process::Command;
use url::Url;

fn main() {
    let files: Vec<String> = std::env::args().skip(1).collect();
    let start = private_memory("start");
    let shields = Shields::default();
    let log = shields.start_page();
    let used = |shields: &Shields| use_rules(shields, &log);
    let read = |path: &String| std::fs::read_to_string(path).expect("the list can be read");
    let time = std::time::Instant::now();
    // A file with compiled rules is much smaller work than the lists.
    if let [path] = &files[..]
        && path.ends_with(".dat")
    {
        let data = std::fs::read(path).expect("the file can be read");
        shields.restore(data).expect("the data is valid");
    } else {
        shields
            .load(files.iter().map(read))
            .expect("these are filter lists");
    }
    println!("loaded in {} ms", time.elapsed().as_millis());
    let end = private_memory("engine loaded");
    println!("the engine needs {:.1} MB", end - start);
    used(&shields);
    let end = private_memory("after 20000 requests");
    println!("the engine in use needs {:.1} MB", end - start);
    if !files.iter().any(|path| path.ends_with(".dat")) {
        let data = compile(files.iter().map(read)).expect("these are filter lists");
        println!("compiled rules: {:.1} MB", data.len() as f64 / 1048576.0);
        std::fs::write("target/shields.dat", data).expect("target exists");
    }
}

/// Rules with patterns are compiled when they are used first, so use many.
fn use_rules(shields: &Shields, log: &Log) {
    let page = Url::parse("https://www.example.com/news/").expect("a valid address");
    let words = [
        "ads", "banner", "pixel", "track", "photo", "app", "stats", "lib",
    ];
    let kinds = [Kind::Script, Kind::Image, Kind::Fetch, Kind::Frame];
    let hosts = [
        "cdn.example.net",
        "www.google-analytics.com",
        "x.doubleclick.net",
    ];
    let time = std::time::Instant::now();
    for i in 0..20_000 {
        let (a, b) = (words[i % 8], words[i / 8 % 8]);
        let host = hosts[i / 64 % 3];
        let text = format!("https://{host}/{a}/{b}-{i}/{a}.js?{b}=300x250&id={i}");
        shields.decide(&Request {
            url: &Url::parse(&text).expect("a valid address"),
            top: &page,
            source: Some(&page),
            kind: kinds[i % 4],
            method: "GET",
            log: Some(log),
        });
    }
    let each = time.elapsed().as_micros() / 20_000;
    println!("{} of 20000 blocked, {each} us each", shields.blocked());
    let hide = shields.cosmetics(&page).hide.len();
    println!("{hide} selectors to hide on the page");
}

/// Private memory of this process in MB. Windows counts it, so nothing is missed.
fn private_memory(when: &str) -> f64 {
    let id = std::process::id();
    let script = format!(
        "$p = Get-Process -Id {id}; \"$($p.PrivateMemorySize64) $($p.PeakPagedMemorySize64)\""
    );
    let output = Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .output()
        .expect("PowerShell runs");
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let mut numbers = text
        .split_whitespace()
        .filter_map(|word| word.parse::<f64>().ok())
        .map(|bytes| bytes / 1048576.0);
    let (now, peak) = (numbers.next().unwrap_or(0.0), numbers.next().unwrap_or(0.0));
    println!("{when}: {now:.1} MB, peak {peak:.1} MB");
    now
}
