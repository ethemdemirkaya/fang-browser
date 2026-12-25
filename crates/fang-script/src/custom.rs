//! Custom elements: classes of the page for its own tags.

use crate::dom::{is_connected, new_element};
use crate::events::report;
use crate::world::{doc, fail, node_of, text_arg, world, wrap, wrap_as};
use fang_dom::{Document, Namespace, NodeId};
use fang_js::{Abrupt, Args, Key, ObjId, Res, Value, Vm};
use std::collections::{HashMap, VecDeque};

const MAX_DEFINITIONS: usize = 10_000;

struct Definition {
    class: Value,
    connected: Value,
    disconnected: Value,
    adopted: Value,
    changed: Value,
    watched: Vec<String>,
}

enum Reaction {
    Upgrade,
    Connected,
    Disconnected,
    Changed(Box<str>, Option<Box<str>>, Option<Box<str>>),
}

#[derive(Default)]
pub(crate) struct Customs {
    names: HashMap<String, usize>,
    list: Vec<Definition>,
    /// Elements that got their class, and those where that failed.
    done: HashMap<NodeId, Option<usize>>,
    queue: VecDeque<(NodeId, Reaction)>,
    /// Elements whose constructor runs now, with their class.
    making: Vec<(NodeId, usize)>,
    /// Promises of `whenDefined`.
    waiting: Vec<(String, Value)>,
}

impl Customs {
    pub fn values(&self, to: &mut Vec<Value>) {
        for d in &self.list {
            to.extend([d.class, d.connected, d.disconnected, d.adopted, d.changed]);
        }
        to.extend(self.waiting.iter().map(|(_, promise)| *promise));
    }

    pub fn is_used(&self) -> bool {
        !self.list.is_empty()
    }

    pub fn is_custom(&self, id: NodeId) -> bool {
        !self.done.is_empty() && self.done.contains_key(&id)
    }

    pub fn prune(&mut self, doc: &Document) {
        self.done.retain(|id, _| doc.contains(*id));
    }

    fn definition(&self, doc: &Document, id: NodeId) -> Option<usize> {
        let element = doc.element(id)?;
        if element.namespace != Namespace::Html {
            return None;
        }
        // `<button is=my-button>` uses the name in the attribute.
        let name = if element.name.contains('-') {
            &element.name
        } else {
            element.attr("is")?
        };
        self.names.get(name).copied()
    }
}

fn is_valid(name: &str) -> bool {
    let reserved = [
        "annotation-xml",
        "color-profile",
        "font-face",
        "font-face-src",
        "font-face-uri",
        "font-face-format",
        "font-face-name",
        "missing-glyph",
    ];
    name.starts_with(|c: char| c.is_ascii_lowercase())
        && name.contains('-')
        && !name.contains(|c: char| c.is_ascii_uppercase() || c.is_ascii_whitespace() || c == '/')
        && !reserved.contains(&name)
}

/// `customElements.define(name, class)`.
pub(crate) fn define(vm: &mut Vm, a: &Args) -> Res<Value> {
    let name = text_arg(vm, a, 0)?;
    let class = vm.arg(a, 1);
    if !vm.is_constructor(class) {
        return vm.type_error("parameter 2 is not a constructor");
    }
    if !is_valid(&name) {
        return fail(
            vm,
            "SyntaxError",
            &format!("\"{name}\" is not a valid name"),
        );
    }
    let known = |world: &Customs| {
        world.names.contains_key(&name) || world.list.iter().any(|d| d.class == class)
    };
    if known(&world(vm).custom) || world(vm).custom.list.len() >= MAX_DEFINITIONS {
        return fail(
            vm,
            "NotSupportedError",
            "The name or the class is already in use",
        );
    }
    let object = class.as_obj().unwrap_or(vm.global);
    let proto = vm.get_name(object, "prototype")?;
    let Some(proto) = proto.as_obj() else {
        return vm.type_error("the prototype is not an object");
    };
    let mut callback = |name| -> Res<Value> {
        let f = vm.get_name(proto, name)?;
        if !f.is_undefined() && !vm.is_callable(f) {
            return vm.type_error("a callback is not a function");
        }
        Ok(vm.hold(f))
    };
    let connected = callback("connectedCallback")?;
    let disconnected = callback("disconnectedCallback")?;
    let adopted = callback("adoptedCallback")?;
    let changed = callback("attributeChangedCallback")?;
    let mut watched = Vec::new();
    if !changed.is_undefined()
        && let Some(list) = vm.get_name(object, "observedAttributes")?.as_obj()
    {
        let length = vm.get_name(list, "length")?;
        for n in 0..vm.to_uint32(length)?.min(10_000) {
            let name = vm.get(list, Key::Index(n))?;
            watched.push(vm.to_text(name)?);
        }
    }
    let custom = &mut world(vm).custom;
    custom.names.insert(name.clone(), custom.list.len());
    custom.list.push(Definition {
        class,
        connected,
        disconnected,
        adopted,
        changed,
        watched,
    });
    let root = doc(vm).root();
    upgrade_tree(vm, root, true);
    flush(vm)?;
    let custom = &mut world(vm).custom;
    let (ready, waiting) = std::mem::take(&mut custom.waiting)
        .into_iter()
        .partition(|(own, _)| *own == name);
    custom.waiting = waiting;
    let ready: Vec<(String, Value)> = ready;
    for (_, promise) in ready {
        if let Some(promise) = promise.as_obj() {
            vm.settle(promise, Ok(class));
        }
    }
    Ok(Value::UNDEFINED)
}

pub(crate) fn get(vm: &mut Vm, a: &Args) -> Res<Value> {
    let name = text_arg(vm, a, 0)?;
    let custom = &world(vm).custom;
    let found = custom.names.get(&name).map(|at| custom.list[*at].class);
    Ok(found.unwrap_or(Value::UNDEFINED))
}

pub(crate) fn when_defined(vm: &mut Vm, a: &Args) -> Res<Value> {
    let name = text_arg(vm, a, 0)?;
    let class = get(vm, a)?;
    let promise = vm.new_promise();
    if !class.is_undefined() {
        vm.settle(promise, Ok(class));
    } else {
        let waiting = &mut world(vm).custom.waiting;
        if waiting.len() < MAX_DEFINITIONS {
            waiting.push((name, Value::obj(promise)));
        }
    }
    Ok(Value::obj(promise))
}

/// `customElements.upgrade(root)`.
pub(crate) fn upgrade(vm: &mut Vm, a: &Args) -> Res<Value> {
    let v = vm.arg(a, 0);
    if let Some(id) = node_of(vm, v) {
        let connected = is_connected(doc(vm), id);
        upgrade_tree(vm, id, connected);
        flush(vm)?;
    }
    Ok(Value::UNDEFINED)
}

/// Finds elements in a tree that can get their class, or that are in the page now.
pub(crate) fn upgrade_tree(vm: &mut Vm, top: NodeId, connected: bool) {
    let world = world(vm);
    let doc = world.page.as_ref().map(|page| page.doc());
    let Some(doc) = doc else { return };
    let custom = &mut world.custom;
    for id in doc.subtree(top) {
        match custom.done.get(&id) {
            Some(Some(_)) if connected => custom.queue.push_back((id, Reaction::Connected)),
            None if connected && custom.definition(doc, id).is_some() => {
                custom.queue.push_back((id, Reaction::Upgrade));
            }
            _ => {}
        }
    }
}

/// A tree is not part of the page any more.
pub(crate) fn left(vm: &mut Vm, top: NodeId) {
    let world = world(vm);
    let Some(page) = &world.page else { return };
    let custom = &mut world.custom;
    for id in page.doc().subtree(top) {
        if let Some(Some(_)) = custom.done.get(&id) {
            custom.queue.push_back((id, Reaction::Disconnected));
        }
    }
}

pub(crate) fn attribute(vm: &mut Vm, id: NodeId, name: &str, old: Option<&str>, new: Option<&str>) {
    let custom = &mut world(vm).custom;
    let Some(Some(at)) = custom.done.get(&id) else {
        return;
    };
    if custom.list[*at].watched.iter().any(|own| own == name) {
        let change = Reaction::Changed(name.into(), old.map(Into::into), new.map(Into::into));
        custom.queue.push_back((id, change));
    }
}

/// Runs the callbacks that wait.
pub(crate) fn flush(vm: &mut Vm) -> Res<()> {
    while let Some((id, reaction)) = world(vm).custom.queue.pop_front() {
        if !doc(vm).contains(id) {
            continue;
        }
        vm.tick(10)?;
        let result = match reaction {
            Reaction::Upgrade => upgrade_one(vm, id),
            reaction => react(vm, id, reaction),
        };
        if let Err(stop) = result {
            let Abrupt::Throw = stop else {
                return Err(stop);
            };
            let error = vm.take_exception();
            report(vm, error)?;
        }
    }
    Ok(())
}

fn react(vm: &mut Vm, id: NodeId, reaction: Reaction) -> Res<()> {
    let custom = &world(vm).custom;
    let Some(Some(at)) = custom.done.get(&id) else {
        return Ok(());
    };
    let definition = &custom.list[*at];
    let (f, args) = match reaction {
        Reaction::Connected => (definition.connected, Vec::new()),
        Reaction::Disconnected => (definition.disconnected, Vec::new()),
        Reaction::Changed(name, old, new) => {
            let f = definition.changed;
            let value = |vm: &mut Vm, text: Option<Box<str>>| match text {
                Some(text) => vm.string(&text),
                None => Value::NULL,
            };
            let name = vm.string(&name);
            (f, vec![name, value(vm, old), value(vm, new), Value::NULL])
        }
        Reaction::Upgrade => return Ok(()),
    };
    if f.is_undefined() {
        return Ok(());
    }
    let this = wrap(vm, id);
    vm.call(f, this, &args).map(drop)
}

/// Gives an element that is already there its class.
fn upgrade_one(vm: &mut Vm, id: NodeId) -> Res<()> {
    let world_ref = world(vm);
    if world_ref.custom.done.contains_key(&id) {
        return Ok(());
    }
    let Some(at) = world_ref.custom.definition(world_ref.doc(), id) else {
        return Ok(());
    };
    let class = world_ref.custom.list[at].class;
    let object = wrap(vm, id);
    world(vm).custom.done.insert(id, None);
    world(vm).custom.making.push((id, at));
    let made = vm.construct(class, &[], class);
    world(vm).custom.making.retain(|(own, _)| *own != id);
    if made? != object {
        return vm.type_error("the constructor returned another object");
    }
    world(vm).custom.done.insert(id, Some(at));
    let attrs: Vec<(Box<str>, Box<str>)> = match doc(vm).element(id) {
        Some(e) => (e.attrs.iter())
            .map(|(name, value)| ((&**name).into(), value.clone()))
            .collect(),
        None => return Ok(()),
    };
    for (name, value) in attrs {
        attribute(vm, id, &name, None, Some(&value));
    }
    if is_connected(doc(vm), id) {
        let queue = &mut world(vm).custom.queue;
        queue.push_back((id, Reaction::Connected));
    }
    Ok(())
}

/// The constructor of all HTML elements. Only classes that were defined can use it.
pub(crate) fn construct(vm: &mut Vm, a: &Args) -> Res<Value> {
    let custom = &world(vm).custom;
    let at = custom.list.iter().position(|d| d.class == a.new_target);
    let Some(at) = at.filter(|_| a.new_target != Value::obj(a.callee)) else {
        return vm.type_error("Illegal constructor");
    };
    let Some(class) = a.new_target.as_obj() else {
        return vm.type_error("Illegal constructor");
    };
    let proto = vm.get_name(class, "prototype")?;
    let proto: ObjId = match proto.as_obj() {
        Some(proto) => proto,
        None => return vm.type_error("the prototype is not an object"),
    };
    // An element that is upgraded keeps its object and only gets the prototype.
    let custom = &mut world(vm).custom;
    if let Some((id, class)) = custom.making.last().copied()
        && class == at
    {
        custom.making.pop();
        let v = wrap(vm, id);
        if let Some(object) = v.as_obj() {
            vm.set_proto(object, proto)?;
        }
        return Ok(v);
    }
    let name = custom.names.iter().find(|(_, own)| **own == at);
    let name = name.map_or(String::new(), |(name, _)| name.clone());
    let id = new_element(vm, &name, Namespace::Html)?;
    world(vm).custom.done.insert(id, Some(at));
    Ok(wrap_as(vm, id, proto))
}

/// Makes a new element for `createElement`, with its class if there is one.
pub(crate) fn create(vm: &mut Vm, name: &str, id: NodeId) -> Res<Value> {
    let v = wrap(vm, id);
    if !world(vm).custom.names.contains_key(name) {
        return Ok(v);
    }
    let result = upgrade_one(vm, id);
    if let Err(stop) = result {
        let Abrupt::Throw = stop else {
            return Err(stop);
        };
        let error = vm.take_exception();
        report(vm, error)?;
    }
    flush(vm)?;
    Ok(v)
}

/// Copies of custom elements get their class at once, also outside of the page.
pub(crate) fn upgrade_new(vm: &mut Vm, top: NodeId) -> Res<()> {
    let world = world(vm);
    let Some(page) = &world.page else {
        return Ok(());
    };
    let doc = page.doc();
    let custom = &mut world.custom;
    for id in doc.subtree(top) {
        if !custom.done.contains_key(&id) && custom.definition(doc, id).is_some() {
            custom.queue.push_back((id, Reaction::Upgrade));
        }
    }
    flush(vm)
}
