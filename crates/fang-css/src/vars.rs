//! Custom properties (`--name`) and `var()`.

use crate::parser::find;
use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;

/// Longer results are treated as invalid. This stops values that double at every step.
const MAX_LENGTH: usize = 16 * 1024;
const MAX_DEPTH: usize = 32;

/// What `@property` says about a custom property.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Registered {
    pub initial: Option<Box<str>>,
    pub inherits: bool,
}

pub(crate) type Registry = HashMap<Box<str>, Registered>;

/// The custom properties set on one element. The others are looked up in its ancestors.
#[derive(Debug, Default)]
pub(crate) struct Vars {
    parent: Option<Rc<Vars>>,
    /// `None` marks a value that is invalid, for example because it refers to itself.
    own: HashMap<Box<str>, Option<Box<str>>>,
    /// What children get, if it is not everything.
    below: OnceCell<Option<Rc<Vars>>>,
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

    /// The properties that children start with. They share the result, as equal styles do.
    pub fn inherited(vars: &Option<Rc<Self>>, registry: &Registry) -> Option<Rc<Self>> {
        let own = vars.as_ref()?;
        let stays = |name: &str| registry.get(name).is_some_and(|known| !known.inherits);
        if registry.is_empty() || !own.own.keys().any(|name| stays(name)) {
            return vars.clone();
        }
        let below = own.below.get_or_init(|| {
            let kept = own.own.iter().filter(|(name, _)| !stays(name));
            let kept: HashMap<_, _> = kept.map(|(k, v)| (k.clone(), v.clone())).collect();
            if kept.is_empty() {
                return own.parent.clone();
            }
            Some(Rc::new(Self {
                parent: own.parent.clone(),
                own: kept,
                below: OnceCell::new(),
            }))
        });
        below.clone()
    }

    /// Adds the properties in `raw` to those of the parent and resolves their `var()`.
    pub fn extend(parent: Option<Rc<Self>>, raw: HashMap<&str, &str>, registry: &Registry) -> Self {
        let mut resolver = Resolver {
            raw: &raw,
            done: HashMap::with_capacity(raw.len()),
            parent: parent.as_deref(),
            registry,
        };
        for name in raw.keys() {
            resolver.value(name, 0);
        }
        Self {
            own: resolver.done,
            parent,
            below: OnceCell::new(),
        }
    }

    /// Replaces every `var()` in `text`. `None` means that the declaration is invalid.
    pub fn expand(vars: Option<&Rc<Self>>, text: &str, registry: &Registry) -> Option<String> {
        Resolver {
            raw: &HashMap::new(),
            done: HashMap::new(),
            parent: vars.map(|vars| &**vars),
            registry,
        }
        .expand(text, 0)
    }
}

struct Resolver<'a> {
    raw: &'a HashMap<&'a str, &'a str>,
    done: HashMap<Box<str>, Option<Box<str>>>,
    parent: Option<&'a Vars>,
    registry: &'a Registry,
}

impl Resolver<'_> {
    fn value(&mut self, name: &str, depth: usize) -> Option<String> {
        if let Some(value) = self.done.get(name) {
            return value.as_deref().map(Into::into);
        }
        let Some(raw) = self.raw.get(name) else {
            let known = self.registry.get(name);
            let found = self.parent.and_then(|vars| match known {
                // Ancestors were already left out, so there is no need to search them.
                Some(known) if !known.inherits => vars.own.get(name)?.as_deref(),
                _ => vars.get(name),
            });
            let found = found.or_else(|| known?.initial.as_deref());
            return found.map(Into::into);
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
            // Values never grow together: "var(--a)var(--b)" are two words.
            let is_word = |c: char| c.is_alphanumeric() || matches!(c, '%' | ')' | '"');
            if out.ends_with(is_word) {
                out.push(' ');
            }
            out.push_str(&value);
            if rest.starts_with(char::is_alphanumeric) {
                out.push(' ');
            }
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

    fn extend(parent: Option<Rc<Vars>>, raw: HashMap<&str, &str>) -> Vars {
        Vars::extend(parent, raw, &Registry::new())
    }

    fn expand(vars: Option<&Rc<Vars>>, text: &str) -> Option<String> {
        Vars::expand(vars, text, &Registry::new())
    }

    #[test]
    fn knows_registered_properties() {
        let known = |initial: &str, inherits| Registered {
            initial: Some(initial.into()),
            inherits,
        };
        let registry = [
            ("--x".into(), known("0", false)),
            ("--y".into(), known("7px", true)),
        ];
        let registry = Registry::from(registry);
        let raw = [("--x", "1px"), ("--y", "2px")];
        let vars = Some(Rc::new(Vars::extend(None, raw.into(), &registry)));
        let expand = |vars: &Option<Rc<Vars>>| {
            Vars::expand(vars.as_ref(), "var(--x)var(--y)", &registry).unwrap()
        };
        assert_eq!(expand(&vars), "1px 2px");
        let below = Vars::inherited(&vars, &registry);
        assert_eq!(expand(&below), "0 2px");
        assert_eq!(expand(&None), "0 7px");
        // All children share it, and it stays the same further down.
        let again = Vars::inherited(&vars, &registry);
        assert!(Rc::ptr_eq(below.as_ref().unwrap(), &again.unwrap()));
        let deeper = Vars::inherited(&below, &registry);
        assert!(Rc::ptr_eq(&below.unwrap(), &deeper.unwrap()));
    }

    #[test]
    fn resolves_references() {
        let raw = [("--a", "1px"), ("--b", "calc(var(--a) + var(--no, 2px))")];
        let vars = Rc::new(extend(None, raw.into()));
        let child = Rc::new(extend(Some(vars.clone()), [("--a", "5px")].into()));
        let expand = |vars, text| expand(Some(vars), text);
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
        let vars = Rc::new(extend(None, raw.into()));
        assert_eq!(expand(Some(&vars), "var(--a)"), None);

        let names: Vec<String> = (0..100).map(|n| format!("--{n}")).collect();
        let values: Vec<String> = (0..100)
            .map(|n| format!("var(--{0}) var(--{0}) x", n + 1))
            .collect();
        let raw = names.iter().zip(&values);
        let raw = raw.map(|(name, value)| (&**name, &**value)).collect();
        extend(None, raw);
        expand(None, &"var(--x,".repeat(10_000));
    }
}
