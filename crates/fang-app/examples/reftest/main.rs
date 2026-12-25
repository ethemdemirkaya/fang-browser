//! Runs the rendering tests of Web Platform Tests that need no JavaScript: two pages that have
//! to look the same, or have to look different.
//!
//! The tests are not part of this repository. `tools/wpt.sh` downloads them at a fixed commit:
//!
//! ```text
//! sh tools/wpt.sh D:/Fang-work/compat-files/wpt
//! cargo run --profile compat -p fang-app --example reftest -- D:/Fang-work/compat-files/wpt css/css-flexbox
//! ```
//!
//! `--log FILE` writes one line for every failure and `--failures FILE` only the names.
//! `--expect FILE` compares with such a list and ends with an error if more than `--allow N`
//! tests fail that are not in it. `--save FOLDER` keeps the pictures of failures.
//!
//! The pages go through the same code as in the browser, but without a page process, so nothing
//! here is protected. Our engine only reads them, and they are never asked to run anything.

#![allow(dead_code)]

#[path = "../../src/content.rs"]
mod content;
#[path = "../../src/decode.rs"]
mod decode;
#[path = "../../src/drawing.rs"]
mod drawing;
#[path = "../../src/fonts.rs"]
mod fonts;
#[path = "../../src/forms/mod.rs"]
mod forms;
#[path = "../../src/pictures.rs"]
mod pictures;
#[path = "../../src/select.rs"]
mod select;
#[path = "../../src/strings.rs"]
mod strings;

use content::Content;
use fang_css::Viewport;
use fang_net::Url;
use fang_paint::Canvas;
use fang_sandbox::message::Wanted;
use fang_script::Touch;
use fang_text::{Fonts, unpack};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::ops::RangeInclusive;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

/// Others need the processor too.
const THREADS: usize = 2;
/// The size that the tests are written for.
const SIZE: (usize, usize) = (800, 600);
const VIEW: Viewport = Viewport {
    width: SIZE.0 as f32,
    height: SIZE.1 as f32,
};
const SITE: &str = "http://web-platform.test/";
const AREAS: [&str; 12] = [
    "css/CSS2",
    "css/css-backgrounds",
    "css/css-cascade",
    "css/css-color",
    "css/css-flexbox",
    "css/css-grid",
    "css/css-position",
    "css/css-tables",
    "css/css-text",
    "css/css-values",
    "css/selectors",
    "html/rendering",
];

/// Why a test is not run.
const REASONS: [&str; 4] = ["script", "print", "other format", "no reference"];

#[derive(Debug, PartialEq)]
struct Fuzzy {
    /// Without a name it is for every reference.
    reference: Option<String>,
    difference: RangeInclusive<u32>,
    pixels: RangeInclusive<u32>,
}

/// What a file says about itself.
#[derive(Debug, Default, PartialEq)]
struct Meta {
    same: Vec<String>,
    different: Vec<String>,
    fuzzy: Vec<Fuzzy>,
    script: bool,
    print: bool,
}

fn meta(source: &str) -> Meta {
    let doc = fang_html::parse(source);
    let mut meta = Meta::default();
    for element in doc.ids().filter_map(|id| doc.element(id)) {
        let is = |name: &str, value: &str| {
            let words = element.attr(name).unwrap_or("").split_ascii_whitespace();
            words
                .into_iter()
                .any(|word| word.eq_ignore_ascii_case(value))
        };
        let href = || element.attr("href").unwrap_or("").trim().to_owned();
        match &*element.name {
            "link" if is("rel", "match") => meta.same.push(href()),
            "link" if is("rel", "mismatch") => meta.different.push(href()),
            "script" => meta.script = true,
            "meta" if is("name", "flags") => meta.print |= is("content", "paged"),
            "meta" if is("name", "fuzzy") => {
                meta.fuzzy
                    .extend(fuzzy(element.attr("content").unwrap_or("")));
            }
            _ => {}
        }
    }
    meta
}

/// `[reference:]maxDifference=0-2;totalPixels=0-100`, where the names may be missing.
fn fuzzy(text: &str) -> Option<Fuzzy> {
    let (reference, numbers) = match text.rsplit_once(':') {
        Some((reference, numbers)) => (Some(reference.trim().to_owned()), numbers),
        None => (None, text),
    };
    let range = |text: &str| {
        let text = text.rsplit('=').next()?.trim();
        let (from, to) = text.split_once('-').unwrap_or((text, text));
        Some(from.trim().parse().ok()?..=to.trim().parse().ok()?)
    };
    let (difference, pixels) = numbers.split_once(';')?;
    Some(Fuzzy {
        reference,
        difference: range(difference)?,
        pixels: range(pixels)?,
    })
}

struct Suite {
    root: PathBuf,
    save: Option<PathBuf>,
}

type Pixels = Vec<u32>;

impl Suite {
    fn read(&self, url: &Url) -> Option<Vec<u8>> {
        let path = url.as_str().strip_prefix(SITE)?;
        let path = path.split(['?', '#']).next()?;
        // Addresses are already without `..`. Everything else that is special in Windows is out.
        let plain = |char: char| char.is_ascii_alphanumeric() || "/-_.+,()".contains(char);
        if !path.chars().all(plain) {
            return None;
        }
        fs::read(self.root.join(path)).ok()
    }

    fn content(&self, url: &Url) -> Result<Content, String> {
        let body = self.read(url).ok_or(format!("no file {url}"))?;
        let kind = match url.path().rsplit('.').next() {
            Some("xht" | "xhtml") => "application/xhtml+xml",
            _ => "text/html",
        };
        let mut content = Content::new(url.clone(), kind.into(), VIEW);
        let html = content.read(&body, true);
        content.doc = fang_html::parse(&html);
        content.is_parsing = false;
        content.touch(&Touch::Tree(content.doc.root()));
        content.refresh();
        // Style sheets can ask for others, but not without end.
        for _ in 0..100 {
            for (kind, url) in std::mem::take(&mut content.wanted) {
                if kind == Wanted::Style {
                    let file = self.read(&url);
                    content.sheet(&url, file.as_deref().map(|body| (body, "text/css")));
                }
            }
            if content.wanted.is_empty() {
                return Ok(content);
            }
        }
        Err("the page is not complete".into())
    }

    fn paint(&self, fonts: &Fonts, url: &Url) -> Result<Pixels, String> {
        let mut content = self.content(url)?;
        let mut pixels = vec![0; SIZE.0 * SIZE.1];
        for _ in 0..20 {
            let page = content.layout(fonts, VIEW);
            let mut canvas = Canvas {
                pixels: &mut pixels,
                width: SIZE.0,
                height: SIZE.1,
            };
            content.paint(&page, fonts, 0.0, 1.0, &mut canvas);
            let missing = std::mem::take(&mut content.missing_fonts);
            let wanted = content.pictures.wanted(&page, 0.0, VIEW.height);
            if missing.is_empty() && wanted.is_empty() {
                break;
            }
            for url in missing {
                let font = self.read(&url).and_then(unpack);
                content.add_font(&url, font);
            }
            let files = wanted.into_iter();
            let files = files.map(|url| (url.clone(), self.read(&url)));
            content.add_pictures(files.collect());
        }
        Ok(pixels)
    }

    /// Runs one test. `Err` with a number is a reason not to.
    fn run(&self, fonts: &Fonts, name: &str) -> Result<Result<(), String>, usize> {
        let Ok(source) = fs::read(self.root.join(name)) else {
            return Ok(Err("cannot be read".into()));
        };
        let meta = meta(&String::from_utf8_lossy(&source));
        if meta.script {
            return Err(0);
        }
        if meta.print || name.contains("-print.") {
            return Err(1);
        }
        if name.ends_with(".svg") {
            return Err(2);
        }
        if meta.same.is_empty() && meta.different.is_empty() {
            return Err(3);
        }
        let url = Url::parse(&format!("{SITE}{name}")).map_err(|_| 3usize)?;
        let mut references = Vec::new();
        for (href, same) in (meta.same.iter().map(|href| (href, true)))
            .chain(meta.different.iter().map(|href| (href, false)))
        {
            let Ok(target) = url.join(href) else {
                return Ok(Err(format!("bad reference {href}")));
            };
            let text = self.read(&target).unwrap_or_default();
            if String::from_utf8_lossy(&text).contains("<script") {
                return Err(0);
            }
            if target.path().ends_with(".svg") {
                return Err(2);
            }
            references.push((target, same));
        }
        Ok(self.compare(fonts, name, &url, &references, &meta.fuzzy))
    }

    fn compare(
        &self,
        fonts: &Fonts,
        name: &str,
        url: &Url,
        references: &[(Url, bool)],
        fuzzy: &[Fuzzy],
    ) -> Result<(), String> {
        let own = self.paint(fonts, url)?;
        // One of those that must match is enough, but all others must differ.
        let (mut matched, mut reason) = (references.iter().all(|(_, same)| !same), String::new());
        for (target, same) in references {
            let other = self.paint(fonts, target)?;
            let named = |fuzzy: &&Fuzzy| match &fuzzy.reference {
                Some(name) => url.join(name).is_ok_and(|url| url == *target),
                None => true,
            };
            let (difference, pixels) = distance(&own, &other);
            let fuzzy = fuzzy.iter().rfind(named);
            let close = match fuzzy {
                Some(fuzzy) => {
                    (difference == 0 && fuzzy.difference.contains(&0))
                        || (pixels == 0 && fuzzy.pixels.contains(&0))
                        || fuzzy.difference.contains(&difference) && fuzzy.pixels.contains(&pixels)
                }
                None => pixels == 0,
            };
            if *same && close {
                matched = true;
            } else if *same {
                reason = format!("{pixels} pixels differ by up to {difference}");
            } else if close {
                return Err("looks like what it must not look like".into());
            }
            if close != *same
                && let Some(folder) = &self.save
            {
                let file = name.replace('/', "_");
                save(&folder.join(format!("{file}-test.png")), &own);
                save(&folder.join(format!("{file}-ref.png")), &other);
            }
        }
        if matched { Ok(()) } else { Err(reason) }
    }
}

/// The largest difference of a colour channel, and how many pixels differ.
fn distance(a: &[u32], b: &[u32]) -> (u32, u32) {
    let (mut most, mut count) = (0, 0);
    for (a, b) in a.iter().zip(b) {
        if a != b {
            count += 1;
            for shift in [0, 8, 16] {
                most = most.max((a >> shift & 0xff).abs_diff(b >> shift & 0xff));
            }
        }
    }
    (most, count)
}

fn save(path: &Path, pixels: &[u32]) {
    let bytes: Vec<u8> = pixels
        .iter()
        .flat_map(|pixel| [(pixel >> 16) as u8, (pixel >> 8) as u8, *pixel as u8])
        .collect();
    let file = fs::File::create(path).expect("a file for the picture");
    let mut encoder = png::Encoder::new(file, SIZE.0 as u32, SIZE.1 as u32);
    encoder.set_color(png::ColorType::Rgb);
    let written = (encoder.write_header()).and_then(|mut w| w.write_image_data(&bytes));
    written.expect("the picture");
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<String>) {
    if dir.is_file() {
        if let Ok(path) = dir.strip_prefix(root) {
            out.push(path.to_string_lossy().replace('\\', "/"));
        }
        return;
    }
    let mut all: Vec<PathBuf> = fs::read_dir(dir)
        .map(|dir| dir.flatten().map(|entry| entry.path()).collect())
        .unwrap_or_default();
    all.sort();
    for path in all {
        let name = path.to_string_lossy().replace('\\', "/");
        let part = |part: &str| name.contains(part);
        // These are only used by tests.
        let used = ["/support/", "/reference/", "/references/", "/resources/"];
        let helper =
            used.into_iter().any(part) || ["-ref.", "-notref.", "-manual."].into_iter().any(part);
        let kind = name.rsplit('.').next().unwrap_or("");
        if path.is_dir() || matches!(kind, "html" | "htm" | "xht" | "xhtml" | "svg") && !helper {
            collect(root, &path, out);
        }
    }
}

/// `css/CSS2/floats/x.xht` belongs to `css/CSS2`.
fn area(name: &str) -> &str {
    let end = name.match_indices('/').nth(1).map_or(0, |(at, _)| at);
    &name[..end]
}

#[derive(Default)]
struct Count {
    passed: usize,
    failed: usize,
    skipped: [usize; REASONS.len()],
}

impl Count {
    fn add(&mut self, other: &Self) {
        self.passed += other.passed;
        self.failed += other.failed;
        for (sum, more) in self.skipped.iter_mut().zip(other.skipped) {
            *sum += more;
        }
    }

    fn show(&self, name: &str) {
        let run = self.passed + self.failed;
        let rate = 100.0 * self.passed as f64 / run.max(1) as f64;
        let [script, print, format, none] = self.skipped;
        println!(
            "{name:<22} {:>6} {:>6} {rate:>6.1}% {script:>8} {print:>6} {format:>13} {none:>13}",
            self.passed, self.failed
        );
    }
}

fn main() {
    let usage = "usage: reftest FOLDER [--log FILE] [--failures FILE] [--expect FILE] \
                 [--allow N] [--save FOLDER] [AREA]...";
    let mut args = std::env::args().skip(1);
    let Some(root) = args.next().map(PathBuf::from) else {
        eprintln!("{usage}");
        std::process::exit(2);
    };
    let (mut areas, mut options) = (Vec::new(), BTreeMap::new());
    while let Some(arg) = args.next() {
        if arg.starts_with("--") {
            options.insert(arg, args.next().unwrap_or_default());
        } else {
            areas.push(arg);
        }
    }
    let option = |name: &str| options.get(name).map(PathBuf::from);
    if areas.is_empty() {
        areas = AREAS.map(String::from).into();
    }
    let mut files = Vec::new();
    for area in &areas {
        collect(&root, &root.join(area), &mut files);
    }
    let suite = Suite {
        root,
        save: option("--save"),
    };
    if let Some(folder) = &suite.save {
        fs::create_dir_all(folder).expect("the folder for pictures");
    }
    // The place of a fault in our own code: the test itself is written down as a failure.
    std::panic::set_hook(Box::new(|fault| eprintln!("{fault}")));

    let start = Instant::now();
    let next = AtomicUsize::new(0);
    let results = Mutex::new((BTreeMap::<String, Count>::new(), Vec::new()));
    let work = || {
        let mut fonts = Fonts::new();
        while let Some(name) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
            let begin = Instant::now();
            let run = AssertUnwindSafe(|| suite.run(&fonts, name));
            let result = catch_unwind(run).unwrap_or_else(|_| {
                fonts = Fonts::new();
                Ok(Err("PANIC".into()))
            });
            let took = begin.elapsed().as_secs_f32();
            if took > 5.0 {
                eprintln!("slow: {name} {took:.1} s");
            }
            let mut all = results.lock().unwrap();
            let count = all.0.entry(area(name).to_owned()).or_default();
            match result {
                Err(reason) => count.skipped[reason] += 1,
                Ok(Ok(())) => count.passed += 1,
                Ok(Err(reason)) => {
                    count.failed += 1;
                    all.1.push((name.clone(), reason));
                }
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..THREADS {
            // As much as the main thread of a page process has.
            let thread = std::thread::Builder::new().stack_size(8 << 20);
            thread.spawn_scoped(scope, work).expect("a thread");
        }
    });

    let (counts, mut failures) = results.into_inner().unwrap();
    failures.sort();
    println!(
        "{:<22} {:>6} {:>6} {:>7} {:>8} {:>6} {:>13} {:>13}",
        "area", "passed", "failed", "rate", REASONS[0], REASONS[1], REASONS[2], REASONS[3]
    );
    let mut sum = Count::default();
    for (name, count) in &counts {
        count.show(name);
        sum.add(count);
    }
    sum.show("all");
    println!("{:.1} s", start.elapsed().as_secs_f32());

    let write = |path: PathBuf, line: &dyn Fn(&(String, String)) -> String| {
        let mut file = fs::File::create(path).expect("the file for results");
        for failure in &failures {
            writeln!(file, "{}", line(failure)).expect("a line");
        }
    };
    if let Some(path) = option("--log") {
        write(path, &|(name, reason)| format!("{name}\t{reason}"));
    }
    if let Some(path) = option("--failures") {
        write(path, &|(name, _)| name.clone());
    }
    if let Some(path) = option("--expect") {
        let list = fs::read_to_string(path).expect("the expected failures");
        let known: BTreeSet<&str> = list.lines().collect();
        let failed: BTreeSet<&str> = failures.iter().map(|(name, _)| &**name).collect();
        let run: BTreeSet<&str> = files.iter().map(String::as_str).collect();
        let new: Vec<_> = failed.difference(&known).collect();
        let fixed = known.difference(&failed).filter(|name| run.contains(*name));
        new.iter().for_each(|name| println!("new failure: {name}"));
        println!("{} new failures, {} fixed", new.len(), fixed.count());
        let allowed = options.get("--allow").and_then(|n| n.parse().ok());
        if new.len() > allowed.unwrap_or(0) {
            std::process::exit(1);
        }
    }
}
