//! What the native functions share: the page while scripts run, and which JavaScript object
//! stands for which node.

use crate::bits::File;
use crate::custom::Customs;
use crate::events::{Event, Listener};
use crate::history::History;
use crate::host::Link;
use crate::lists::List;
use crate::loading::Loading;
use crate::net::Net;
use crate::observe::{Mutation, Watch};
use crate::storage::Area;
use crate::style::Styled;
use crate::table::{self, Class};
use crate::timers::Timers;
use crate::{Page, Touch};
use fang_dom::{Document, NodeId, NodeKind};
use fang_js::{Args, Group, HostClass, Keeper, ObjId, Res, Value, Vm};
use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

/// Objects such as events and lists that one page may have at a time.
const MAX_THINGS: usize = 1 << 20;

/// Something that can have listeners.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Target {
    Window,
    Node(NodeId),
    Thing(u32),
}

/// Objects that belong to an element and are the same every time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Part {
    Tokens(&'static str),
    Children,
    ChildNodes,
    Attributes,
    Dataset,
    Style,
    Options,
    Selected,
    Elements,
    Validity,
}

/// An object of the page that is no node.
pub(crate) enum Thing {
    Event(Box<Event>),
    /// Any other target for events. It belongs to a class that is written in JavaScript.
    Target,
    List(List),
    Dataset(NodeId),
    Style(Styled),
    /// `attributes` of an element.
    Attributes(NodeId),
    /// One attribute. The value is only here while it belongs to no element.
    Attribute(Option<NodeId>, Box<str>, Box<str>),
    Validity(NodeId),
    Mutation(Mutation),
    /// `localStorage`, or `sessionStorage` if it is false.
    Area(bool),
}

impl Thing {
    /// The node that it needs, so that it lives as long as the tree around it.
    fn node(&self) -> Option<NodeId> {
        match self {
            Thing::List(list) => list.node(),
            Thing::Dataset(id) | Thing::Attributes(id) | Thing::Validity(id) => Some(*id),
            Thing::Attribute(id, ..) => *id,
            Thing::Style(style) => Some(style.node()),
            _ => None,
        }
    }

    fn values(&self, to: &mut Vec<Value>) {
        match self {
            Thing::Event(event) => event.values(to),
            Thing::Mutation(watch) => watch.values(to),
            Thing::List(list) => list.values(to),
            _ => {}
        }
    }
}

struct Slot {
    thing: Thing,
    object: ObjId,
    part: Option<(NodeId, Part)>,
    /// The node that was counted in `parted`.
    node: Option<NodeId>,
}

pub(crate) struct World {
    /// Only here while scripts run.
    pub page: Option<Box<dyn Page>>,
    nodes: HashMap<NodeId, ObjId>,
    parts: HashMap<(NodeId, Part), u32>,
    /// How many things need a node.
    parted: HashMap<NodeId, u32>,
    things: Vec<Option<Slot>>,
    free: Vec<u32>,
    pub listeners: HashMap<Target, Vec<Listener>>,
    pub timers: Timers,
    pub watch: Watch,
    pub loading: Loading,
    pub net: Net,
    pub history: History,
    /// What the tab keeps, and what always stays, once a script asked for it.
    pub areas: [Option<Area>; 2],
    pub custom: Customs,
    /// Values that stay until the page goes away.
    pub kept: Vec<Value>,
    /// The event for `window.event`.
    pub event: Value,
    /// What `document.currentScript` says.
    pub script: Option<NodeId>,
    /// The groups of the running collection: what to do with each one if it is not alive.
    groups: Vec<Option<NodeId>>,
    pub shared: Link,
    start: Instant,
    /// Grows with every change of the document, so that lists know when they are old.
    pub version: u64,
    /// Objects that exist once, such as `location`.
    pub singles: HashMap<Class, Value>,
    /// Files of our own scripts that were read.
    pub files: HashMap<File, Value>,
    /// Ids of the document at this version, after more than one search.
    pub ids_for: u64,
    pub ids: Option<HashMap<Box<str>, NodeId>>,
    /// An observer wants to look at the layout.
    pub frame_asked: bool,
    /// Called before each picture, for observers of the layout.
    pub frame_hook: Option<Value>,
    /// Which focus the page knows about, and what a field held when it got it.
    pub focused: Option<NodeId>,
    pub before: Option<String>,
    /// What the mouse is over, and what it was pressed on.
    pub hovered: Option<NodeId>,
    pub pressed: Option<NodeId>,
    /// The person did something in this task, so that a script may open a tab.
    pub by_person: bool,
    /// Check boxes that a script calls undecided.
    pub marked: HashSet<NodeId>,
    /// Waiting jobs run now.
    pub checking: bool,
    /// Nodes that were counted for the collector.
    pub made: usize,
}

/// The class of the objects for nodes. The number of the node is the id.
static NODE: HostClass = HostClass {
    drop: Some(|data, id| {
        let id = NodeId::from_number(id as u32);
        if let (Some(world), Some(id)) = (data.downcast_mut::<World>(), id) {
            world.nodes.remove(&id);
        }
    }),
    ..HostClass::new("Node")
};

fn drop_thing(data: &mut dyn Any, id: u64) {
    if let Some(world) = data.downcast_mut::<World>()
        && let Some(slot) = world.things[id as usize].take()
    {
        world.free.push(id as u32);
        world.listeners.remove(&Target::Thing(id as u32));
        if let Some(part) = slot.part {
            world.parts.remove(&part);
        }
        if let Some(node) = slot.node
            && let Some(count) = world.parted.get_mut(&node)
        {
            *count -= 1;
            if *count == 0 {
                world.parted.remove(&node);
            }
        }
    }
}

/// The class of things without properties that have to be worked out.
pub(crate) static PLAIN: HostClass = HostClass {
    drop: Some(drop_thing),
    ..HostClass::new("Thing")
};

/// A class of things whose drop function is right.
pub(crate) const fn thing_class(name: &'static str) -> HostClass {
    HostClass {
        drop: Some(drop_thing),
        ..HostClass::new(name)
    }
}

pub(crate) const KEEPER: Keeper = Keeper {
    groups: |data| {
        data.downcast_mut::<World>()
            .map_or(Vec::new(), World::groups)
    },
    done: |data, alive| {
        if let Some(world) = data.downcast_mut::<World>() {
            world.free_trees(alive);
        }
    },
};

impl World {
    pub fn new(shared: Link) -> Self {
        Self {
            page: None,
            nodes: HashMap::new(),
            parts: HashMap::new(),
            parted: HashMap::new(),
            things: Vec::new(),
            free: Vec::new(),
            listeners: HashMap::new(),
            timers: Timers::default(),
            watch: Watch::default(),
            loading: Loading::default(),
            net: Net::default(),
            history: History::default(),
            areas: [None, None],
            custom: Customs::default(),
            kept: Vec::new(),
            event: Value::UNDEFINED,
            script: None,
            groups: Vec::new(),
            shared,
            start: Instant::now(),
            version: 0,
            singles: HashMap::new(),
            files: HashMap::new(),
            ids_for: u64::MAX,
            ids: None,
            frame_asked: false,
            frame_hook: None,
            focused: None,
            before: None,
            hovered: None,
            pressed: None,
            by_person: false,
            marked: HashSet::new(),
            checking: false,
            made: 0,
        }
    }

    pub fn page(&mut self) -> &mut dyn Page {
        &mut **self.page.as_mut().expect("scripts only run with a page")
    }

    pub fn doc(&self) -> &Document {
        self.page
            .as_ref()
            .expect("scripts only run with a page")
            .doc()
    }

    /// The outermost node around each of these, also through the contents of templates.
    fn groups(&mut self) -> Vec<Group> {
        // Everything that is not part of a tree.
        let mut groups = vec![Group {
            always: true,
            ..Group::default()
        }];
        let base = &mut groups[0];
        base.values.extend(&self.kept);
        base.values.push(self.event);
        base.values
            .extend(self.singles.values().chain(self.files.values()));
        base.values.extend(&self.frame_hook);
        base.values.extend(&self.net.hook);
        base.values.extend(&self.history.value);
        let areas = self.areas.iter().flatten();
        base.values.extend(areas.map(|area| area.object));
        base.values.extend(
            self.shared
                .borrow()
                .rejected
                .iter()
                .flat_map(|(a, b)| [*a, *b]),
        );
        self.timers.values(&mut base.values);
        self.watch.values(&mut base.values);
        self.custom.values(&mut base.values);
        if let Some(list) = self.listeners.get(&Target::Window) {
            base.values.extend(list.iter().map(|l| l.value));
        }
        self.groups = vec![None];
        let mut of: HashMap<NodeId, u32> = HashMap::new();
        let Some(page) = &self.page else {
            // Nothing is known about the trees, so everything stays.
            base.members.extend(self.nodes.values().map(|o| (*o, true)));
            for slot in self.things.iter().flatten() {
                base.members.push((slot.object, true));
                slot.thing.values(&mut base.values);
            }
            for list in self.listeners.values() {
                base.values.extend(list.iter().map(|l| l.value));
            }
            return groups;
        };
        let doc = page.doc();
        of.insert(doc.root(), 0);
        for root in doc.loose() {
            of.insert(root, groups.len() as u32);
            groups.push(Group::default());
            self.groups.push(Some(root));
        }
        let mut path = Vec::new();
        let mut group_of = |id: NodeId| -> u32 {
            let mut at = id;
            let found = loop {
                if let Some(group) = of.get(&at) {
                    break *group;
                }
                path.push(at);
                match doc.parent(at) {
                    Some(parent) => at = parent,
                    None => break 0,
                }
            };
            of.extend(path.drain(..).map(|id| (id, found)));
            found
        };
        for (host, contents) in doc.templates() {
            if doc.contains(contents) {
                let (host, contents) = (group_of(host), group_of(contents));
                groups[host as usize].links.push(contents);
                groups[contents as usize].links.push(host);
            }
        }
        let own = [self.focused, self.hovered, self.pressed, self.script];
        let holds = page.holds().into_iter().chain(self.loading.holds());
        for id in holds.chain(own.into_iter().flatten()) {
            if doc.contains(id) {
                groups[group_of(id) as usize].always = true;
            }
        }
        for (id, object) in &self.nodes {
            if doc.contains(*id) {
                let keep = self.custom.is_custom(*id);
                groups[group_of(*id) as usize].members.push((*object, keep));
            }
        }
        for (target, list) in &self.listeners {
            if let Target::Node(id) = target
                && doc.contains(*id)
            {
                let values = &mut groups[group_of(*id) as usize].values;
                values.extend(list.iter().map(|l| l.value));
            }
        }
        for (at, slot) in self.things.iter().enumerate() {
            let Some(slot) = slot else { continue };
            let listeners = self.listeners.get(&Target::Thing(at as u32));
            if let Some(node) = slot.thing.node() {
                if doc.contains(node) {
                    let group = group_of(node) as usize;
                    groups[group].members.push((slot.object, false));
                }
                continue;
            }
            let mut group = Group {
                members: vec![(slot.object, false)],
                ..Group::default()
            };
            slot.thing.values(&mut group.values);
            group
                .values
                .extend(listeners.into_iter().flatten().map(|l| l.value));
            if !group.values.is_empty() {
                groups.push(group);
                self.groups.push(None);
            }
        }
        groups
    }

    /// Frees the trees outside of the document that no script can reach any more.
    fn free_trees(&mut self, alive: &[bool]) {
        self.made = 0;
        let gone: Vec<_> = std::mem::take(&mut self.groups)
            .into_iter()
            .zip(alive)
            .filter_map(|(root, alive)| root.filter(|_| !alive))
            .collect();
        let Some(page) = &mut self.page else { return };
        if gone.is_empty() {
            return;
        }
        let doc = page.doc_mut();
        for root in gone {
            // The contents of a template go with it.
            if doc.contains(root) {
                doc.remove(root);
            }
        }
        page.pruned();
        let doc = self.page.as_ref().expect("it was just there").doc();
        let mut blind = Vec::new();
        for slot in self.things.iter_mut().flatten() {
            if let Thing::Mutation(watch) = &mut slot.thing
                && !watch.prune(doc)
            {
                blind.push(Value::obj(slot.object));
            }
        }
        self.watch.active.retain(|v| !blind.contains(v));
        self.listeners.retain(|target, _| match target {
            Target::Node(id) => doc.contains(*id),
            _ => true,
        });
        self.custom.prune(doc);
        self.marked.retain(|id| doc.contains(*id));
        self.loading.prune(doc);
        for id in [&mut self.focused, &mut self.hovered, &mut self.pressed] {
            *id = id.filter(|id| doc.contains(*id));
        }
    }

    /// Cleans up after a task that was stopped in the middle.
    pub fn was_stopped(&mut self) {
        self.checking = false;
        self.by_person = false;
        self.script = None;
        self.event = Value::UNDEFINED;
        self.watch.reporting = false;
        self.loading.was_stopped();
        self.timers.was_stopped();
    }

    /// Whether any of these events could be noticed by anyone.
    pub fn hears_any(&self, names: &[&str]) -> bool {
        let mut all = self.listeners.values().flatten();
        all.any(|l| names.contains(&l.name()))
    }

    /// Whether no script has ever got hold of this node.
    pub fn is_unknown(&self, id: NodeId) -> bool {
        !self.nodes.contains_key(&id)
            && !self.listeners.contains_key(&Target::Node(id))
            && !self.parted.contains_key(&id)
    }

    pub fn is_free(&self, held: &[NodeId], top: NodeId) -> bool {
        let doc = self.doc();
        !held.iter().any(|id| {
            let mut around = std::iter::successors(Some(*id), |id| doc.parent(*id));
            doc.contains(*id) && around.any(|id| id == top)
        })
    }

    pub fn thing(&self, at: u32) -> Option<&Thing> {
        Some(&self.things.get(at as usize)?.as_ref()?.thing)
    }

    pub fn thing_mut(&mut self, at: u32) -> Option<&mut Thing> {
        Some(&mut self.things.get_mut(at as usize)?.as_mut()?.thing)
    }

    pub fn object_of(&self, target: Target) -> Option<ObjId> {
        match target {
            Target::Window => None,
            Target::Node(id) => self.nodes.get(&id).copied(),
            Target::Thing(at) => Some(self.things.get(at as usize)?.as_ref()?.object),
        }
    }

    #[cfg(test)]
    pub fn counts(&self) -> (usize, usize) {
        (self.nodes.len(), self.things.iter().flatten().count())
    }
}

pub(crate) fn world(vm: &mut Vm) -> &mut World {
    vm.data
        .downcast_mut()
        .expect("the runtime belongs to a page")
}

pub(crate) fn page(vm: &mut Vm) -> &mut dyn Page {
    world(vm).page()
}

pub(crate) fn doc(vm: &mut Vm) -> &Document {
    page(vm).doc()
}

pub(crate) fn doc_mut(vm: &mut Vm) -> &mut Document {
    page(vm).doc_mut()
}

/// The document is different now.
pub(crate) fn touch(vm: &mut Vm, touch: Touch) {
    let world = world(vm);
    world.version += 1;
    world.page().changed(touch);
}

/// Milliseconds since the page began, not too exact because that would help to spy.
pub(crate) fn now(vm: &mut Vm) -> f64 {
    (world(vm).start.elapsed().as_micros() / 100) as f64 / 10.0
}

/// Whether a script came from another site.
pub(crate) fn is_foreign(vm: &mut Vm, file: &str) -> bool {
    let own = page(vm).url().origin();
    url::Url::parse(file).is_ok_and(|url| url.scheme() != "fang" && url.origin() != own)
}

pub(crate) fn root(vm: &mut Vm) -> NodeId {
    doc(vm).root()
}

/// The object for a node. It is the same as long as a script could tell the difference.
pub(crate) fn wrap(vm: &mut Vm, id: NodeId) -> Value {
    if let Some(object) = world(vm).nodes.get(&id).copied() {
        return vm.hold(Value::obj(object));
    }
    let class = class_of(doc(vm), id);
    let proto = vm.class_proto(class as u16);
    wrap_as(vm, id, proto)
}

/// Like [`wrap`] for a node that has no object yet, with another prototype.
pub(crate) fn wrap_as(vm: &mut Vm, id: NodeId, proto: ObjId) -> Value {
    let object = vm.host_object(&NODE, id.number().into(), proto);
    world(vm).nodes.insert(id, object);
    Value::obj(object)
}

pub(crate) fn wrap_some(vm: &mut Vm, id: Option<NodeId>) -> Value {
    id.map_or(Value::NULL, |id| wrap(vm, id))
}

fn class_of(doc: &Document, id: NodeId) -> Class {
    match doc.kind(id) {
        NodeKind::Document => Class::HTMLDocument,
        NodeKind::Fragment => Class::DocumentFragment,
        NodeKind::Doctype(_) => Class::DocumentType,
        NodeKind::Text(_) => Class::Text,
        NodeKind::Comment(_) => Class::Comment,
        NodeKind::ProcessingInstruction { .. } => Class::ProcessingInstruction,
        NodeKind::Element(element) => table::class_of(element),
    }
}

/// The node that an object stands for.
pub(crate) fn node_of(vm: &mut Vm, v: Value) -> Option<NodeId> {
    let (class, id) = vm.host_data(v)?;
    if !std::ptr::eq(class, &NODE) {
        return None;
    }
    let id = NodeId::from_number(id as u32)?;
    doc(vm).contains(id).then_some(id)
}

/// The number of a thing.
pub(crate) fn thing_of(vm: &mut Vm, v: Value) -> Option<u32> {
    let (class, id) = vm.host_data(v)?;
    (!std::ptr::eq(class, &NODE)).then_some(id as u32)
}

pub(crate) fn this_node(vm: &mut Vm, a: &Args) -> Res<NodeId> {
    match node_of(vm, a.this) {
        Some(id) => Ok(id),
        None => vm.type_error("Illegal invocation"),
    }
}

pub(crate) fn this_element(vm: &mut Vm, a: &Args) -> Res<NodeId> {
    let id = this_node(vm, a)?;
    if doc(vm).element(id).is_none() {
        return vm.type_error("Illegal invocation");
    }
    Ok(id)
}

/// A node as an argument. Throws for everything else.
pub(crate) fn node_arg(vm: &mut Vm, a: &Args, n: usize) -> Res<NodeId> {
    let v = vm.arg(a, n);
    match node_of(vm, v) {
        Some(id) => Ok(id),
        None => vm.type_error(&format!("parameter {} is not of type 'Node'", n + 1)),
    }
}

/// A node, or nothing for `null` and `undefined`.
pub(crate) fn maybe_node(vm: &mut Vm, a: &Args, n: usize) -> Res<Option<NodeId>> {
    if vm.arg(a, n).is_nullish() {
        return Ok(None);
    }
    node_arg(vm, a, n).map(Some)
}

pub(crate) fn text_arg(vm: &mut Vm, a: &Args, n: usize) -> Res<String> {
    if n >= a.len {
        return vm.type_error(&format!("{} arguments are needed", n + 1));
    }
    let v = vm.arg(a, n);
    vm.to_text(v)
}

/// A new object for a thing.
pub(crate) fn add_thing(
    vm: &mut Vm,
    class: &'static HostClass,
    proto: ObjId,
    thing: Thing,
) -> Res<Value> {
    add_part(vm, class, proto, thing, None)
}

fn add_part(
    vm: &mut Vm,
    class: &'static HostClass,
    proto: ObjId,
    thing: Thing,
    part: Option<(NodeId, Part)>,
) -> Res<Value> {
    if world(vm).things.len() - world(vm).free.len() >= MAX_THINGS {
        return vm.range_error("too many objects");
    }
    vm.charge(size_of::<Slot>());
    let at = match world(vm).free.pop() {
        Some(at) => at,
        None => {
            world(vm).things.push(None);
            world(vm).things.len() as u32 - 1
        }
    };
    let object = vm.host_object(class, at.into(), proto);
    let node = thing.node();
    if let Some(node) = node {
        *world(vm).parted.entry(node).or_default() += 1;
    }
    world(vm).things[at as usize] = Some(Slot {
        thing,
        object,
        part,
        node,
    });
    if let Some(part) = part {
        world(vm).parts.insert(part, at);
    }
    Ok(Value::obj(object))
}

/// The object of an element for this part, such as its `classList`.
pub(crate) fn part(
    vm: &mut Vm,
    id: NodeId,
    part: Part,
    (class, of): (&'static HostClass, Class),
    make: impl FnOnce() -> Thing,
) -> Res<Value> {
    if let Some(at) = world(vm).parts.get(&(id, part)).copied()
        && let Some(object) = world(vm).object_of(Target::Thing(at))
    {
        return Ok(vm.hold(Value::obj(object)));
    }
    let proto = vm.class_proto(of as u16);
    add_part(vm, class, proto, make(), Some((id, part)))
}

/// Throws a `DOMException`.
pub(crate) fn fail<T>(vm: &mut Vm, name: &str, message: &str) -> Res<T> {
    let class = crate::bits::value(vm, File::Misc, "DOMException")?;
    let (message, name) = (vm.string(message), vm.string(name));
    let error = vm.construct(class, &[message, name], class)?;
    vm.throw(error)
}

/// Makes sure that this many nodes can be created, and counts them for the collector.
pub(crate) fn room(vm: &mut Vm, nodes: usize) -> Res<()> {
    if doc(vm).room() < nodes + 1024 {
        return vm.range_error("too many nodes");
    }
    world(vm).made += nodes;
    vm.charge(nodes * 100);
    vm.tick(nodes)
}
