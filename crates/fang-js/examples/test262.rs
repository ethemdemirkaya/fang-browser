//! Runs test262, the tests of the JavaScript standard, and counts what passes.
//!
//! The tests are not part of this repository:
//!
//! ```text
//! git clone --depth 1 https://github.com/tc39/test262 D:\Fang-work\test262
//! cargo run -p fang-js --example test262 -- D:\Fang-work\test262 language/types built-ins/Map
//! ```
//!
//! `--log FILE` writes one line for every failure. The files are only read by our engine.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Instant, SystemTime};

use fang_js::*;

const THREADS: usize = 3;
/// More than any correct run needs.
const STEPS: u64 = 300_000_000;

/// Parts of the standard, or proposals, that the engine does not have on purpose. Their
/// tests are counted apart.
const MISSING: &[&str] = &[
    "Atomics",
    "Atomics.pause",
    "Atomics.waitAsync",
    "SharedArrayBuffer",
    "ShadowRealm",
    "Temporal",
    "await-dictionary",
    "cross-realm",
    "decorators",
    "explicit-resource-management",
    "immutable-arraybuffer",
    "import-bytes",
    "import-defer",
    "regexp-buffer-boundaries",
    "source-phase-imports",
    "source-phase-imports-module-source",
    "tail-call-optimization",
];

#[derive(Default)]
struct Meta {
    includes: Vec<String>,
    flags: Vec<String>,
    features: Vec<String>,
    /// The phase and the name of the error it must give.
    negative: Option<(String, String)>,
}

/// Reads the few forms of YAML that the tests use.
fn meta(source: &str) -> Meta {
    let mut m = Meta::default();
    let Some(text) = source
        .split_once("/*---")
        .and_then(|(_, t)| t.split_once("---*/"))
    else {
        return m;
    };
    let mut key = String::new();
    let (mut phase, mut kind) = (String::new(), String::new());
    let mut add = |key: &str, item: &str| {
        let list = match key {
            "includes" => &mut m.includes,
            "flags" => &mut m.flags,
            "features" => &mut m.features,
            _ => return,
        };
        if !item.is_empty() {
            list.push(item.to_string());
        }
    };
    for line in text.0.split(['\n', '\r']) {
        let inner = line.trim();
        if let Some(item) = inner.strip_prefix("- ") {
            add(&key, item.trim());
        } else if let Some((k, v)) = inner.split_once(':') {
            let v = v.trim();
            if !line.starts_with(' ') {
                key = k.to_string();
                let v = v.trim_start_matches('[').trim_end_matches(']');
                v.split(',').for_each(|i| add(k, i.trim()));
            } else if key == "negative" {
                match k {
                    "phase" => phase = v.into(),
                    "type" => kind = v.into(),
                    _ => {}
                }
            }
        }
    }
    if !kind.is_empty() {
        m.negative = Some((phase, kind));
    }
    m
}

struct TestHost {
    root: PathBuf,
}

impl Host for TestHost {
    fn now(&mut self) -> f64 {
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_millis() as f64)
    }

    fn resolve_module(&mut self, name: &str, from: &str) -> Result<String, String> {
        let mut parts: Vec<&str> = from.split('/').collect();
        parts.pop();
        for p in name.split('/') {
            match p {
                "." => {}
                ".." => {
                    parts.pop();
                }
                p => parts.push(p),
            }
        }
        Ok(parts.join("/"))
    }

    fn load_module(&mut self, name: &str, _import: Option<ImportId>) -> Loaded {
        match fs::read(self.root.join(name)) {
            Ok(s) => Loaded::Source(String::from_utf8_lossy(&s).into_owned()),
            Err(e) => Loaded::Failed(e.to_string()),
        }
    }
}

type Printed = Rc<RefCell<Vec<String>>>;

fn print(vm: &mut Vm, a: &Args) -> Res<Value> {
    let v = vm.arg(a, 0);
    let text = vm.to_text(v)?;
    if let Some(p) = vm.data.downcast_ref::<Printed>() {
        p.borrow_mut().push(text);
    }
    Ok(Value::UNDEFINED)
}

/// The object `$262` that the tests expect from every engine.
fn add_host_objects(r: &mut Runtime) -> Result<(), ScriptError> {
    r.define_function("print", 1, print)?;
    r.enter(|vm| {
        let o = vm.object();
        let global = vm.global;
        vm.define_hidden(global, "$262", Value::obj(o))?;
        vm.define_hidden(o, "global", Value::obj(global))?;
        let all: [(&str, NativeFn); 3] = [
            ("evalScript", |vm, a| {
                let v = vm.arg(a, 0);
                let text = vm.to_text(v)?;
                vm.eval_script("evalScript", &text)
            }),
            ("detachArrayBuffer", |vm, a| {
                match vm.arg(a, 0).as_obj().and_then(|o| vm.detach_buffer(o)) {
                    Some(_) => Ok(Value::NULL),
                    None => vm.type_error("not an ArrayBuffer"),
                }
            }),
            ("gc", |_, _| Ok(Value::UNDEFINED)),
        ];
        for (name, f) in all {
            let f = vm.closure(name, 1, f, Vec::new());
            vm.define_hidden(o, name, Value::obj(f))?;
        }
        let dda = vm.closure("", 0, |_, _| Ok(Value::NULL), Vec::new());
        vm.look_undefined(dda);
        vm.define_hidden(o, "IsHTMLDDA", Value::obj(dda))
    })
}

struct Suite {
    root: PathBuf,
    harness: BTreeMap<String, String>,
}

impl Suite {
    fn run(&self, name: &str, source: &str, m: &Meta, strict: bool) -> Result<(), String> {
        let limits = Limits {
            memory: 256 << 20,
            native_stack: 1 << 20,
            call_depth: 10_000,
        };
        let host = TestHost {
            root: self.root.clone(),
        };
        let mut r = Runtime::new(limits, Box::new(host));
        let printed = Printed::default();
        r.set_data(Box::new(printed.clone()));
        r.set_budget(Some(STEPS));
        r.set_stress(std::env::var_os("STRESS").is_some());
        add_host_objects(&mut r).map_err(|e| e.to_string())?;
        let flag = |f: &str| m.flags.iter().any(|x| x == f);
        let is_async = flag("async");
        if !flag("raw") {
            let mut files = vec!["assert.js", "sta.js"];
            if is_async {
                files.push("doneprintHandle.js");
            }
            files.extend(m.includes.iter().map(String::as_str));
            for f in files {
                let text = self.harness.get(f).ok_or(format!("no harness file {f}"))?;
                r.eval(f, text).map_err(|e| format!("harness: {e}"))?;
            }
        }
        let result = if flag("module") {
            let p = r.run_module(name, source);
            p.and_then(|p| {
                let h = r.keep(p);
                r.run_jobs()?;
                let p = r.kept(h);
                match r.enter(|vm| Ok(p.as_obj().and_then(|p| vm.promise_result(p))))? {
                    Some(Ok(_)) => Ok(()),
                    Some(Err(e)) => Err(r.describe_error(e)),
                    None if is_async => Ok(()),
                    None => Err(ScriptError::Thrown {
                        name: "Unfinished".into(),
                        message: "the module did not end".into(),
                        trace: Vec::new(),
                    }),
                }
            })
        } else {
            let text = match strict {
                true => format!("\"use strict\";\n{source}"),
                false => source.to_string(),
            };
            r.eval(name, &text).and_then(|_| r.run_jobs())
        };
        match (&m.negative, result) {
            (Some((_, kind)), Err(ScriptError::Thrown { name, .. })) if name == *kind => Ok(()),
            (Some((phase, kind)), Err(e)) => Err(format!("expected {kind} at {phase}, got {e}")),
            (Some((phase, kind)), Ok(())) => Err(format!("expected {kind} at {phase}")),
            (None, Err(e)) => Err(e.to_string()),
            (None, Ok(())) if is_async => {
                let p = printed.borrow();
                match p.iter().find(|l| l.starts_with("Test262:")) {
                    Some(l) if l == "Test262:AsyncTestComplete" => Ok(()),
                    Some(l) => Err(l.clone()),
                    None => Err("$DONE was not called".into()),
                }
            }
            (None, Ok(())) => Ok(()),
        }
    }

    /// Runs a file in the modes it asks for. `None` if it needs something we do not have.
    fn file(&self, name: &str) -> Option<Result<(), String>> {
        let source = match fs::read(self.root.join(name)) {
            Ok(s) => String::from_utf8_lossy(&s).into_owned(),
            Err(e) => return Some(Err(e.to_string())),
        };
        let m = meta(&source);
        if m.features.iter().any(|f| MISSING.contains(&f.as_str()))
            || source.contains("createRealm")
            || m.flags.iter().any(|f| f == "CanBlockIsFalse")
        {
            return None;
        }
        let has = |f: &str| m.flags.iter().any(|x| x == f);
        let modes: &[bool] = if has("onlyStrict") {
            &[true]
        } else if has("noStrict") || has("raw") || has("module") {
            &[false]
        } else {
            &[false, true]
        };
        for &strict in modes {
            let run = AssertUnwindSafe(|| self.run(name, &source, &m, strict));
            let r = catch_unwind(run).unwrap_or_else(|p| {
                let text = p
                    .downcast_ref::<String>()
                    .cloned()
                    .or(p.downcast_ref::<&str>().map(|s| s.to_string()));
                Err(format!("PANIC: {}", text.unwrap_or_default()))
            });
            if let Err(e) = r {
                let mode = if strict { "strict" } else { "sloppy" };
                return Some(Err(format!("[{mode}] {e}")));
            }
        }
        Some(Ok(()))
    }
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<String>) {
    if dir.is_file() {
        if let Ok(p) = dir.strip_prefix(root) {
            out.push(p.to_string_lossy().replace('\\', "/"));
        }
        return;
    }
    let mut all: Vec<PathBuf> = fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    all.sort();
    for p in all {
        let name = p.to_string_lossy();
        if p.is_dir() || (name.ends_with(".js") && !name.contains("_FIXTURE")) {
            collect(root, &p, out);
        }
    }
}

/// `test/built-ins/Map/x.js` belongs to `built-ins/Map`.
fn area(name: &str) -> String {
    let parts: Vec<&str> = name.split('/').skip(1).collect();
    parts[..parts.len().saturating_sub(1).min(2)].join("/")
}

#[derive(Default)]
struct Count {
    passed: usize,
    failed: usize,
    missing: usize,
}

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(root) = args.next().map(PathBuf::from) else {
        eprintln!("usage: test262 FOLDER [--log FILE] [AREA]...");
        std::process::exit(2);
    };
    let (mut areas, mut log) = (Vec::new(), None);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--log" => log = args.next(),
            _ => areas.push(a),
        }
    }
    if areas.is_empty() {
        areas = vec!["language".into(), "built-ins".into(), "annexB".into()];
    }
    let mut files = Vec::new();
    for a in &areas {
        collect(&root, &root.join("test").join(a), &mut files);
    }
    let mut harness = Vec::new();
    collect(&root, &root.join("harness"), &mut harness);
    let harness = harness
        .into_iter()
        .filter_map(|f| {
            let text = fs::read_to_string(root.join(&f)).ok()?;
            Some((f.strip_prefix("harness/")?.to_string(), text))
        })
        .collect();
    let suite = Suite { root, harness };
    std::panic::set_hook(Box::new(|_| {}));

    let start = Instant::now();
    let next = AtomicUsize::new(0);
    let results = Mutex::new((BTreeMap::<String, Count>::new(), Vec::new()));
    std::thread::scope(|s| {
        for _ in 0..THREADS {
            let work = || {
                while let Some(name) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let begin = Instant::now();
                    let r = suite.file(name);
                    let took = begin.elapsed().as_secs_f32();
                    let mut all = results.lock().unwrap();
                    let c = all.0.entry(area(name)).or_default();
                    match r {
                        None => c.missing += 1,
                        Some(Ok(())) => c.passed += 1,
                        Some(Err(e)) => {
                            c.failed += 1;
                            all.1.push(format!("{name}\t{}", e.replace('\n', " ")));
                        }
                    }
                    if took > 5.0 {
                        eprintln!("slow: {name} {took:.1} s");
                    }
                }
            };
            std::thread::Builder::new()
                .stack_size(16 << 20)
                .spawn_scoped(s, work)
                .expect("a thread");
        }
    });

    let (counts, mut failures) = results.into_inner().unwrap();
    failures.sort();
    if let Some(log) = log {
        let mut f = fs::File::create(log).expect("the log file");
        failures.iter().for_each(|l| {
            let _ = writeln!(f, "{l}");
        });
    }
    println!(
        "{:<44} {:>6} {:>6} {:>7} {:>8}",
        "area", "passed", "failed", "rate", "not run"
    );
    let mut sum = Count::default();
    let show = |name: &str, c: &Count| {
        let rate = 100.0 * c.passed as f64 / (c.passed + c.failed).max(1) as f64;
        println!(
            "{name:<44} {:>6} {:>6} {rate:>6.1}% {:>8}",
            c.passed, c.failed, c.missing
        );
    };
    for (name, c) in &counts {
        show(name, c);
        sum.passed += c.passed;
        sum.failed += c.failed;
        sum.missing += c.missing;
    }
    show("all", &sum);
    println!("{:.1} s", start.elapsed().as_secs_f32());
}
