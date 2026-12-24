//! Scripts that want to hang the browser, fill its memory or overflow its stack.

use super::{check, run, run_with};
use crate::*;

fn small() -> Runtime {
    let limits = Limits {
        memory: 8 << 20,
        native_stack: 256 << 10,
        call_depth: 1000,
    };
    Runtime::new(limits, Box::new(NoHost))
}

#[track_caller]
fn stops(source: &str, reason: StopReason) {
    let mut r = small();
    r.set_budget(Some(3_000_000));
    assert_eq!(
        r.eval("test.js", source).and_then(|_| r.run_jobs()),
        Err(ScriptError::Stopped(reason)),
        "{source}"
    );
    // The runtime can be used again.
    r.set_budget(None);
    assert_eq!(run_with(&mut r, "[1, 2].map(x => x + 1).join()"), "2,3");
}

#[test]
fn endless_work_is_stopped() {
    for source in [
        "for (;;);",
        "while (true) { try { throw 1 } catch { continue } finally { } }",
        "try { for (;;); } finally { for (;;); }",
        "function f() { Promise.resolve().then(f) } f()",
        "(async () => { for (;;) await 0 })()",
        "function* g() { for (;;) yield 1 } [...{ [Symbol.iterator]: () => ({ next: () => ({}) }) }].x; for (let x of g());",
        "/(a+)+$/.test('a'.repeat(40) + 'b')",
        "/(x*)*y/.test('x'.repeat(5000))",
        "'a'.repeat(30000).replace(/a*b/g, '')",
        "new Array(4294967295).indexOf(1); Array.prototype.indexOf.call({ length: 2 ** 53 }, 1)",
        "let a = []; a.length = 4e9; a.sort(); a.reverse(); a.join('')",
        "[1, 2].sort(() => { for (;;); })",
        "JSON.parse('[1]', () => { for (;;); })",
        "(3n ** 200000n) ** 3n; for (;;);",
        "new Proxy({}, { get() { for (;;); } }).x",
        "let o = { toString() { for (;;); } }; `${o}`",
    ] {
        let mut r = small();
        r.set_budget(Some(3_000_000));
        let end = r.eval("test.js", source).and_then(|_| r.run_jobs());
        assert!(
            matches!(
                end,
                Err(ScriptError::Stopped(
                    StopReason::Budget | StopReason::Memory
                ))
            ) || matches!(&end, Err(ScriptError::Thrown { name, .. }) if name == "RangeError"),
            "{source}: {end:?}"
        );
    }
    stops("for (;;);", StopReason::Budget);
    stops("/(a+)+$/.test('a'.repeat(40) + 'b')", StopReason::Budget);
}

#[test]
fn another_thread_can_stop_a_script() {
    let mut r = small();
    let stop = r.interrupter();
    let t = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(30));
        stop.interrupt();
    });
    let end = r.eval("test.js", "for (;;);");
    assert_eq!(end, Err(ScriptError::Stopped(StopReason::Interrupt)));
    t.join().unwrap();
    r.clear_interrupt();
    assert_eq!(run_with(&mut r, "1 + 1"), "2");
}

#[test]
fn memory_has_an_end() {
    for source in [
        "let a = []; for (;;) a.push({ x: a.length })",
        "let s = 'x'; for (;;) s += s + s.at(-1)",
        "let s = 'x'; for (;;) { s = s.padEnd(s.length * 2, 'yz') }",
        "let m = new Map; for (let i = 0; ; i++) m.set(i, 'v' + i)",
        "new Uint8Array(1e9)",
        "new ArrayBuffer(10, { maxByteLength: 1e12 }).resize(1e11)",
        "'abc'.repeat(1e8)",
        "Array(1e8).fill(0)",
        "[].concat(...Array(3000).fill(Array(3000).fill(1)))",
        "2n ** 1000000000n",
        "let o = {}; for (let i = 0; ; i++) o['k' + i] = i",
        "let f = () => 0; for (;;) { let g = f; f = () => g }",
        "let a = [1]; for (;;) a = [...a, ...a]",
        "let x = 'a'.repeat(1e6); JSON.stringify(Array(1000).fill(x))",
        "let x = 'a'.repeat(1e6); Array(1000).fill(x).join()",
        "let x = 'a'.repeat(1e5); x.replace(/a/g, x)",
        "let p = Promise.resolve(); for (;;) p.then(() => 1)",
        "'a'.repeat(1e6).split('').map(x => x + x)",
    ] {
        let mut r = small();
        r.set_budget(Some(500_000_000));
        let end = r.eval("test.js", source);
        assert!(
            matches!(&end, Err(ScriptError::Stopped(StopReason::Memory)))
                || matches!(&end, Err(ScriptError::Thrown { name, .. }) if name == "RangeError"),
            "{source}: {end:?}"
        );
        assert!(r.memory() < 40 << 20, "{source}: {} bytes", r.memory());
        r.eval("clean.js", "a = s = m = o = f = p = x = 0").ok();
    }
}

#[test]
fn too_much_memory_can_be_caught_once() {
    let mut r = small();
    let source = "var n = 0;
        try { let a = []; for (;;) a.push([n]) } catch (e) { n = e.name }
        n";
    assert_eq!(run_with(&mut r, source), "RangeError");
    // Going on in spite of it ends the script.
    let source = "var all = [];
        try { for (;;) all.push([1]) } catch { for (;;) all.push([2]) }";
    assert_eq!(
        r.eval("test.js", source),
        Err(ScriptError::Stopped(StopReason::Memory))
    );
}

#[test]
fn garbage_with_cycles_is_freed() {
    let mut r = small();
    run_with(
        &mut r,
        "var f = i => { let a = { i }, b = { a }; a.b = b; a.f = () => b }; f(0)",
    );
    r.collect_garbage();
    let before = r.memory();
    run_with(&mut r, "for (let i = 0; i < 200000; i++) f(i)");
    r.collect_garbage();
    let after = r.memory();
    assert!(after < before + 20_000, "{before} bytes became {after}");
}

#[test]
fn deep_nesting_does_not_overflow() {
    let n = 200_000;
    let deep = |a: &str, mid: &str, b: &str| a.repeat(n) + mid + &b.repeat(n);
    for source in [
        deep("(", "1", ")"),
        deep("[", "", "]"),
        deep("{", "", "}"),
        deep("a(", "", ")"),
        deep("({a:", "1", "})"),
        deep("function f(){", "", "}"),
        deep("(()=>{", "", "})"),
        deep("x=>", "1", ""),
        deep("!", "1", ""),
        deep("-+", "1", ""),
        deep("new ", "a", ""),
        deep("if(a)", ";", ""),
        deep("a?", "1", ":1"),
        deep("a=", "1", ""),
        deep("1**", "1", ""),
        deep("`${", "1", "}`"),
        deep("class A extends ", "B", "{}"),
        deep("[a=", "1", "]") + "=1",
        deep("await ", "1", ""),
        deep("label:", ";", ""),
        format!("var {} = 1", deep("[", "a", "]")),
        format!("/{}/", deep("(", "a", ")")),
        format!("/{}/v", deep("[", "a", "]")),
        format!("/{}/", deep("(?=", "a", ")")),
        format!("JSON.parse({:?})", deep("[", "", "]")),
        format!("JSON.parse({:?})", deep("{\"a\":", "1", "}")),
        format!("eval({:?})", deep("(", "1", ")")),
    ] {
        let out = run(&source);
        assert!(
            out.contains("Error") || out == "the script used too much memory",
            "{}: {out}",
            &source[..20]
        );
    }
    // Long but not deep: these must work or fail cleanly.
    for (a, mid, b) in [("1+", "1", ""), ("a.", "a", ""), ("a,", "a", "")] {
        let out = run(&format!("var a = {{}}; a.a = a; 1; {}", deep(a, mid, b)));
        assert!(!out.is_empty());
    }
    assert_eq!(run(&("1".to_string() + &"+1".repeat(50_000))), "50001");
}

#[test]
fn deep_recursion_throws() {
    let caught = |s: &str| {
        let source = format!("try {{ {s}; 'no error' }} catch (e) {{ e.name }}");
        assert_eq!(run(&source), "RangeError", "{s}");
    };
    caught("(function f() { return f() + 1 })()");
    caught("let o = { get x() { return this.x } }; o.x");
    caught("let o = { toString() { return '' + this } }; '' + o");
    caught("let p = {}; for (let i = 0; i < 1e5; i++) p = new Proxy(p, {}); p.x");
    caught("let a = []; for (let i = 0; i < 1e5; i++) a = [a]; JSON.stringify(a)");
    caught("let a = []; for (let i = 0; i < 1e5; i++) a = [a]; a.flat(Infinity)");
    caught("let a = []; for (let i = 0; i < 1e5; i++) a = [a]; String(a)");
    caught("class A { constructor() { new A } } new A");
    caught("function f() { [1].map(f) } f()");
    caught("let f = () => 0; for (let i = 0; i < 1e5; i++) f = f.bind(null, i); f()");
    caught("function* g() { yield* g() } g().next()");
    // Freeing a long chain needs no stack either.
    check(
        "let l = null; for (let i = 0; i < 300; i++) l = { l }; l = null; 'done'",
        "done",
    );
    let mut r = small();
    run_with(
        &mut r,
        "var l = null; for (let i = 0; i < 50000; i++) l = { l }",
    );
    r.collect_garbage();
    run_with(
        &mut r,
        "var s = ''; for (let i = 0; i < 50000; i++) s = 'a' + s + 'b'; s.length",
    );
    assert_eq!(run_with(&mut r, "l = 0; s[49999] + s[50000]"), "ab");
}
