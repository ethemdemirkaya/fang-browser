//! Tests that run scripts.

use crate::*;

mod language;
mod limits;
mod modules;

/// Runs a script and all its jobs. Gives the text of `out` if it was set, or of the value.
pub(crate) fn run_with(r: &mut Runtime, source: &str) -> String {
    let show = |r: &mut Runtime, v: Value| {
        r.enter(|vm| vm.to_text(v))
            .unwrap_or_else(|e| e.to_string())
    };
    let first = match r.eval("test.js", source) {
        Ok(v) => show(r, v),
        Err(e) => return e.to_string(),
    };
    if let Err(e) = r.run_jobs() {
        return e.to_string();
    }
    match r.eval("out.js", "typeof out === 'undefined' ? undefined : out") {
        Ok(v) if !v.is_undefined() => show(r, v),
        _ => first,
    }
}

pub(crate) fn run(source: &str) -> String {
    let limits = Limits {
        memory: 64 << 20,
        native_stack: 256 << 10,
        call_depth: 2000,
    };
    let mut r = Runtime::new(limits, Box::new(NoHost));
    r.set_budget(Some(200_000_000));
    run_with(&mut r, source)
}

/// Runs a script twice: normally, and with a collection at every step, which finds values
/// that nobody holds.
#[track_caller]
pub(crate) fn check(source: &str, expected: &str) {
    assert_eq!(run(source), expected, "{source}");
    let mut r = Runtime::new(Limits::default(), Box::new(NoHost));
    r.set_stress(true);
    assert_eq!(run_with(&mut r, source), expected, "with stress: {source}");
}
