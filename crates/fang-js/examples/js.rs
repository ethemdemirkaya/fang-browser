//! Runs script files, for trying things out: `cargo run -p fang-js --example js -- a.js`.
//! `--memory MB` and `--steps N` set limits for the files after them.

use std::time::Instant;

use fang_js::*;

fn main() {
    let mut limits = Limits::default();
    let mut steps = None;
    let mut args = std::env::args().skip(1);
    while let Some(file) = args.next() {
        let mut number = || args.next().and_then(|n| n.parse::<usize>().ok());
        if file == "--memory" {
            limits.memory = number().expect("a number of MB") << 20;
            continue;
        }
        if file == "--steps" {
            steps = Some(number().expect("a number of steps") as u64);
            continue;
        }
        let mut r = Runtime::new(limits, Box::new(NoHost));
        r.set_budget(steps);
        r.define_function("print", 1, |vm, a| {
            let v = vm.arg(a, 0);
            println!("{}", vm.to_text(v)?);
            Ok(Value::UNDEFINED)
        })
        .expect("a new runtime takes functions");
        r.define_function("clock", 0, |vm, _| {
            let start = vm.data.downcast_ref::<Instant>();
            Ok(Value::num(
                start.map_or(0.0, |s| s.elapsed().as_secs_f64() * 1000.0),
            ))
        })
        .expect("a new runtime takes functions");
        r.set_data(Box::new(Instant::now()));
        let source = match std::fs::read(&file) {
            Ok(s) => String::from_utf8_lossy(&s).into_owned(),
            Err(e) => return eprintln!("{file}: {e}"),
        };
        let start = Instant::now();
        let result = r.eval(&file, &source).and_then(|_| r.run_jobs());
        if let Err(e) = result {
            println!("{e}");
            if let ScriptError::Thrown { trace, .. } = e {
                for t in trace {
                    println!("  at {} {}:{}:{}", t.function, t.file, t.line, t.column);
                }
            }
        }
        eprintln!(
            "{file}: {:.1} ms, {} KB",
            start.elapsed().as_secs_f64() * 1000.0,
            r.memory() / 1024
        );
    }
}
