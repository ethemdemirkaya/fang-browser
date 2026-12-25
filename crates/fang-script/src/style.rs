//! `element.style`, and what `getComputedStyle` gives back.

use crate::dom::set_attr;
use crate::table::Class;
use crate::world::{
    Part, Thing, add_thing, doc, page, part, text_arg, thing_class, thing_of, world,
};
use fang_css::Entry;
use fang_dom::NodeId;
use fang_js::{Args, HostClass, Key, Member, Res, Value, Vm, accessor, getter, method};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Styled {
    /// The `style` attribute.
    Inline(NodeId),
    /// After all rules. It cannot be changed.
    Computed(NodeId),
}

impl Styled {
    pub fn node(self) -> NodeId {
        let (Self::Inline(id) | Self::Computed(id)) = self;
        id
    }
}

/// Properties that Fang does not use yet. Scripts set them and look whether they exist, and a
/// "no" would send them ways for browsers of the past.
const OTHERS: &[&str] = &[
    "accent-color",
    "animation",
    "animation-delay",
    "animation-direction",
    "animation-duration",
    "animation-fill-mode",
    "animation-iteration-count",
    "animation-name",
    "animation-play-state",
    "animation-timing-function",
    "backface-visibility",
    "backdrop-filter",
    "background",
    "background-attachment",
    "background-clip",
    "background-image",
    "background-origin",
    "background-position",
    "background-position-x",
    "background-position-y",
    "background-repeat",
    "background-size",
    "border",
    "border-bottom",
    "border-color",
    "border-left",
    "border-radius",
    "border-right",
    "border-style",
    "border-top",
    "border-top-left-radius",
    "border-top-right-radius",
    "border-bottom-left-radius",
    "border-bottom-right-radius",
    "border-width",
    "box-shadow",
    "clip",
    "clip-path",
    "column-count",
    "column-width",
    "columns",
    "contain",
    "content",
    "counter-increment",
    "counter-reset",
    "cursor",
    "fill",
    "filter",
    "font",
    "font-feature-settings",
    "font-stretch",
    "font-variant",
    "grid-area",
    "hyphens",
    "image-rendering",
    "inset",
    "isolation",
    "list-style",
    "list-style-image",
    "list-style-position",
    "mask",
    "mask-image",
    "mix-blend-mode",
    "object-fit",
    "object-position",
    "outline",
    "outline-color",
    "outline-offset",
    "outline-style",
    "outline-width",
    "overflow",
    "overflow-anchor",
    "overflow-x",
    "overflow-y",
    "overscroll-behavior",
    "page-break-after",
    "page-break-before",
    "page-break-inside",
    "perspective",
    "pointer-events",
    "quotes",
    "resize",
    "scroll-behavior",
    "scroll-margin-top",
    "scroll-snap-align",
    "scroll-snap-type",
    "scrollbar-width",
    "stroke",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-width",
    "tab-size",
    "text-fill-color",
    "text-rendering",
    "text-shadow",
    "text-size-adjust",
    "text-underline-offset",
    "touch-action",
    "transform",
    "transform-origin",
    "transform-style",
    "transition",
    "transition-delay",
    "transition-duration",
    "transition-property",
    "transition-timing-function",
    "user-select",
    "will-change",
    "writing-mode",
    "zoom",
];

fn is_property(name: &str) -> bool {
    let plain = name.strip_prefix("-webkit-").unwrap_or(name);
    fang_css::knows(name) || OTHERS.contains(&plain) || fang_css::knows(plain)
}

/// The name in CSS for a property such as `backgroundColor`.
fn css_name(name: &str) -> Option<String> {
    if name == "cssFloat" {
        return Some("float".into());
    }
    let mut found = String::with_capacity(name.len() + 4);
    if name.starts_with("webkit") {
        found.push('-');
    }
    for c in name.chars() {
        match c {
            'A'..='Z' => found.extend(['-', c.to_ascii_lowercase()]),
            'a'..='z' | '-' => found.push(c),
            _ => return None,
        }
    }
    is_property(&found).then_some(found)
}

fn entries(vm: &mut Vm, id: NodeId) -> Vec<Entry> {
    let element = doc(vm).element(id);
    let text = element.and_then(|e| e.attr("style"));
    text.map_or(Vec::new(), fang_css::entries)
}

fn text(entries: &[Entry]) -> String {
    let mut out = String::new();
    for entry in entries {
        let important = if entry.important { " !important" } else { "" };
        let space = if out.is_empty() { "" } else { " " };
        out.push_str(&format!(
            "{space}{}: {}{important};",
            entry.name, entry.value
        ));
    }
    out
}

fn write(vm: &mut Vm, id: NodeId, entries: &[Entry]) {
    let text = text(entries);
    let old = doc(vm).element(id).and_then(|e| e.attr("style"));
    if old != Some(&*text) && !(old.is_none() && text.is_empty()) {
        set_attr(vm, id, "style", Some(&text));
    }
}

/// One side from a value for all four, such as `margin: 1px 2px`.
fn side(entries: &[Entry], name: &str) -> Option<String> {
    let (all, side) = name.rsplit_once('-')?;
    let at = ["top", "right", "bottom", "left"]
        .iter()
        .position(|own| *own == side)?;
    if !matches!(all, "margin" | "padding") {
        return None;
    }
    let entry = entries.iter().find(|e| e.name == all)?;
    let parts: Vec<_> = entry.value.split_ascii_whitespace().collect();
    let at = match (parts.len(), at) {
        (4.., at) => at,
        (3, 3) | (2, 3) => 1,
        (3, at) => at,
        (2, 2) => 0,
        (2, at) => at,
        _ => 0,
    };
    parts.get(at).map(|part| (*part).to_owned())
}

fn value(vm: &mut Vm, styled: Styled, name: &str) -> String {
    match styled {
        Styled::Computed(id) => match doc(vm).contains(id) {
            true => page(vm).style(id, name).unwrap_or_default(),
            false => String::new(),
        },
        Styled::Inline(id) => {
            let entries = entries(vm, id);
            let found = entries.iter().find(|e| e.name == name);
            let found = found.map(|e| e.value.clone());
            found.or_else(|| side(&entries, name)).unwrap_or_default()
        }
    }
}

fn change(vm: &mut Vm, styled: Styled, name: &str, value: &str, important: bool) -> Res<()> {
    let Styled::Inline(id) = styled else {
        return crate::world::fail(
            vm,
            "NoModificationAllowedError",
            "The styles of getComputedStyle cannot be changed",
        );
    };
    let value = value.trim();
    // It would end this property and begin another one.
    if value.contains([';', '{', '}']) && !value.contains(['(', '"', '\'']) {
        return Ok(());
    }
    let mut entries = entries(vm, id);
    let old = entries.iter().position(|e| e.name == name);
    if value.is_empty() {
        if old.is_none() {
            return Ok(());
        }
        entries.retain(|e| e.name != name);
    } else {
        let new = Entry {
            name: name.into(),
            value: value.into(),
            important,
        };
        // A value for all sides counts more than what was set for one before.
        let below = format!("{name}-");
        entries.retain(|e| !e.name.starts_with(&below) || name.starts_with("--"));
        match entries.iter().position(|e| e.name == name) {
            Some(at) => entries[at] = new,
            None => entries.push(new),
        }
    }
    write(vm, id, &entries);
    Ok(())
}

fn styled(vm: &mut Vm, at: u32) -> Option<Styled> {
    match world(vm).thing(at) {
        Some(Thing::Style(styled)) => Some(*styled),
        _ => None,
    }
}

fn get(vm: &mut Vm, id: u64, key: Key) -> Res<Option<Value>> {
    let Some(styled) = styled(vm, id as u32) else {
        return Ok(None);
    };
    match key {
        Key::Index(n) => {
            let Styled::Inline(id) = styled else {
                return Ok(None);
            };
            let entries = entries(vm, id);
            let name = entries.get(n as usize).map(|e| e.name.clone());
            Ok(name.map(|name| vm.string(&name)))
        }
        Key::Str(name) => {
            let name = vm.text(name).to_rust();
            let Some(name) = css_name(&name) else {
                return Ok(None);
            };
            let value = value(vm, styled, &name);
            Ok(Some(vm.string(&value)))
        }
        Key::Sym(_) => Ok(None),
    }
}

fn set(vm: &mut Vm, id: u64, key: Key, v: Value) -> Res<bool> {
    let (Some(styled), Key::Str(name)) = (styled(vm, id as u32), key) else {
        return Ok(false);
    };
    let name = vm.text(name).to_rust();
    let Some(name) = css_name(&name) else {
        return Ok(false);
    };
    let value = if v.is_null() {
        String::new()
    } else {
        vm.to_text(v)?
    };
    // With the word at the end it would be a wrong value.
    if !value.contains("!important") {
        change(vm, styled, &name, &value, false)?;
    }
    Ok(true)
}

fn keys(vm: &mut Vm, id: u64) -> Vec<Key> {
    let count = match styled(vm, id as u32) {
        Some(Styled::Inline(id)) => entries(vm, id).len(),
        _ => 0,
    };
    (0..count as u32).map(Key::Index).collect()
}

static STYLE: HostClass = HostClass {
    get: Some(get),
    set: Some(set),
    keys: Some(keys),
    ..thing_class("CSSStyleDeclaration")
};

/// `element.style`
pub(crate) fn inline(vm: &mut Vm, id: NodeId) -> Res<Value> {
    let class = (&STYLE, Class::CSSStyleDeclaration);
    part(vm, id, Part::Style, class, || {
        Thing::Style(Styled::Inline(id))
    })
}

pub(crate) fn computed(vm: &mut Vm, id: NodeId) -> Res<Value> {
    let proto = vm.class_proto(Class::CSSStyleDeclaration as u16);
    add_thing(vm, &STYLE, proto, Thing::Style(Styled::Computed(id)))
}

fn this(vm: &mut Vm, a: &Args) -> Res<Styled> {
    let at = thing_of(vm, a.this);
    match at.and_then(|at| styled(vm, at)) {
        Some(styled) => Ok(styled),
        None => vm.type_error("Illegal invocation"),
    }
}

/// A property as an argument, in small letters if its name allows that.
fn name(vm: &mut Vm, a: &Args) -> Res<String> {
    let name = text_arg(vm, a, 0)?;
    Ok(match name.starts_with("--") {
        true => name,
        false => name.to_ascii_lowercase(),
    })
}

pub(crate) const DECLARATION: &[Member] = &[
    accessor(
        "cssText",
        |vm, a| {
            let text = match this(vm, a)? {
                Styled::Inline(id) => text(&entries(vm, id)),
                Styled::Computed(_) => String::new(),
            };
            Ok(vm.string(&text))
        },
        |vm, a| {
            let new = text_arg(vm, a, 0)?;
            if let Styled::Inline(id) = this(vm, a)? {
                write(vm, id, &fang_css::entries(&new));
            }
            Ok(Value::UNDEFINED)
        },
    ),
    getter("length", |vm, a| {
        let count = match this(vm, a)? {
            Styled::Inline(id) => entries(vm, id).len(),
            Styled::Computed(_) => 0,
        };
        Ok(Value::int(count as i32))
    }),
    getter("parentRule", |_, _| Ok(Value::NULL)),
    method("item", 1, |vm, a| {
        let v = vm.arg(a, 0);
        let n = vm.to_uint32(v)? as usize;
        let name = match this(vm, a)? {
            Styled::Inline(id) => entries(vm, id).get(n).map(|e| e.name.clone()),
            Styled::Computed(_) => None,
        };
        Ok(vm.string(&name.unwrap_or_default()))
    }),
    method("getPropertyValue", 1, |vm, a| {
        let name = name(vm, a)?;
        let styled = this(vm, a)?;
        let value = value(vm, styled, &name);
        Ok(vm.string(&value))
    }),
    method("getPropertyPriority", 1, |vm, a| {
        let name = name(vm, a)?;
        let important = match this(vm, a)? {
            Styled::Inline(id) => {
                let entries = entries(vm, id);
                entries.iter().any(|e| e.name == name && e.important)
            }
            Styled::Computed(_) => false,
        };
        Ok(vm.string(if important { "important" } else { "" }))
    }),
    method("setProperty", 2, |vm, a| {
        let name = name(vm, a)?;
        let v = vm.arg(a, 1);
        let value = if v.is_null() {
            String::new()
        } else {
            vm.to_text(v)?
        };
        let v = vm.arg(a, 2);
        let important = match v.is_nullish() {
            true => false,
            false => vm.to_text(v)?.eq_ignore_ascii_case("important"),
        };
        let styled = this(vm, a)?;
        if name.starts_with("--") || is_property(&name) {
            change(vm, styled, &name, &value, important)?;
        }
        Ok(Value::UNDEFINED)
    }),
    method("removeProperty", 1, |vm, a| {
        let name = name(vm, a)?;
        let styled = this(vm, a)?;
        let old = value(vm, styled, &name);
        change(vm, styled, &name, "", false)?;
        Ok(vm.string(&old))
    }),
];
