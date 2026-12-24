//! Custom properties (`--name`) and `var()`.

use crate::parser::find;
use std::collections::HashMap;
use std::rc::Rc;

/// Longer results are treated as invalid. This stops values that double at every step.
const MAX_LENGTH: usize = 16 * 1024;
const MAX_DEPTH: usize = 32;

/// The custom properties set on one element. The others are looked up in its ancestors.
#[derive(Debug, Default)]
pub(crate) struct Vars {
    parent: Option<Rc<Vars>>,
    /// `None` marks a value that is invalid, for example because it refers to itself.
    own: HashMap<Box<str>, Option<Box<str>>>,
}

impl Vars {
    pub fn get(&self, name: &str) -> Option<&str> {
        let mut vars = self;
        loop {
            if let Some(value) = vars.own.get(name) {
                return value.as_deref();
            }
            vars = vars.parent.as_deref()?;
        }
    }

    /// Adds the properties in `raw` to those of the parent and resolves their `var()`.
    pub fn extend(parent: Option<Rc<Self>>, raw: HashMap<&str, &str>) -> Self {
        let mut resolver = Resolver {
            raw: &raw,
            done: HashMap::with_capacity(raw.len()),
            parent: parent.as_deref(),
        };
        for name in raw.keys() {
            resolver.value(name, 0);
        }
        Self {
            own: resolver.done,
            parent,
        }
    }

    /// Replaces every `var()` in `text`. `None` means that the declaration is invalid.
    pub fn expand(vars: Option<&Rc<Self>>, text: &str) -> Option<String> {
        Resolver {
            raw: &HashMap::new(),
            done: HashMap::new(),
            parent: vars.map(|vars| &**vars),
        }
        .expand(text, 0)
    }
}

struct Resolver<'a> {
    raw: &'a HashMap<&'a str, &'a str>,
    done: HashMap<Box<str>, Option<Box<str>>>,
    parent: Option<&'a Vars>,
}

impl Resolver<'_> {
    fn value(&mut self, name: &str, depth: usize) -> Option<String> {
        if let Some(value) = self.done.get(name) {
            return value.as_deref().map(Into::into);
        }
        let Some(raw) = self.raw.get(name) else {
            return self.parent?.get(name).map(Into::into);
        };
        // Until the value is known it counts as invalid, which also ends loops.
        self.done.insert(name.into(), None);
        let value = match raw.to_ascii_lowercase().as_str() {
            "initial" => None,
            "inherit" | "unset" => self.parent.and_then(|vars| vars.get(name)).map(Into::into),
            _ => self.expand(raw, depth + 1),
        };
        self.done
            .insert(name.into(), value.as_deref().map(Into::into));
        value
    }

    fn expand(&mut self, text: &str, depth: usize) -> Option<String> {
        if depth > MAX_DEPTH {
            return None;
        }
        let mut out = String::new();
        let mut rest = text;
        while let Some(start) = rest.find("var(") {
            out.push_str(&rest[..start]);
            let inner = &rest[start + 4..];
            let end = find(inner, b")");
            rest = inner.get(end + 1..).unwrap_or("");
            let inner = &inner[..end];
            let comma = find(inner, b",");
            let value = match self.value(inner[..comma].trim(), depth) {
                Some(value) => value,
                None => self.expand(inner.get(comma + 1..)?.trim(), depth + 1)?,
            };
            out.push_str(&value);
            if out.len() > MAX_LENGTH {
                return None;
            }
        }
        out.push_str(rest);
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_references() {
        let raw = [("--a", "1px"), ("--b", "calc(var(--a) + var(--no, 2px))")];
        let vars = Rc::new(Vars::extend(None, raw.into()));
        let child = Rc::new(Vars::extend(Some(vars.clone()), [("--a", "5px")].into()));
        let expand = |vars, text| Vars::expand(Some(vars), text);
        assert_eq!(
            expand(&vars, "x var(--b) y").as_deref(),
            Some("x calc(1px + 2px) y")
        );
        assert_eq!(expand(&child, "var(--a)").as_deref(), Some("5px"));
        // Inherited values were resolved where they were set.
        assert_eq!(
            expand(&child, "var(--b)").as_deref(),
            Some("calc(1px + 2px)")
        );
        assert_eq!(expand(&child, "var(--c)"), None);
        assert_eq!(expand(&child, "var(--c, var(--a))").as_deref(), Some("5px"));
        assert_eq!(expand(&child, "var(--c,)").as_deref(), Some(""));
    }

    #[test]
    fn limits_loops_and_growth() {
        let raw = [
            ("--a", "var(--b)"),
            ("--b", "var(--a)"),
            ("--c", "var(--c)"),
        ];
        let vars = Rc::new(Vars::extend(None, raw.into()));
        assert_eq!(Vars::expand(Some(&vars), "var(--a)"), None);

        let names: Vec<String> = (0..100).map(|n| format!("--{n}")).collect();
        let values: Vec<String> = (0..100)
            .map(|n| format!("var(--{0}) var(--{0}) x", n + 1))
            .collect();
        let raw = names.iter().zip(&values);
        let raw = raw.map(|(name, value)| (&**name, &**value)).collect();
        Vars::extend(None, raw);
        Vars::expand(None, &"var(--x,".repeat(10_000));
    }
}
