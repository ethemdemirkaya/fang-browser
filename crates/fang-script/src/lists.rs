//! Lists of nodes that follow the document, and the lists of words in attributes.

use crate::dom::set_attr;
use crate::table::Class;
use crate::world::{
    Part, Thing, World, add_thing, doc, fail, part, thing_class, thing_of, world, wrap,
};
use fang_dom::{Element, Namespace, NodeId};
use fang_forms::Kind;
use fang_js::{Args, HostClass, Key, Member, Res, Value, Vm, accessor, getter, method};

/// What a list holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum What {
    Children,
    ChildNodes,
    /// Elements with this name: as written, and for HTML in small letters. `*` means all.
    Tags(String, String),
    /// Elements that have all these classes.
    Classes(Vec<String>),
    /// Elements with this `name`.
    Named(String),
    Links,
    Anchors,
    /// Elements with one of these names.
    Kinds(&'static [&'static str]),
    /// The controls of a form or `<fieldset>`.
    Controls,
    Options,
    Selected,
    /// Direct children with this name, such as the cells of a row.
    Own(&'static [&'static str]),
    Rows,
    /// The words of this attribute.
    Words(&'static str),
    /// Nodes that do not change any more. Their objects are here.
    Fixed(Vec<Value>),
}

pub(crate) struct List {
    of: NodeId,
    pub what: What,
    /// What was found at this version of the document.
    known: Option<(u64, Vec<NodeId>)>,
}

impl List {
    pub fn new(of: NodeId, what: What) -> Self {
        let known = None;
        Self { of, what, known }
    }

    pub fn node(&self) -> Option<NodeId> {
        (!matches!(self.what, What::Fixed(_))).then_some(self.of)
    }

    pub fn values(&self, to: &mut Vec<Value>) {
        if let What::Fixed(values) = &self.what {
            to.extend(values);
        }
    }
}

fn words(element: &Element, attribute: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for word in element
        .attr(attribute)
        .unwrap_or("")
        .split_ascii_whitespace()
    {
        if !found.iter().any(|own| own == word) {
            found.push(word.to_owned());
        }
    }
    found
}

pub(crate) fn find(world: &World, of: NodeId, what: &What) -> Vec<NodeId> {
    let doc = world.doc();
    let below = |wanted: &dyn Fn(NodeId, &Element) -> bool| {
        let all = doc.subtree(of).skip(1);
        let found = all.filter(|id| doc.element(*id).is_some_and(|e| wanted(*id, e)));
        found.collect()
    };
    let is_html = |e: &Element| e.namespace == Namespace::Html;
    match what {
        What::Children => doc
            .children(of)
            .filter(|id| doc.element(*id).is_some())
            .collect(),
        What::ChildNodes => doc.children(of).collect(),
        What::Tags(name, _) if name == "*" => below(&|_, _| true),
        What::Tags(name, small) => below(&|_, e| match is_html(e) {
            true => *e.name == **small,
            false => *e.name == **name,
        }),
        What::Classes(classes) if classes.is_empty() => Vec::new(),
        What::Classes(classes) => below(&|_, e| classes.iter().all(|class| e.has_class(class))),
        What::Named(name) => below(&|_, e| is_html(e) && e.attr("name") == Some(name)),
        What::Links => below(&|_, e| {
            matches!(&*e.name, "a" | "area") && is_html(e) && e.attr("href").is_some()
        }),
        What::Anchors => below(&|_, e| &*e.name == "a" && is_html(e) && e.attr("name").is_some()),
        What::Kinds(names) => below(&|_, e| is_html(e) && names.contains(&&*e.name)),
        What::Controls => {
            let is_form = doc.element(of).is_some_and(|e| &*e.name == "form");
            let listed = |id: &NodeId| match doc.element(*id) {
                Some(e) => {
                    Kind::of(e).is_some_and(|kind| kind != Kind::Image)
                        || matches!(&*e.name, "fieldset" | "output" | "object")
                }
                None => false,
            };
            if is_form {
                let own = |id: &NodeId| fang_forms::form_of(doc, *id) == Some(of);
                let root = crate::dom::top(doc, of);
                let all = doc.subtree(root).filter(listed);
                all.filter(own).collect()
            } else {
                doc.subtree(of).skip(1).filter(listed).collect()
            }
        }
        What::Options => fang_forms::options(doc, of),
        What::Selected => match &world.page {
            Some(page) => page.controls().chosen(doc, of),
            None => Vec::new(),
        },
        What::Own(names) => (doc.children(of))
            .filter(|id| doc.element(*id).is_some_and(|e| names.contains(&&*e.name)))
            .collect(),
        What::Rows => {
            let named = |id: NodeId, names: &[&str]| {
                doc.element(id).is_some_and(|e| names.contains(&&*e.name))
            };
            let rows = |of| doc.children(of).filter(move |id| named(*id, &["tr"]));
            let parts = |names: &'static [&'static str]| {
                doc.children(of).filter(move |id| named(*id, names))
            };
            let mut found: Vec<_> = parts(&["thead"]).flat_map(rows).collect();
            for id in parts(&["tbody", "tr"]) {
                match named(id, &["tr"]) {
                    true => found.push(id),
                    false => found.extend(rows(id)),
                }
            }
            found.extend(parts(&["tfoot"]).flat_map(rows));
            found
        }
        What::Words(_) | What::Fixed(_) => Vec::new(),
    }
}

fn list(world: &mut World, at: u32) -> Option<&mut List> {
    match world.thing_mut(at) {
        Some(Thing::List(list)) => Some(list),
        _ => None,
    }
}

/// The nodes of a list that follows the document.
fn nodes(vm: &mut Vm, at: u32) -> Vec<NodeId> {
    let world = world(vm);
    let version = world.version;
    let Some(own) = list(world, at) else {
        return Vec::new();
    };
    if let Some((known, nodes)) = &own.known
        && *known == version
    {
        return nodes.clone();
    }
    let (of, what) = (own.of, own.what.clone());
    let found = find(world, of, &what);
    if let Some(own) = list(world, at) {
        own.known = Some((version, found.clone()));
    }
    found
}

/// One node of a list, without a copy of the rest.
fn node(vm: &mut Vm, at: u32, n: usize) -> Option<NodeId> {
    let version = world(vm).version;
    if let Some(own) = list(world(vm), at)
        && let Some((known, nodes)) = &own.known
        && *known == version
    {
        return nodes.get(n).copied();
    }
    nodes(vm, at).get(n).copied()
}

enum Item {
    Value(Value),
    Word(String),
}

fn item(vm: &mut Vm, at: u32, n: usize) -> Option<Item> {
    let own = list(world(vm), at)?;
    let of = own.of;
    match &own.what {
        What::Fixed(values) => values.get(n).map(|v| Item::Value(*v)),
        What::Words(attribute) => {
            let attribute = *attribute;
            let words = words(doc(vm).element(of)?, attribute);
            words.into_iter().nth(n).map(Item::Word)
        }
        _ => {
            let id = node(vm, at, n)?;
            Some(Item::Value(wrap(vm, id)))
        }
    }
}

fn length(vm: &mut Vm, at: u32) -> usize {
    let Some(own) = list(world(vm), at) else {
        return 0;
    };
    let of = own.of;
    match &own.what {
        What::Fixed(values) => values.len(),
        What::Words(attribute) => {
            let attribute = *attribute;
            let element = doc(vm).element(of);
            element.map_or(0, |e| words(e, attribute).len())
        }
        _ => {
            nodes(vm, at);
            let own = list(world(vm), at);
            own.and_then(|own| own.known.as_ref())
                .map_or(0, |(_, nodes)| nodes.len())
        }
    }
}

/// The first element of a list with this id or name.
fn named(vm: &mut Vm, at: u32, name: &str) -> Option<NodeId> {
    if name.is_empty() {
        return None;
    }
    let all = nodes(vm, at);
    let doc = doc(vm);
    let is = |id: &NodeId, attribute| {
        let element = doc.element(*id);
        element.is_some_and(|e| e.attr(attribute) == Some(name))
    };
    let mut all = all.into_iter();
    all.find(|id| is(id, "id") || is(id, "name"))
}

/// Whether `list.name` finds elements.
fn has_names(what: &What) -> bool {
    !matches!(
        what,
        What::ChildNodes | What::Words(_) | What::Fixed(_) | What::Named(_)
    )
}

fn get(vm: &mut Vm, id: u64, key: Key) -> Res<Option<Value>> {
    let at = id as u32;
    match key {
        Key::Index(n) => Ok(match item(vm, at, n as usize) {
            Some(Item::Value(v)) => Some(v),
            Some(Item::Word(word)) => Some(vm.string(&word)),
            None => None,
        }),
        Key::Str(name) => {
            if !list(world(vm), at).is_some_and(|list| has_names(&list.what)) {
                return Ok(None);
            }
            let name = vm.text(name).to_rust();
            // What the class has itself comes first.
            if MEMBERS.contains(&name.as_str()) {
                return Ok(None);
            }
            let found = named(vm, at, &name);
            Ok(found.map(|id| wrap(vm, id)))
        }
        Key::Sym(_) => Ok(None),
    }
}

const MEMBERS: &[&str] = &[
    "length",
    "item",
    "namedItem",
    "constructor",
    "add",
    "remove",
];

fn keys(vm: &mut Vm, id: u64) -> Vec<Key> {
    let length = length(vm, id as u32);
    (0..length as u32).map(Key::Index).collect()
}

/// `options[n] = option` and `options.length = n` change a `<select>`.
fn set(vm: &mut Vm, id: u64, key: Key, value: Value) -> Res<bool> {
    let Some(own) = list(world(vm), id as u32) else {
        return Ok(false);
    };
    let (of, is_options) = (own.of, own.what == What::Options);
    if !is_options {
        // Numbers cannot be written over, other names are up to the script.
        return Ok(matches!(key, Key::Index(_)));
    }
    let count = length(vm, id as u32);
    match key {
        Key::Index(n) => {
            let old = node(vm, id as u32, n as usize);
            if value.is_null() {
                if let Some(old) = old {
                    crate::dom::remove(vm, old)?;
                }
                return Ok(true);
            }
            let Some(new) = crate::world::node_of(vm, value) else {
                return vm.type_error("the value is not an option");
            };
            match old {
                Some(old) if old != new => {
                    let parent = doc(vm).parent(old).unwrap_or(of);
                    crate::dom::insert(vm, parent, new, Some(old))?;
                    crate::dom::remove(vm, old)?;
                }
                Some(_) => {}
                None => crate::dom::insert(vm, of, new, None)?,
            }
            Ok(true)
        }
        Key::Str(name) if vm.text(name).is("length") => {
            let new = vm.to_uint32(value)? as usize;
            set_length(vm, of, count, new)?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// Adds empty options to a `<select>`, or takes some away.
pub(crate) fn set_length(vm: &mut Vm, select: NodeId, old: usize, new: usize) -> Res<()> {
    if new < old {
        let options = fang_forms::options(doc(vm), select);
        for id in options.into_iter().skip(new) {
            crate::dom::remove(vm, id)?;
        }
    }
    for _ in old..new.min(100_000) {
        let id = crate::dom::new_element(vm, "option", Namespace::Html)?;
        crate::dom::insert(vm, select, id, None)?;
    }
    Ok(())
}

pub(crate) static LIST: HostClass = HostClass {
    get: Some(get),
    set: Some(set),
    keys: Some(keys),
    ..thing_class("List")
};

fn class_for(what: &What) -> Class {
    match what {
        What::ChildNodes | What::Named(_) | What::Fixed(_) => Class::NodeList,
        What::Controls => Class::HTMLFormControlsCollection,
        What::Options => Class::HTMLOptionsCollection,
        What::Words(_) => Class::DOMTokenList,
        _ => Class::HTMLCollection,
    }
}

/// A new list. Two of the same kind are different objects.
pub(crate) fn new(vm: &mut Vm, of: NodeId, what: What) -> Res<Value> {
    let proto = vm.class_proto(class_for(&what) as u16);
    add_thing(vm, &LIST, proto, Thing::List(List::new(of, what)))
}

/// The list of an element that is always the same object.
pub(crate) fn own(vm: &mut Vm, of: NodeId, name: Part, what: What) -> Res<Value> {
    let class = class_for(&what);
    part(vm, of, name, (&LIST, class), || {
        Thing::List(List::new(of, what))
    })
}

/// A list of nodes that does not change.
pub(crate) fn fixed(vm: &mut Vm, ids: &[NodeId]) -> Res<Value> {
    vm.tick(ids.len())?;
    let values = ids.iter().map(|id| wrap(vm, *id)).collect();
    let root = doc(vm).root();
    new(vm, root, What::Fixed(values))
}

fn this(vm: &mut Vm, a: &Args) -> Res<u32> {
    let at = thing_of(vm, a.this);
    match at.filter(|at| list(world(vm), *at).is_some()) {
        Some(at) => Ok(at),
        None => vm.type_error("Illegal invocation"),
    }
}

fn get_length(vm: &mut Vm, a: &Args) -> Res<Value> {
    let at = this(vm, a)?;
    Ok(Value::int(length(vm, at) as i32))
}

fn get_item(vm: &mut Vm, a: &Args) -> Res<Value> {
    let at = this(vm, a)?;
    let v = vm.arg(a, 0);
    let n = vm.to_uint32(v)?;
    let found = get(vm, at.into(), Key::Index(n))?;
    Ok(found.unwrap_or(Value::NULL))
}

fn named_item(vm: &mut Vm, a: &Args) -> Res<Value> {
    let at = this(vm, a)?;
    let name = crate::world::text_arg(vm, a, 0)?;
    let found = named(vm, at, &name);
    Ok(crate::world::wrap_some(vm, found))
}

pub(crate) const NODES: &[Member] = &[
    getter("length", get_length),
    method("item", 1, get_item),
    Member::LikeArray,
];

pub(crate) const COLLECTION: &[Member] = &[
    getter("length", get_length),
    method("item", 1, get_item),
    method("namedItem", 1, named_item),
    Member::Iterator(fang_js::native("values", 0, iterate, "")),
];

pub(crate) fn iterate(vm: &mut Vm, a: &Args) -> Res<Value> {
    // Arrays have an iterator that works for everything with a length.
    let array = vm.array(Vec::new());
    let values = vm.get_name(array, "values")?;
    vm.call(values, a.this, &[])
}

fn select_of(vm: &mut Vm, a: &Args) -> Res<NodeId> {
    let at = this(vm, a)?;
    match list(world(vm), at) {
        Some(list) => Ok(list.of),
        None => vm.type_error("Illegal invocation"),
    }
}

/// `add(option, before)` for `<select>` and its options.
pub(crate) fn add_option(vm: &mut Vm, a: &Args, select: NodeId) -> Res<Value> {
    let new = crate::world::node_arg(vm, a, 0)?;
    let v = vm.arg(a, 1);
    let before = match crate::world::node_of(vm, v) {
        Some(id) => Some(id),
        None if v.is_nullish() => None,
        None => {
            let n = vm.to_uint32(v)? as usize;
            fang_forms::options(doc(vm), select).get(n).copied()
        }
    };
    let parent = before.and_then(|id| doc(vm).parent(id)).unwrap_or(select);
    crate::dom::insert(vm, parent, new, before)?;
    Ok(Value::UNDEFINED)
}

pub(crate) const OPTIONS: &[Member] = &[
    accessor("length", get_length, |vm, a| {
        let at = this(vm, a)?;
        let v = vm.arg(a, 0);
        let key = vm.key("length");
        set(vm, at.into(), key, v)?;
        Ok(Value::UNDEFINED)
    }),
    accessor(
        "selectedIndex",
        |vm, a| {
            let select = select_of(vm, a)?;
            Ok(Value::int(crate::html::selected_index(vm, select)))
        },
        |vm, a| {
            let select = select_of(vm, a)?;
            let v = vm.arg(a, 0);
            let n = vm.to_int32(v)?;
            crate::html::select_index(vm, select, n);
            Ok(Value::UNDEFINED)
        },
    ),
    method("add", 1, |vm, a| {
        let select = select_of(vm, a)?;
        add_option(vm, a, select)
    }),
    method("remove", 1, |vm, a| {
        let select = select_of(vm, a)?;
        let v = vm.arg(a, 0);
        let n = vm.to_uint32(v)? as usize;
        if let Some(id) = fang_forms::options(doc(vm), select).get(n).copied() {
            crate::dom::remove(vm, id)?;
        }
        Ok(Value::UNDEFINED)
    }),
];

// `classList` and similar

/// The words of the list that the function was called on.
fn tokens(vm: &mut Vm, a: &Args) -> Res<(NodeId, &'static str, Vec<String>)> {
    let at = this(vm, a)?;
    if let Some(own) = list(world(vm), at)
        && let What::Words(attribute) = own.what
    {
        let of = own.of;
        let element = doc(vm).element(of);
        let words = element.map_or(Vec::new(), |e| words(e, attribute));
        return Ok((of, attribute, words));
    }
    vm.type_error("Illegal invocation")
}

/// The word that is an argument. It must be one.
fn word(vm: &mut Vm, a: &Args, n: usize) -> Res<String> {
    let word = crate::world::text_arg(vm, a, n)?;
    if word.is_empty() {
        return fail(vm, "SyntaxError", "The token must not be empty");
    }
    if word.contains(|c: char| c.is_ascii_whitespace()) {
        return fail(vm, "InvalidCharacterError", "The token contains a space");
    }
    Ok(word)
}

fn write(vm: &mut Vm, of: NodeId, attribute: &str, words: &[String]) {
    let element = doc(vm).element(of);
    let old = element.and_then(|e| e.attr(attribute));
    if old.is_none() && words.is_empty() {
        return;
    }
    let text = words.join(" ");
    if old != Some(&*text) {
        set_attr(vm, of, attribute, Some(&text));
    }
}

pub(crate) const TOKENS: &[Member] = &[
    getter("length", get_length),
    method("item", 1, get_item),
    accessor(
        "value",
        |vm, a| {
            let (of, attribute, _) = tokens(vm, a)?;
            let element = doc(vm).element(of);
            let text = element
                .and_then(|e| e.attr(attribute))
                .unwrap_or("")
                .to_owned();
            Ok(vm.string(&text))
        },
        |vm, a| {
            let (of, attribute, _) = tokens(vm, a)?;
            let text = crate::world::text_arg(vm, a, 0)?;
            set_attr(vm, of, attribute, Some(&text));
            Ok(Value::UNDEFINED)
        },
    ),
    method("add", 0, |vm, a| {
        let new = (0..a.len)
            .map(|n| word(vm, a, n))
            .collect::<Res<Vec<_>>>()?;
        let (of, attribute, mut words) = tokens(vm, a)?;
        for word in new {
            if !words.contains(&word) {
                words.push(word);
            }
        }
        write(vm, of, attribute, &words);
        Ok(Value::UNDEFINED)
    }),
    method("remove", 0, |vm, a| {
        let old = (0..a.len)
            .map(|n| word(vm, a, n))
            .collect::<Res<Vec<_>>>()?;
        let (of, attribute, mut words) = tokens(vm, a)?;
        words.retain(|word| !old.contains(word));
        write(vm, of, attribute, &words);
        Ok(Value::UNDEFINED)
    }),
    method("toggle", 1, |vm, a| {
        let word = word(vm, a, 0)?;
        let force = vm.arg(a, 1);
        let (of, attribute, mut words) = tokens(vm, a)?;
        let has = words.contains(&word);
        let wanted = if force.is_undefined() {
            !has
        } else {
            vm.to_bool(force)
        };
        if has && !wanted {
            words.retain(|own| *own != word);
        } else if !has && wanted {
            words.push(word);
        } else {
            return Ok(Value::bool(wanted));
        }
        write(vm, of, attribute, &words);
        Ok(Value::bool(wanted))
    }),
    method("contains", 1, |vm, a| {
        let word = crate::world::text_arg(vm, a, 0)?;
        let (_, _, words) = tokens(vm, a)?;
        Ok(Value::bool(words.contains(&word)))
    }),
    method("replace", 2, |vm, a| {
        let (old, new) = (word(vm, a, 0)?, word(vm, a, 1)?);
        let (of, attribute, mut words) = tokens(vm, a)?;
        let Some(at) = words.iter().position(|word| *word == old) else {
            return Ok(Value::FALSE);
        };
        words.retain(|word| *word != new || old == new);
        let at = at.min(words.len());
        match words.iter().position(|word| *word == old) {
            Some(at) => words[at] = new,
            None => words.insert(at, new),
        }
        write(vm, of, attribute, &words);
        Ok(Value::TRUE)
    }),
    method("supports", 1, |vm, a| {
        let word = crate::world::text_arg(vm, a, 0)?.to_ascii_lowercase();
        let known = [
            "stylesheet",
            "icon",
            "preload",
            "alternate",
            "modulepreload",
        ];
        Ok(Value::bool(known.contains(&word.as_str())))
    }),
    method("toString", 0, |vm, a| {
        let (of, attribute, _) = tokens(vm, a)?;
        let element = doc(vm).element(of);
        let text = element
            .and_then(|e| e.attr(attribute))
            .unwrap_or("")
            .to_owned();
        Ok(vm.string(&text))
    }),
    Member::LikeArray,
];
