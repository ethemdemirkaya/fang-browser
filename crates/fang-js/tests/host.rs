//! The API for the program around the engine. These tests see only what such a program sees.

use fang_js::*;

/// Runs a script and its jobs and gives the text of its value, or of the error.
fn run_with(r: &mut Runtime, source: &str) -> String {
    let text = r
        .eval("test.js", source)
        .and_then(|v| r.enter(|vm| vm.to_text(v)));
    let text = text.and_then(|t| r.run_jobs().map(|()| t));
    text.unwrap_or_else(|e| e.to_string())
}

struct Clock;
impl Host for Clock {
    fn now(&mut self) -> f64 {
        1_700_000_000_000.0
    }
    fn time_zone(&mut self, _utc: f64) -> i32 {
        180
    }
    fn allow_eval(&mut self) -> bool {
        false
    }
}

#[test]
fn errors_say_where_they_are() {
    let mut r = Runtime::new(Limits::default(), Box::new(NoHost));
    let source = "function a() {\n  null.x\n}\nfunction b() { a() }\nb()";
    let Err(ScriptError::Thrown { name, trace, .. }) = r.eval("page.js", source) else {
        panic!("no error");
    };
    assert_eq!(name, "TypeError");
    let at: Vec<_> = trace
        .iter()
        .map(|t| (t.function.as_str(), t.file.as_str(), t.line))
        .collect();
    assert_eq!(at[..2], [("a", "page.js", 2), ("b", "page.js", 4)]);
    assert_eq!(at[2].2, 5);
    let Err(ScriptError::Thrown { name, trace, .. }) = r.eval("bad.js", "let a;\n  let = = 1")
    else {
        panic!("no error");
    };
    assert_eq!((name.as_str(), trace[0].line), ("SyntaxError", 2));
    assert_eq!(trace[0].file, "bad.js");
}

#[test]
fn the_host_gives_the_time_and_forbids_eval() {
    let mut r = Runtime::new(Limits::default(), Box::new(Clock));
    assert_eq!(run_with(&mut r, "Date.now()"), "1700000000000");
    assert_eq!(run_with(&mut r, "new Date().getTimezoneOffset()"), "-180");
    for s in ["eval('1')", "new Function('1')", "(0, eval)('1')"] {
        assert!(run_with(&mut r, s).starts_with("EvalError"), "{s}");
    }
}

#[derive(Default)]
struct Page {
    texts: Vec<String>,
    dropped: Vec<u64>,
}

fn page(vm: &mut Vm) -> &mut Page {
    vm.data.downcast_mut().expect("the test has set it")
}

/// A node whose `text` lives in the host, and whose places are the letters of the text.
static NODE: HostClass = HostClass {
    drop: Some(|data, id| {
        if let Some(p) = data.downcast_mut::<Page>() {
            p.dropped.push(id);
        }
    }),
    get: Some(|vm, id, key| {
        let Key::Index(i) = key else { return Ok(None) };
        let c = page(vm).texts[id as usize].chars().nth(i as usize);
        Ok(c.map(|c| vm.string(&c.to_string())))
    }),
    ..HostClass::new("Node")
};

fn node_text(vm: &mut Vm, a: &Args) -> Res<Value> {
    match vm.host_data(a.this) {
        Some((c, id)) if std::ptr::eq(c, &NODE) => {
            let t = page(vm).texts[id as usize].clone();
            Ok(vm.string(&t))
        }
        _ => vm.type_error("this is not a node"),
    }
}

fn with_nodes() -> Runtime {
    let mut r = Runtime::new(Limits::default(), Box::new(NoHost));
    r.set_data(Box::new(Page::default()));
    r.enter(|vm| {
        let proto = vm.object();
        let get = vm.closure("text", 0, node_text, Vec::new());
        vm.define_accessor(proto, "text", Value::obj(get), Value::UNDEFINED)?;
        let node = |vm: &mut Vm, a: &Args| {
            let proto = vm.new_proto(a)?;
            let v = vm.arg(a, 0);
            let text = vm.to_text(v)?;
            let p = page(vm);
            p.texts.push(text);
            let id = p.texts.len() as u64 - 1;
            Ok(Value::obj(vm.host_object(&NODE, id, proto)))
        };
        let node = vm.class("Node", 1, node, proto)?;
        let global = vm.global;
        vm.define_hidden(global, "Node", Value::obj(node))
    })
    .unwrap();
    r
}

#[test]
fn host_objects() {
    let mut r = with_nodes();
    assert_eq!(run_with(&mut r, "new Node('abc').text"), "abc");
    assert_eq!(run_with(&mut r, "new Node('abc')[1]"), "b");
    assert_eq!(run_with(&mut r, "new Node('abc')[7]"), "undefined");
    assert_eq!(
        run_with(&mut r, "let n = new Node('x'); n.mine = 5; n.mine + n.text"),
        "5x"
    );
    let source = "class A extends Node { get twice() { return this.text + this.text } }
        let a = new A('q'); [a.twice, a instanceof Node, a.constructor.name, Node.name].join()";
    assert_eq!(run_with(&mut r, source), "qq,true,A,Node");
    assert!(run_with(&mut r, "Node('x')").starts_with("TypeError"));
    // A getter on the wrong object must not reach the data.
    assert!(run_with(&mut r, "Node.prototype.text").starts_with("TypeError"));
    run_with(&mut r, "var keep = new Node('kept'); new Node('lost'); 0");
    r.collect_garbage();
    let p: &mut Page = r.data().downcast_mut().unwrap();
    let kept = p.texts.iter().position(|t| t == "kept").unwrap() as u64;
    let lost = p.texts.iter().position(|t| t == "lost").unwrap() as u64;
    assert!(p.dropped.contains(&lost) && !p.dropped.contains(&kept));
    assert_eq!(run_with(&mut r, "keep.text"), "kept");
}

#[test]
fn calls_and_handles() {
    let mut r = Runtime::new(Limits::default(), Box::new(NoHost));
    let f = r
        .eval("a.js", "(function (a, b) { return this.x + a + b })")
        .unwrap();
    let f = r.keep(f);
    let this = r.eval("b.js", "({ x: 'x' })").unwrap();
    let this = r.keep(this);
    r.collect_garbage();
    let (fv, tv) = (r.kept(f), r.kept(this));
    let v = r.call(fv, tv, &[Value::int(1), Value::num(2.5)]).unwrap();
    assert_eq!(r.enter(|vm| vm.to_text(v)).unwrap(), "x12.5");
    r.release(f);
    r.release(this);
    r.define_function("fail", 0, |vm, _| vm.type_error("from the host"))
        .unwrap();
    assert_eq!(
        run_with(&mut r, "try { fail() } catch (e) { e.message }"),
        "from the host"
    );
}

#[test]
fn promises_of_the_host() {
    let mut r = Runtime::new(Limits::default(), Box::new(NoHost));
    let p = r.enter(|vm| Ok(vm.new_promise())).unwrap();
    let h = r.keep(Value::obj(p));
    r.enter(|vm| {
        let load = vm.closure(
            "load",
            0,
            |vm, a| Ok(vm.captured(a, 0)),
            vec![Value::obj(p)],
        );
        let global = vm.global;
        vm.put_name(global, "load", Value::obj(load))
    })
    .unwrap();
    assert_eq!(
        run_with(
            &mut r,
            "var out = 'waiting'; load().then(v => out = v); out"
        ),
        "waiting"
    );
    r.enter(|vm| {
        let v = vm.string("loaded");
        vm.settle(p, Ok(v));
        Ok(())
    })
    .unwrap();
    assert!(r.has_jobs());
    r.run_jobs().unwrap();
    assert_eq!(run_with(&mut r, "out"), "loaded");
    r.release(h);
}

struct Rejections(std::rc::Rc<std::cell::RefCell<Vec<bool>>>);
impl Host for Rejections {
    fn rejection(&mut self, _promise: Value, _reason: Value, handled: bool) {
        self.0.borrow_mut().push(handled);
    }
}

#[test]
fn rejections_are_reported() {
    let seen = std::rc::Rc::default();
    let mut r = Runtime::new(
        Limits::default(),
        Box::new(Rejections(std::rc::Rc::clone(&seen))),
    );
    run_with(&mut r, "Promise.reject(1).catch(() => {}); 0");
    assert!(seen.borrow().is_empty());
    run_with(&mut r, "var p = Promise.reject(2); 0");
    assert_eq!(*seen.borrow(), [false]);
    run_with(&mut r, "p.catch(() => {}); 0");
    assert_eq!(*seen.borrow(), [false, true]);
}
