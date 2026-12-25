//! How the shapes of an SVG drawing are painted. The values are only kept as text, because
//! another library draws them.

/// Longer values are ignored.
const MAX_VECTOR: usize = 1024;

/// Properties that shapes inherit, sorted.
const NAMES: [&str; 15] = [
    "clip-rule",
    "fill",
    "fill-opacity",
    "fill-rule",
    "stop-color",
    "stop-opacity",
    "stroke",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-opacity",
    "stroke-width",
    "text-anchor",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VectorValue {
    pub name: &'static str,
    pub value: Box<str>,
    /// A rule set it for this element. Otherwise it is inherited, and an attribute of the
    /// element is stronger.
    pub own: bool,
}

/// The name of such a property.
pub(crate) fn name(name: &str) -> Option<&'static str> {
    Some(NAMES[NAMES.binary_search(&name).ok()?])
}

/// What an element has after `new` was set for it, in this order.
pub(crate) fn build(
    parent: &[VectorValue],
    new: Vec<(&'static str, Box<str>)>,
) -> Vec<VectorValue> {
    let mut out: Vec<VectorValue> = parent.to_vec();
    out.iter_mut().for_each(|value| value.own = false);
    for (name, value) in new {
        let inherits = matches!(&*value, "inherit" | "unset" | "initial" | "revert");
        if value.len() > MAX_VECTOR || inherits {
            continue;
        }
        out.retain(|old| old.name != name);
        out.push(VectorValue {
            name,
            value,
            own: true,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inherits_values_but_not_who_set_them() {
        assert!(NAMES.is_sorted());
        let fill = name("fill").unwrap();
        let first = build(&[], vec![(fill, "red".into()), (fill, "Blue".into())]);
        assert_eq!(first.len(), 1);
        assert!(first[0].own && &*first[0].value == "Blue");
        let next = build(&first, vec![(fill, "inherit".into())]);
        assert!(!next[0].own && &*next[0].value == "Blue");
        assert_eq!(name("width"), None);
    }
}
