//! What the engine asks from the program around it.

use crate::value::Value;
use crate::vm::Vm;

/// What the host has for a module.
pub enum Loaded {
    Source(String),
    /// It is on its way. The host calls `Runtime::finish_import` later. Only possible for
    /// `import()`; a static import must be ready.
    Later,
    Failed(String),
}

/// The world outside. All methods have an answer that gives scripts nothing.
pub trait Host {
    /// Milliseconds since 1970 in UTC.
    fn now(&mut self) -> f64 {
        0.0
    }

    /// Difference of local time to UTC in minutes at a time in UTC, east is positive.
    fn time_zone(&mut self, _utc: f64) -> i32 {
        0
    }

    /// A start value for `Math.random`.
    fn seed(&mut self) -> u64 {
        0x9E37_79B9_7F4A_7C15
    }

    /// The full name of a module that `from` asks for.
    fn resolve_module(&mut self, name: &str, _from: &str) -> Result<String, String> {
        Ok(name.to_string())
    }

    /// The text of a module by its full name. `import` is set for `import()`.
    fn load_module(&mut self, _name: &str, _import: Option<ImportId>) -> Loaded {
        Loaded::Failed("modules are not available".into())
    }

    /// May a script turn text into code with `eval` or `new Function`?
    fn allow_eval(&mut self) -> bool {
        true
    }

    /// A promise was rejected and nobody listened, or somebody did only later.
    fn rejection(&mut self, _promise: Value, _reason: Value, _handled: bool) {}

    /// Gives `import.meta` its properties, usually `url`.
    fn import_meta(&mut self, name: &str) -> Vec<(String, String)> {
        vec![("url".into(), name.into())]
    }
}

/// A host that offers nothing.
pub struct NoHost;
impl Host for NoHost {}

/// An `import()` that waits for the host.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ImportId(pub(crate) u32);

impl Vm {
    /// Lets the host work while the runtime is borrowed.
    pub(crate) fn ask_host<T>(&mut self, f: impl FnOnce(&mut dyn Host) -> T) -> T {
        f(&mut *self.host)
    }
}
