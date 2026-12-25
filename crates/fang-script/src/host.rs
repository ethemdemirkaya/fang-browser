//! What the engine asks for: the time, chance and modules.

use fang_js::{Host, ImportId, Loaded, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};
use url::Url;

/// What the host and the rest share.
#[derive(Default)]
pub(crate) struct Shared {
    /// Names from `<script type=importmap>`, the longest first.
    pub names: Vec<(String, String)>,
    /// Calls of `import()` that wait for a file.
    pub imports: Vec<(ImportId, String)>,
    /// Promises that were rejected while nobody listened, with the reason.
    pub rejected: Vec<(Value, Value)>,
    /// Modules that are written in the page, with the address of the page.
    pub inline: HashMap<String, String>,
}

pub(crate) type Link = Rc<RefCell<Shared>>;

impl Shared {
    /// The address of a module that `from` asks for.
    pub fn resolve(&self, name: &str, from: &str) -> Result<String, String> {
        let from = self.inline.get(from).map_or(from, String::as_str);
        let relative = ["/", "./", "../"]
            .iter()
            .any(|start| name.starts_with(start));
        let url = match Url::parse(from) {
            Ok(from) if relative => from.join(name).ok(),
            _ => Url::parse(name).ok(),
        };
        let full = url.as_ref().map_or(name, Url::as_str);
        for (own, to) in &self.names {
            let rest = match own.ends_with('/') {
                true => full.strip_prefix(own.as_str()),
                false => (full == own).then_some(""),
            };
            if let Some(rest) = rest {
                return Ok(format!("{to}{rest}"));
            }
        }
        match url.filter(|url| matches!(url.scheme(), "http" | "https" | "blob" | "data")) {
            Some(url) => Ok(url.into()),
            None => Err(format!("cannot find the module \"{name}\"")),
        }
    }
}

pub(crate) struct PageHost {
    pub shared: Link,
    /// Difference of the local time to UTC in minutes, at a time in UTC.
    pub zone: fn(f64) -> i32,
}

/// Random bytes, from Windows.
pub(crate) fn random(to: &mut [u8]) -> bool {
    getrandom::fill(to).is_ok()
}

impl Host for PageHost {
    fn now(&mut self) -> f64 {
        let time = SystemTime::now().duration_since(UNIX_EPOCH);
        time.map_or(0.0, |time| time.as_millis() as f64)
    }

    fn time_zone(&mut self, utc: f64) -> i32 {
        (self.zone)(utc)
    }

    fn seed(&mut self) -> u64 {
        let mut bytes = [0; 8];
        random(&mut bytes);
        u64::from_le_bytes(bytes)
    }

    fn resolve_module(&mut self, name: &str, from: &str) -> Result<String, String> {
        self.shared.borrow().resolve(name, from)
    }

    fn load_module(&mut self, name: &str, import: Option<ImportId>) -> Loaded {
        match import {
            Some(id) => {
                self.shared.borrow_mut().imports.push((id, name.to_owned()));
                Loaded::Later
            }
            None => Loaded::Failed("it did not arrive".into()),
        }
    }

    fn rejection(&mut self, promise: Value, reason: Value, handled: bool) {
        let rejected = &mut self.shared.borrow_mut().rejected;
        if handled {
            rejected.retain(|(own, _)| *own != promise);
        } else {
            rejected.push((promise, reason));
        }
    }

    fn import_meta(&mut self, name: &str) -> Vec<(String, String)> {
        let shared = self.shared.borrow();
        let url = shared.inline.get(name).map_or(name, String::as_str);
        vec![("url".into(), url.into())]
    }
}
