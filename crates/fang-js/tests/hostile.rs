//! Broken scripts must give an error, not end the program. `FANG_JS_SEEDS` can name a folder
//! with scripts to break, and `FANG_JS_ROUNDS` how often each is broken.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use fang_js::*;

const SEEDS: &[&str] = &[
    "class A extends B { #x = 1; static { this.y = 2 } get z() { return this.#x } static async *g(a = 1, ...b) { yield* b } }",
    "var { a, b: [c = 1, ...d], ...e } = { a: 1, b: [2, 3], f: 4 }; for (const [k, v] of Object.entries(e)) a += v;",
    "label: for (let i = 0; i < 9; i++) { try { if (i > 3) break label; continue } finally { a = `x${i}y` } }",
    "async function f() { for await (let x of [1, Promise.resolve(2)]) await x; return new.target } f().then(g => g?.h ?? 1)",
    "'aXbX'.replace(/(?<n>x)(?=b)|(?<!a)[^\\d\\u{61}-z]+?$/giu, '$<n>$&$1'); /[\\p{L}--[a-z]]/v.exec('\\ud83d\\ude00')",
    "JSON.parse('{\"a\":[1,-2.5e3,\"\\\\u0041\"]}', (k, v) => v); JSON.stringify({ a: [1n < 2, undefined, new Date(0)] }, null, 2)",
    "let t = new Uint8Array(new ArrayBuffer(8, { maxByteLength: 16 })); t.set([1, 2], 3); t.buffer.resize(4); t.sort().join()",
    "new Proxy(function () {}, { get: (t, k, r) => Reflect.get(t, k, r), ownKeys: t => ['prototype', 'x'] }).x; 2n ** 65n % 7n",
    "with ({ x: 1 }) { eval('var y = x; function q() { return y }'); q() } switch (y) { case 1: default: function s() {} }",
    "let m = new Map([[NaN, 1]]); for (let [k] of m) { m.delete(k); m.set(k, 2); if (m.size > 1 || k !== k) break } [3, 1, 2].sort().at(-1)",
];

struct Random(u64);

impl Random {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}

/// Cuts a text into words and signs.
fn words(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut last = false;
    for (i, c) in s.char_indices() {
        let word = c.is_alphanumeric() || c == '_';
        if i > start && !(word && last) {
            out.push(&s[start..i]);
            start = i;
        }
        last = word;
    }
    out.push(&s[start..]);
    out
}

fn broken(r: &mut Random, a: &[&str], b: &[&str]) -> String {
    let mut w: Vec<&str> = a.to_vec();
    for _ in 0..1 + r.next(4) {
        let i = r.next(w.len());
        let n = (1 + r.next(6)).min(w.len() - i);
        match r.next(5) {
            0 => {
                w.drain(i..i + n);
            }
            1 => {
                let part = w[i..i + n].to_vec();
                w.splice(i..i, part);
            }
            2 => {
                let j = r.next(b.len());
                let part = b[j..(j + n).min(b.len())].to_vec();
                w.splice(i..i + n, part);
            }
            3 => {
                let j = r.next(w.len());
                w.swap(i, j);
            }
            _ => w.truncate(i),
        }
        if w.is_empty() {
            break;
        }
    }
    w.concat()
}

fn scripts(folder: &Path, out: &mut Vec<String>) {
    let Ok(all) = std::fs::read_dir(folder) else {
        return;
    };
    for e in all.flatten() {
        let p = e.path();
        if p.is_dir() {
            scripts(&p, out);
        } else if let Ok(s) = std::fs::read_to_string(&p) {
            out.push(s);
        }
    }
}

#[test]
fn broken_scripts() {
    let mut seeds: Vec<String> = SEEDS.iter().map(|s| s.to_string()).collect();
    let mut rounds = 300;
    if let Ok(f) = std::env::var("FANG_JS_SEEDS") {
        scripts(Path::new(&f), &mut seeds);
        rounds = 3;
    }
    if let Some(n) = std::env::var("FANG_JS_ROUNDS")
        .ok()
        .and_then(|n| n.parse().ok())
    {
        rounds = n;
    }
    let mut random = Random(0x2545_F491_4F6C_DD1D);
    let mut bad = Vec::new();
    for i in 0..seeds.len() {
        let a = words(&seeds[i]);
        for round in 0..rounds {
            let b = words(&seeds[random.next(seeds.len())]);
            let source = broken(&mut random, &a, &b);
            let limits = Limits {
                memory: 4 << 20,
                native_stack: 256 << 10,
                call_depth: 200,
            };
            let ended = catch_unwind(AssertUnwindSafe(|| {
                let mut r = Runtime::new(limits, Box::new(NoHost));
                r.set_budget(Some(300_000));
                r.set_stress(round % 3 == 0);
                if round % 4 == 3 {
                    let _ = r.run_module("m.js", &source);
                } else {
                    let _ = r.eval("a.js", &source);
                }
                let _ = r.run_jobs();
                r.collect_garbage();
            }));
            if ended.is_err() {
                bad.push(source);
            }
        }
    }
    assert!(bad.is_empty(), "{} panics, first: {}", bad.len(), bad[0]);
}
