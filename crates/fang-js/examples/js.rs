//! Runs script files, for trying things out: `cargo run -p fang-js --example js -- a.js`.

use std::time::Instant;

use fang_js::*;

fn main() {
    let mut r = Runtime::new(Limits::default(), Box::new(NoHost));
    r.define_function("print", 1, |vm, a| {
        let v = vm.arg(a, 0);
        println!("{}", vm.to_text(v)?);
        Ok(Value::UNDEFINED)
    })
    .expect("a new runtime takes functions");
    for file in std::env::args().skip(1) {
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
