//! Modules that the host gives.

use std::cell::RefCell;
use std::rc::Rc;

use super::run_with;
use crate::*;

struct Files {
    files: Vec<(&'static str, &'static str)>,
    waiting: Rc<RefCell<Vec<(ImportId, String)>>>,
}

impl Host for Files {
    fn resolve_module(&mut self, name: &str, _from: &str) -> Result<String, String> {
        match name.strip_prefix("./") {
            Some(n) => Ok(n.to_string()),
            None => Err(format!("bad name {name}")),
        }
    }

    fn load_module(&mut self, name: &str, import: Option<ImportId>) -> Loaded {
        if let (Some(id), "late") = (import, name) {
            self.waiting.borrow_mut().push((id, name.to_string()));
            return Loaded::Later;
        }
        match self.files.iter().find(|f| f.0 == name) {
            Some(f) => Loaded::Source(f.1.to_string()),
            None => Loaded::Failed(format!("no file {name}")),
        }
    }
}

type Waiting = Rc<RefCell<Vec<(ImportId, String)>>>;

fn with(files: &[(&'static str, &'static str)]) -> (Runtime, Waiting) {
    let waiting = Waiting::default();
    let host = Files {
        files: files.to_vec(),
        waiting: waiting.clone(),
    };
    let mut r = Runtime::new(Limits::default(), Box::new(host));
    r.set_stress(true);
    (r, waiting)
}

/// Runs a module and gives the global `out`, or the error.
fn module(r: &mut Runtime, source: &str) -> String {
    let p = match r.run_module("main", source) {
        Ok(p) => p,
        Err(e) => return e.to_string(),
    };
    let h = r.keep(p);
    if let Err(e) = r.run_jobs() {
        return e.to_string();
    }
    let p = r.kept(h).as_obj().expect("a promise");
    match r.enter(|vm| Ok(vm.promise_result(p))).unwrap() {
        Some(Err(e)) => r.describe_error(e).to_string(),
        _ => run_with(r, "globalThis.out"),
    }
}

#[test]
fn imports_and_exports() {
    let (mut r, _) = with(&[
        (
            "a",
            "export let n = 1; export function up() { n++ } export default class A {}",
        ),
        (
            "b",
            "export * from './a'; export { n as m } from './a'; export * as all from './a'",
        ),
    ]);
    let source = "import A, { n, up } from './a'; import * as b from './b';
        up(); globalThis.out = [n, b.m, b.all.n, A.name, Object.keys(b)].join()";
    assert_eq!(module(&mut r, source), "2,2,2,A,all,m,n,up");
}

#[test]
fn cycles_and_order() {
    let (mut r, _) = with(&[
        (
            "a",
            "import './b'; (globalThis.log ??= []).push('a'); export var x = 1",
        ),
        (
            "b",
            "import { x } from './a'; (globalThis.log ??= []).push('b' + x)",
        ),
    ]);
    assert_eq!(
        module(
            &mut r,
            "import './a'; import './b'; globalThis.out = log.join()"
        ),
        "bundefined,a"
    );
}

#[test]
fn waiting_at_the_top() {
    let (mut r, _) = with(&[
        ("a", "export const v = await Promise.resolve(5)"),
        ("b", "await 0; throw new TypeError('b failed')"),
    ]);
    assert_eq!(
        module(
            &mut r,
            "import { v } from './a'; globalThis.out = v + (await 1)"
        ),
        "6"
    );
    let (mut r, _) = with(&[("b", "await 0; throw new TypeError('b failed')")]);
    assert!(module(&mut r, "import './b'").starts_with("TypeError: b failed"));
}

#[test]
fn a_module_can_look_at_itself() {
    let (mut r, _) = with(&[]);
    let source = "import * as ns from 'main'; export let a = 1;
        let p = new Proxy(new Proxy(ns, {}), {});
        globalThis.out = [Reflect.preventExtensions(p), p.a, Object.keys(p)].join()";
    assert_eq!(
        module(&mut r, &source.replace("'main'", "'./main'")),
        "true,1,a"
    );
}

#[test]
fn errors() {
    let (mut r, _) = with(&[("a", "export let x"), ("bad", "let = = 1")]);
    for (source, name) in [
        ("import { y } from './a'", "SyntaxError"),
        ("import './missing'", "TypeError"),
        ("import 'nothing'", "TypeError"),
        ("import './bad'", "SyntaxError"),
    ] {
        let (mut r, _) = with(&[("a", "export let x"), ("bad", "let = = 1")]);
        let e = module(&mut r, source);
        assert!(e.starts_with(name), "{source}: {e}");
    }
    let m = r
        .parse_module("other", "import './a'; import './b'")
        .unwrap();
    assert_eq!(r.module_requests(m), ["./a", "./b"]);
}

#[test]
fn imports_at_run_time() {
    let (mut r, waiting) = with(&[("a", "export let x = 3; globalThis.ran = 1")]);
    let source = "var out = ''; import('./a').then(m => out += m.x + ran); out += typeof ran; 0";
    assert_eq!(run_with(&mut r, source), "undefined4");
    let source = "out = ''; import('./missing').catch(e => out += e.name); 0";
    assert_eq!(run_with(&mut r, source), "TypeError");
    let source =
        "out = 'waiting'; import('./late').then(m => out = m.default, e => out = e.name); 0";
    assert_eq!(run_with(&mut r, source), "waiting");
    let (id, name) = waiting.borrow_mut().pop().unwrap();
    r.finish_import(id, &name, Ok("export default 'late'"))
        .unwrap();
    r.run_jobs().unwrap();
    assert_eq!(run_with(&mut r, "out"), "late");
}
