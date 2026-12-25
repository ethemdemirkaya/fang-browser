//! `MutationObserver`: notes what changes and tells it before the next task.

use crate::table::Class;
use crate::world::{PLAIN, Thing, add_thing, doc, node_arg, thing_of, world, wrap, wrap_some};
use fang_dom::{Document, NodeId};
use fang_js::{Args, Member, Res, Value, Vm, method};

/// Records that wait for one observer. Older ones are kept, newer ones are lost.
const MAX_RECORDS: usize = 100_000;

pub(crate) struct Mutation {
    callback: Value,
    targets: Vec<(NodeId, Wanted)>,
    records: Vec<Value>,
    waiting: bool,
}

#[derive(Clone, Default)]
struct Wanted {
    children: bool,
    attributes: bool,
    text: bool,
    below: bool,
    old_attribute: bool,
    old_text: bool,
    names: Option<Vec<String>>,
    /// Only until the observer was told, for a tree that was taken away.
    brief: bool,
}

impl Mutation {
    /// Forgets nodes that do not exist any more. False if nothing is left to watch.
    pub fn prune(&mut self, doc: &Document) -> bool {
        self.targets.retain(|(id, _)| doc.contains(*id));
        !self.targets.is_empty()
    }

    pub fn values(&self, to: &mut Vec<Value>) {
        to.push(self.callback);
        to.extend(&self.records);
    }
}

/// Everything that is watched.
#[derive(Default)]
pub(crate) struct Watch {
    /// Mutation observers that have a target.
    pub active: Vec<Value>,
    /// Counts listeners, to tell them apart.
    pub number: u32,
    /// An error is being reported.
    pub reporting: bool,
}

impl Watch {
    pub fn values(&self, to: &mut Vec<Value>) {
        to.extend(&self.active);
    }
}

fn observer(vm: &mut Vm, v: Value) -> Option<&mut Mutation> {
    let at = thing_of(vm, v)?;
    match world(vm).thing_mut(at) {
        Some(Thing::Mutation(watch)) => Some(watch),
        _ => None,
    }
}

fn this<'v>(vm: &'v mut Vm, a: &Args) -> Res<&'v mut Mutation> {
    if observer(vm, a.this).is_none() {
        return vm.type_error("Illegal invocation");
    }
    Ok(observer(vm, a.this).expect("it was just there"))
}

pub(crate) fn construct(vm: &mut Vm, a: &Args) -> Res<Value> {
    let proto = vm.proto_of_new(a, Class::MutationObserver as u16)?;
    let callback = vm.arg(a, 0);
    if !vm.is_callable(callback) {
        return vm.type_error("parameter 1 is not a function");
    }
    let watch = Mutation {
        callback,
        targets: Vec::new(),
        records: Vec::new(),
        waiting: false,
    };
    add_thing(vm, &PLAIN, proto, Thing::Mutation(watch))
}

fn observe(vm: &mut Vm, a: &Args) -> Res<Value> {
    this(vm, a)?;
    let target = node_arg(vm, a, 0)?;
    let mut wanted = Wanted::default();
    let options = vm.arg(a, 1);
    let mut said = [None; 2];
    if let Some(object) = options.as_obj() {
        let flag = |vm: &mut Vm, name| -> Res<Option<bool>> {
            let v = vm.get_name(object, name)?;
            Ok((!v.is_undefined()).then(|| vm.to_bool(v)))
        };
        wanted.children = flag(vm, "childList")?.unwrap_or(false);
        wanted.below = flag(vm, "subtree")?.unwrap_or(false);
        wanted.old_attribute = flag(vm, "attributeOldValue")?.unwrap_or(false);
        wanted.old_text = flag(vm, "characterDataOldValue")?.unwrap_or(false);
        said = [flag(vm, "attributes")?, flag(vm, "characterData")?];
        let names = vm.get_name(object, "attributeFilter")?;
        if let Some(list) = names.as_obj() {
            let length = vm.get_name(list, "length")?;
            let length = vm.to_uint32(length)?.min(1000);
            let mut names = Vec::new();
            for n in 0..length {
                let name = vm.get(list, fang_js::Key::Index(n))?;
                names.push(vm.to_text(name)?);
            }
            wanted.names = Some(names);
        }
    }
    wanted.attributes = said[0].unwrap_or(wanted.old_attribute || wanted.names.is_some());
    wanted.text = said[1].unwrap_or(wanted.old_text);
    if !wanted.children && !wanted.attributes && !wanted.text {
        return vm.type_error("one of 'childList', 'attributes' and 'characterData' must be true");
    }
    let watch = this(vm, a)?;
    watch.targets.retain(|(id, _)| *id != target);
    watch.targets.push((target, wanted));
    let active = &mut world(vm).watch.active;
    if !active.contains(&a.this) {
        active.push(a.this);
    }
    Ok(Value::UNDEFINED)
}

fn disconnect(vm: &mut Vm, a: &Args) -> Res<Value> {
    let watch = this(vm, a)?;
    watch.targets.clear();
    watch.records.clear();
    world(vm).watch.active.retain(|v| *v != a.this);
    Ok(Value::UNDEFINED)
}

fn take_records(vm: &mut Vm, a: &Args) -> Res<Value> {
    let records = std::mem::take(&mut this(vm, a)?.records);
    Ok(Value::obj(vm.array(records)))
}

pub(crate) const OBSERVER: &[Member] = &[
    method("disconnect", 0, disconnect),
    method("observe", 1, observe),
    method("takeRecords", 0, take_records),
];

/// The observers that want to know about a change of `id`, and whether they want the old value.
fn interested(
    vm: &mut Vm,
    id: NodeId,
    wants: impl Fn(&Wanted) -> Option<bool>,
) -> Vec<(Value, bool)> {
    let active = world(vm).watch.active.clone();
    let mut found = Vec::new();
    for v in active {
        let Some(watch) = observer(vm, v) else {
            continue;
        };
        let targets = watch.targets.clone();
        let doc = doc(vm);
        let old = (targets.iter())
            .filter(|(target, wanted)| {
                let mut around = std::iter::successors(Some(id), |id| doc.parent(*id));
                *target == id || wanted.below && around.any(|id| id == *target)
            })
            .filter_map(|(_, wanted)| wants(wanted))
            .reduce(|a, b| a || b);
        if let Some(old) = old {
            found.push((v, old));
        }
    }
    found
}

fn record(vm: &mut Vm, v: Value, kind: &str, target: NodeId, fields: &[(&str, Value)]) {
    let proto = vm.class_proto(Class::MutationRecord as u16);
    let object = vm.object_with(Some(proto));
    let (kind, target) = (vm.string(kind), wrap(vm, target));
    let none = vm.array(Vec::new());
    let mut all = vec![
        ("type", kind),
        ("target", target),
        ("addedNodes", Value::obj(none)),
        ("removedNodes", Value::obj(none)),
        ("previousSibling", Value::NULL),
        ("nextSibling", Value::NULL),
        ("attributeName", Value::NULL),
        ("attributeNamespace", Value::NULL),
        ("oldValue", Value::NULL),
    ];
    for (name, value) in fields {
        if let Some(entry) = all.iter_mut().find(|(own, _)| own == name) {
            entry.1 = *value;
        }
    }
    for (name, value) in all {
        // A plain object of our own cannot refuse this.
        let _ = vm.put_name(object, name, value);
    }
    if let Some(watch) = observer(vm, v)
        && watch.records.len() < MAX_RECORDS
    {
        watch.records.push(Value::obj(object));
        watch.waiting = true;
    }
}

pub(crate) fn children(
    vm: &mut Vm,
    parent: NodeId,
    added: &[NodeId],
    removed: &[NodeId],
    previous: Option<NodeId>,
    next: Option<NodeId>,
) {
    if world(vm).watch.active.is_empty() || added.is_empty() && removed.is_empty() {
        return;
    }
    if !removed.is_empty() {
        follow_removed(vm, parent, removed);
    }
    for (v, _) in interested(vm, parent, |wanted| wanted.children.then_some(false)) {
        let fields = [
            ("addedNodes", crate::dom::wrap_list(vm, added)),
            ("removedNodes", crate::dom::wrap_list(vm, removed)),
            ("previousSibling", wrap_some(vm, previous)),
            ("nextSibling", wrap_some(vm, next)),
        ];
        record(vm, v, "childList", parent, &fields);
    }
}

/// Changes in a tree that was just taken away still count until the observers were told.
fn follow_removed(vm: &mut Vm, parent: NodeId, removed: &[NodeId]) {
    let watching = interested(vm, parent, |wanted| wanted.below.then_some(false));
    for (v, _) in watching {
        let Some(watch) = observer(vm, v) else {
            continue;
        };
        if let Some((_, wanted)) = watch.targets.iter().find(|(_, w)| w.below).cloned()
            && watch.targets.len() < 10_000
        {
            let wanted = Wanted {
                brief: true,
                ..wanted
            };
            watch
                .targets
                .extend(removed.iter().map(|id| (*id, wanted.clone())));
        }
    }
}

pub(crate) fn attribute(vm: &mut Vm, id: NodeId, name: &str, old: Option<&str>) {
    if world(vm).watch.active.is_empty() {
        return;
    }
    let wants = |wanted: &Wanted| {
        let named = |names: &Vec<String>| names.iter().any(|own| own == name);
        let wants = wanted.attributes && wanted.names.as_ref().is_none_or(named);
        wants.then_some(wanted.old_attribute)
    };
    for (v, with_old) in interested(vm, id, wants) {
        let old = match old.filter(|_| with_old) {
            Some(old) => vm.string(old),
            None => Value::NULL,
        };
        let fields = [("attributeName", vm.string(name)), ("oldValue", old)];
        record(vm, v, "attributes", id, &fields);
    }
}

pub(crate) fn text(vm: &mut Vm, id: NodeId, old: &str) {
    if world(vm).watch.active.is_empty() {
        return;
    }
    let wants = |wanted: &Wanted| wanted.text.then_some(wanted.old_text);
    for (v, with_old) in interested(vm, id, wants) {
        let old = if with_old {
            vm.string(old)
        } else {
            Value::NULL
        };
        record(vm, v, "characterData", id, &[("oldValue", old)]);
    }
}

/// Tells the observers what they have not heard yet. Gives false if there was nothing.
pub(crate) fn tell(vm: &mut Vm) -> Res<bool> {
    let active = world(vm).watch.active.clone();
    let mut told = false;
    for v in active {
        let Some(watch) = observer(vm, v) else {
            continue;
        };
        if !std::mem::take(&mut watch.waiting) {
            continue;
        }
        let records = std::mem::take(&mut watch.records);
        let callback = watch.callback;
        watch.targets.retain(|(_, wanted)| !wanted.brief);
        if records.is_empty() {
            continue;
        }
        told = true;
        let records = Value::obj(vm.array(records));
        let result = vm.call(callback, v, &[records, v]);
        if let Err(stop) = result {
            let fang_js::Abrupt::Throw = stop else {
                return Err(stop);
            };
            let error = vm.take_exception();
            crate::events::report(vm, error)?;
        }
    }
    Ok(told)
}
