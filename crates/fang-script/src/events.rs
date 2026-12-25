//! Events: their objects, who listens to them, and the way they take through the document.

use crate::table::Class;
use crate::world::{
    PLAIN, Target, Thing, World, add_thing, doc, fail, is_foreign, node_of, now, page, root,
    text_arg, thing_of, world, wrap,
};
use fang_dom::NodeId;
use fang_js::{Args, Member, Res, ScriptError, Value, Vm, accessor, getter, method};

/// Listeners of one target. More are not needed by any real page.
const MAX_LISTENERS: usize = 100_000;

/// What a property of an event is when nobody has set it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Number,
    Flag,
    Text,
    Null,
    Any,
}

use Kind::{Any, Flag, Null, Number, Text};

/// The properties of all kinds of events that only carry a value.
#[rustfmt::skip]
const FIELDS: &[(&str, Kind)] = &[
    ("altKey", Flag), ("animationName", Text), ("button", Number), ("buttons", Number),
    ("charCode", Number), ("clientX", Number), ("clientY", Number), ("clipboardData", Null),
    ("code", Text), ("colno", Number), ("ctrlKey", Flag), ("data", Null), ("dataTransfer", Null),
    ("deltaMode", Number), ("deltaX", Number), ("deltaY", Number), ("deltaZ", Number),
    ("detail", Null), ("elapsedTime", Number), ("error", Any), ("filename", Text),
    ("formData", Null), ("height", Number), ("inputType", Text), ("isComposing", Flag),
    ("isPrimary", Flag), ("key", Text), ("keyCode", Number), ("lastEventId", Text),
    ("lengthComputable", Flag), ("lineno", Number), ("loaded", Number), ("location", Number),
    ("matches", Flag), ("media", Text), ("message", Text), ("metaKey", Flag),
    ("movementX", Number), ("movementY", Number), ("newState", Text), ("newURL", Text),
    ("newValue", Null), ("oldState", Text), ("oldURL", Text), ("oldValue", Null), ("origin", Text), ("persisted", Flag),
    ("pointerId", Number), ("pointerType", Text), ("ports", Any), ("pressure", Number),
    ("promise", Any), ("propertyName", Text), ("pseudoElement", Text), ("reason", Any),
    ("relatedTarget", Null), ("repeat", Flag), ("screenX", Number), ("screenY", Number),
    ("shiftKey", Flag), ("source", Null), ("state", Null),
    ("storageArea", Null), ("submitter", Null),
    ("tiltX", Number), ("tiltY", Number), ("total", Number), ("url", Text), ("view", Null), ("which", Number),
    ("width", Number),
];

/// An event object.
pub(crate) struct Event {
    pub name: Box<str>,
    class: Class,
    target: Value,
    current: Value,
    phase: u8,
    bubbles: bool,
    cancelable: bool,
    composed: bool,
    trusted: bool,
    pub prevented: bool,
    /// The listener that runs now has promised not to call `preventDefault`.
    passive: bool,
    stopped: bool,
    stopped_now: bool,
    dispatching: bool,
    time: f64,
    fields: Vec<(&'static str, Value)>,
    path: Vec<Target>,
}

impl Listener {
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl Event {
    pub fn values(&self, to: &mut Vec<Value>) {
        to.extend([self.target, self.current]);
        to.extend(self.fields.iter().map(|(_, value)| *value));
    }
}

/// Somebody who waits for an event.
pub(crate) struct Listener {
    name: Box<str>,
    /// A function, an object with `handleEvent`, or null for a handler that was taken away.
    pub value: Value,
    /// Set through a property or attribute such as `onclick`.
    handler: bool,
    /// The text of the attribute that the handler was made from.
    written: Option<Box<str>>,
    capture: bool,
    once: bool,
    passive: bool,
    number: u32,
}

/// The kinds of events and what they add to the kind above them.
#[rustfmt::skip]
fn own_fields(class: Class) -> (Option<Class>, &'static [&'static str]) {
    match class {
        Class::UIEvent => (None, &["view", "detail"]),
        Class::MouseEvent => (Some(Class::UIEvent), &[
            "screenX", "screenY", "clientX", "clientY", "ctrlKey", "shiftKey", "altKey", "metaKey",
            "button", "buttons", "relatedTarget", "movementX", "movementY",
        ]),
        Class::PointerEvent => (Some(Class::MouseEvent), &[
            "pointerId", "width", "height", "pressure", "tiltX", "tiltY", "pointerType",
            "isPrimary",
        ]),
        Class::DragEvent => (Some(Class::MouseEvent), &["dataTransfer"]),
        Class::WheelEvent => {
            (Some(Class::MouseEvent), &["deltaX", "deltaY", "deltaZ", "deltaMode"])
        }
        Class::KeyboardEvent => (Some(Class::UIEvent), &[
            "key", "code", "location", "ctrlKey", "shiftKey", "altKey", "metaKey", "repeat",
            "isComposing", "keyCode", "charCode", "which",
        ]),
        Class::InputEvent => (Some(Class::UIEvent), &["data", "inputType", "isComposing"]),
        Class::FocusEvent => (Some(Class::UIEvent), &["relatedTarget"]),
        Class::CompositionEvent => (Some(Class::UIEvent), &["data"]),
        Class::CustomEvent => (None, &["detail"]),
        Class::ErrorEvent => (None, &["message", "filename", "lineno", "colno", "error"]),
        Class::PromiseRejectionEvent => (None, &["promise", "reason"]),
        Class::SubmitEvent => (None, &["submitter"]),
        Class::FormDataEvent => (None, &["formData"]),
        Class::ProgressEvent => (None, &["lengthComputable", "loaded", "total"]),
        Class::MessageEvent => (None, &["data", "origin", "lastEventId", "source", "ports"]),
        Class::HashChangeEvent => (None, &["oldURL", "newURL"]),
        Class::PopStateEvent => (None, &["state"]),
        Class::StorageEvent => {
            (None, &["key", "oldValue", "newValue", "url", "storageArea"])
        }
        Class::PageTransitionEvent => (None, &["persisted"]),
        Class::ToggleEvent => (None, &["oldState", "newState"]),
        Class::TransitionEvent => (None, &["propertyName", "elapsedTime", "pseudoElement"]),
        Class::AnimationEvent => (None, &["animationName", "elapsedTime", "pseudoElement"]),
        Class::ClipboardEvent => (None, &["clipboardData"]),
        Class::MediaQueryListEvent => (None, &["matches", "media"]),
        _ => (None, &[]),
    }
}

/// What the browser says about a new event.
pub(crate) struct Init {
    pub class: Class,
    pub bubbles: bool,
    pub cancelable: bool,
    pub fields: Vec<(&'static str, Value)>,
}

impl Init {
    pub fn new(class: Class) -> Self {
        Self {
            class,
            bubbles: false,
            cancelable: false,
            fields: Vec::new(),
        }
    }

    pub fn bubbles(mut self) -> Self {
        self.bubbles = true;
        self
    }

    pub fn cancelable(mut self) -> Self {
        self.cancelable = true;
        self
    }

    pub fn with(mut self, name: &'static str, value: Value) -> Self {
        self.fields.push((name, value));
        self
    }
}

fn new_event(vm: &mut Vm, name: &str, init: Init, proto: fang_js::ObjId) -> Res<Value> {
    let time = now(vm);
    let event = Event {
        name: name.into(),
        class: init.class,
        target: Value::NULL,
        current: Value::NULL,
        phase: 0,
        bubbles: init.bubbles,
        cancelable: init.cancelable,
        composed: false,
        trusted: false,
        prevented: false,
        passive: false,
        stopped: false,
        stopped_now: false,
        dispatching: false,
        time,
        fields: init.fields,
        path: Vec::new(),
    };
    add_thing(vm, &PLAIN, proto, Thing::Event(Box::new(event)))
}

/// An event of the browser itself. `trusted`: it comes from the person or the page.
pub(crate) fn made(vm: &mut Vm, name: &str, init: Init, trusted: bool) -> Res<Value> {
    let proto = vm.class_proto(init.class as u16);
    let v = new_event(vm, name, init, proto)?;
    if let Some(event) = event_of(vm, v) {
        event.trusted = trusted;
        event.composed = true;
    }
    Ok(v)
}

/// Sends an event. Gives false if a script prevented what follows.
pub(crate) fn fire(vm: &mut Vm, target: Target, name: &str, init: Init) -> Res<bool> {
    let v = made(vm, name, init, true)?;
    dispatch(vm, target, v)
}

/// A simple event that does not bubble, such as `load`.
pub(crate) fn fire_plain(vm: &mut Vm, target: Target, name: &str) -> Res<bool> {
    fire(vm, target, name, Init::new(Class::Event))
}

/// Whether anybody could notice this event, so that it need not be made otherwise. `None`
/// means the document.
pub(crate) fn is_heard(world: &World, target: Option<NodeId>, name: &str) -> bool {
    let attribute = format!("on{name}");
    let waits = |target| {
        let list = world.listeners.get(&target);
        list.is_some_and(|list| list.iter().any(|l| *l.name == *name && !l.value.is_null()))
    };
    let doc = world.doc();
    let around = |id| std::iter::successors(Some(id), |id| doc.parent(*id));
    let written = |id: NodeId| {
        doc.element(id)
            .is_some_and(|e| e.attr(&attribute).is_some())
    };
    if waits(Target::Window) || waits(Target::Node(doc.root())) {
        return true;
    }
    match target {
        Some(target) => around(target).any(|id| waits(Target::Node(id)) || written(id)),
        None => doc.find("body").is_some_and(written),
    }
}

fn event_of(vm: &mut Vm, v: Value) -> Option<&mut Event> {
    let at = thing_of(vm, v)?;
    match world(vm).thing_mut(at) {
        Some(Thing::Event(event)) => Some(event),
        _ => None,
    }
}

fn this_event<'v>(vm: &'v mut Vm, a: &Args) -> Res<&'v mut Event> {
    if event_of(vm, a.this).is_none() {
        return vm.type_error("Illegal invocation");
    }
    Ok(event_of(vm, a.this).expect("it was just there"))
}

/// The object for a target.
fn target_value(vm: &mut Vm, target: Target) -> Value {
    match target {
        Target::Window => Value::obj(vm.global),
        Target::Node(id) if doc(vm).contains(id) => wrap(vm, id),
        Target::Node(_) => Value::NULL,
        Target::Thing(_) => (world(vm).object_of(target)).map_or(Value::NULL, Value::obj),
    }
}

fn target_of(vm: &mut Vm, v: Value) -> Option<Target> {
    if v.is_nullish() || v.as_obj() == Some(vm.global) {
        return Some(Target::Window);
    }
    if let Some(id) = node_of(vm, v) {
        return Some(Target::Node(id));
    }
    let at = thing_of(vm, v)?;
    matches!(world(vm).thing(at), Some(Thing::Target)).then_some(Target::Thing(at))
}

fn this_target(vm: &mut Vm, a: &Args) -> Res<Target> {
    match target_of(vm, a.this) {
        Some(target) => Ok(target),
        None => vm.type_error("Illegal invocation"),
    }
}

/// Sends an event through the document. Gives false if a script prevented what follows.
pub(crate) fn dispatch(vm: &mut Vm, target: Target, v: Value) -> Res<bool> {
    let mut path = vec![target];
    let bubbles = match event_of(vm, v) {
        Some(event) => {
            event.dispatching = true;
            event.stopped = false;
            event.stopped_now = false;
            event.bubbles
        }
        None => return vm.type_error("this is not an event"),
    };
    let is_load = event_of(vm, v).is_some_and(|event| event.trusted && &*event.name == "load");
    if let Target::Node(id) = target {
        let doc = doc(vm);
        path.extend(std::iter::successors(doc.parent(id), |id| doc.parent(*id)).map(Target::Node));
        if path.last() == Some(&Target::Node(doc.root())) && !is_load {
            path.push(Target::Window);
        }
        vm.tick(path.len())?;
    }
    // The window tells about the document here.
    let object = match target {
        Target::Window if is_load => {
            let root = root(vm);
            wrap(vm, root)
        }
        _ => target_value(vm, target),
    };
    let Some(event) = event_of(vm, v) else {
        return Ok(true);
    };
    event.target = object;
    event.path = path.clone();
    let before = std::mem::replace(&mut world(vm).event, v);
    vm.hold(before);
    let mut result = Ok(());
    let up = path.iter().rev().map(|target| (*target, true));
    let down = path.iter().map(|target| (*target, false));
    for (at, capture) in up.chain(down) {
        let phase = match (at == target, capture) {
            (true, _) => 2,
            (false, true) => 1,
            (false, false) if bubbles => 3,
            _ => continue,
        };
        result = invoke(vm, at, v, phase, capture);
        if result.is_err() || event_of(vm, v).is_none_or(|event| event.stopped) {
            break;
        }
    }
    world(vm).event = before;
    let mut allowed = true;
    if let Some(event) = event_of(vm, v) {
        event.phase = 0;
        event.current = Value::NULL;
        event.dispatching = false;
        event.stopped = false;
        event.stopped_now = false;
        event.path = Vec::new();
        allowed = !event.prevented;
    }
    result?;
    Ok(allowed)
}

/// Calls the listeners of one target.
fn invoke(vm: &mut Vm, target: Target, v: Value, phase: u8, capture: bool) -> Res<()> {
    let Some(event) = event_of(vm, v) else {
        return Ok(());
    };
    let name = event.name.clone();
    if !capture {
        read_handler(vm, target, &name)?;
    }
    let waiting: Vec<(u32, Value, bool)> = match world(vm).listeners.get(&target) {
        Some(list) => (list.iter())
            .filter(|l| l.name == name && l.capture == capture && !l.value.is_null())
            .map(|l| (l.number, l.value, l.handler))
            .collect(),
        None => return Ok(()),
    };
    if waiting.is_empty() {
        return Ok(());
    }
    let current = target_value(vm, target);
    for (_, value, _) in &waiting {
        vm.hold(*value);
    }
    if let Some(event) = event_of(vm, v) {
        event.current = current;
        event.phase = phase;
    }
    for (number, value, handler) in waiting {
        let Some(list) = world(vm).listeners.get_mut(&target) else {
            break;
        };
        // One that ran before may have taken this one away.
        let Some(at) = list.iter().position(|l| l.number == number) else {
            continue;
        };
        let passive = list[at].passive;
        if list[at].once {
            list.remove(at);
        }
        if let Some(event) = event_of(vm, v) {
            event.passive = passive;
        }
        let done = call_listener(vm, target, v, current, value, handler);
        if let Some(event) = event_of(vm, v) {
            event.passive = false;
        }
        if let Err(stop) = done {
            let fang_js::Abrupt::Throw = stop else {
                return Err(stop);
            };
            let error = vm.take_exception();
            report(vm, error)?;
        }
        if vm.is_idle() {
            crate::run::checkpoint(vm)?;
        }
        if event_of(vm, v).is_none_or(|event| event.stopped_now) {
            break;
        }
    }
    Ok(())
}

fn call_listener(
    vm: &mut Vm,
    target: Target,
    v: Value,
    current: Value,
    f: Value,
    handler: bool,
) -> Res<()> {
    if !handler {
        if vm.is_callable(f) {
            return vm.call(f, current, &[v]).map(drop);
        }
        let Some(object) = f.as_obj() else {
            return Ok(());
        };
        let method = vm.get_name(object, "handleEvent")?;
        return vm.call(method, f, &[v]).map(drop);
    }
    // The handler for errors of the window is the only one that gets more than the event.
    let is_error = event_of(vm, v).is_some_and(|e| e.class == Class::ErrorEvent);
    let result = if is_error && target == Target::Window {
        let names = ["message", "filename", "lineno", "colno", "error"];
        let values = names.map(|name| field_value(vm, v, name));
        vm.call(f, current, &values)?
    } else {
        vm.call(f, current, &[v])?
    };
    let prevents = if is_error && target == Target::Window {
        result == Value::TRUE
    } else {
        result == Value::FALSE
    };
    if prevents && let Some(event) = event_of(vm, v) {
        event.prevented |= event.cancelable;
    }
    Ok(())
}

/// Attributes of `<body>` that belong to the window.
const OF_WINDOW: &[&str] = &[
    "afterprint",
    "beforeprint",
    "beforeunload",
    "blur",
    "error",
    "focus",
    "hashchange",
    "load",
    "message",
    "offline",
    "online",
    "pagehide",
    "pageshow",
    "popstate",
    "resize",
    "scroll",
    "storage",
    "unload",
];

/// Makes a function from an attribute such as `onclick`, if there is a new one.
fn read_handler(vm: &mut Vm, target: Target, name: &str) -> Res<()> {
    let element = match target {
        Target::Node(id) => Some(id),
        // The body has the handlers of the window.
        Target::Window if OF_WINDOW.contains(&name) => {
            let doc = doc(vm);
            let html = doc
                .children(doc.root())
                .find(|id| doc.element(*id).is_some());
            html.and_then(|html| {
                let is_body = |id: &NodeId| doc.element(*id).is_some_and(|e| &*e.name == "body");
                doc.children(html).find(is_body)
            })
        }
        _ => None,
    };
    let Some(id) = element else { return Ok(()) };
    let attribute = format!("on{name}");
    let doc = doc(vm);
    if target == Target::Node(id)
        && OF_WINDOW.contains(&name)
        && doc.element(id).is_some_and(|e| &*e.name == "body")
    {
        return Ok(());
    }
    let text = doc.element(id).and_then(|e| e.attr(&attribute));
    let text: Option<Box<str>> = text.map(Into::into);
    let list = world(vm).listeners.get(&target);
    let old = list.and_then(|list| list.iter().find(|l| l.handler && *l.name == *name));
    match (&text, old) {
        (None, _) => return Ok(()),
        // Something that a script has set counts until the attribute changes.
        (Some(_), Some(old)) if old.written.is_none() || old.written == text => return Ok(()),
        _ => {}
    }
    let text = text.expect("it was just there");
    let mut scope = Vec::new();
    if target != Target::Window {
        let root = root(vm);
        scope.push(wrap(vm, root));
        if let Some(form) = fang_forms::form_of(page(vm).doc(), id) {
            scope.push(wrap(vm, form));
        }
        scope.push(wrap(vm, id));
    }
    let parameters = match (target, name) {
        (Target::Window, "error") => "event, source, lineno, colno, error",
        _ => "event",
    };
    let file = page(vm).url().to_string();
    let f = match vm.function_from(&file, parameters, &text, &scope) {
        Ok(f) => f,
        Err(fang_js::Abrupt::Throw) => {
            let error = vm.take_exception();
            report(vm, error)?;
            Value::NULL
        }
        Err(stop) => return Err(stop),
    };
    set_handler(vm, target, name, f, Some(text));
    Ok(())
}

fn set_handler(vm: &mut Vm, target: Target, name: &str, value: Value, written: Option<Box<str>>) {
    vm.charge(size_of::<Listener>());
    let world = world(vm);
    world.watch.number += 1;
    let number = world.watch.number;
    let list = world.listeners.entry(target).or_default();
    if let Some(old) = list.iter_mut().find(|l| l.handler && *l.name == *name) {
        old.value = value;
        old.written = written;
        return;
    }
    let listener = Listener {
        name: name.into(),
        value,
        handler: true,
        capture: false,
        once: false,
        passive: false,
        number,
        written,
    };
    // An attribute was there before anything that a script has added.
    let at = if listener.written.is_some() {
        0
    } else {
        list.len()
    };
    list.insert(at, listener);
}

/// An attribute such as `onclick` changed, so what a script has set there does not count.
pub(crate) fn attribute_changed(vm: &mut Vm, id: NodeId, attribute: &str) {
    let Some(name) = attribute.strip_prefix("on") else {
        return;
    };
    let target = handler_target(vm, Target::Node(id), name);
    if let Some(list) = world(vm).listeners.get_mut(&target) {
        list.retain(|l| !(l.handler && *l.name == *name));
    }
}

/// Handlers of the window can also be set on the body.
fn handler_target(vm: &mut Vm, target: Target, name: &str) -> Target {
    if let Target::Node(id) = target
        && OF_WINDOW.contains(&name)
        && doc(vm).element(id).is_some_and(|e| &*e.name == "body")
    {
        return Target::Window;
    }
    target
}

/// Getter for `onclick` and similar. The extra text is the name of the event.
pub(crate) fn get_handler(vm: &mut Vm, a: &Args) -> Res<Value> {
    let name = vm.extra(a);
    let target = this_target(vm, a)?;
    let target = handler_target(vm, target, name);
    read_handler(vm, target, name)?;
    let list = world(vm).listeners.get(&target);
    let found = list.and_then(|list| list.iter().find(|l| l.handler && *l.name == *name));
    Ok(found.map_or(Value::NULL, |l| l.value))
}

pub(crate) fn put_handler(vm: &mut Vm, a: &Args) -> Res<Value> {
    let name = vm.extra(a);
    let target = this_target(vm, a)?;
    let target = handler_target(vm, target, name);
    let v = vm.arg(a, 0);
    let v = if v.is_obj() { v } else { Value::NULL };
    set_handler(vm, target, name, v, None);
    Ok(Value::UNDEFINED)
}

// EventTarget

fn new_target(vm: &mut Vm, a: &Args) -> Res<Value> {
    let proto = vm.proto_of_new(a, Class::EventTarget as u16)?;
    add_thing(vm, &PLAIN, proto, Thing::Target)
}

struct Options {
    capture: bool,
    once: bool,
    passive: Option<bool>,
    signal: Value,
}

fn options(vm: &mut Vm, v: Value) -> Res<Options> {
    let mut found = Options {
        capture: false,
        once: false,
        passive: None,
        signal: Value::UNDEFINED,
    };
    let Some(object) = v.as_obj() else {
        found.capture = vm.to_bool(v);
        return Ok(found);
    };
    let capture = vm.get_name(object, "capture")?;
    found.capture = vm.to_bool(capture);
    let once = vm.get_name(object, "once")?;
    found.once = vm.to_bool(once);
    let passive = vm.get_name(object, "passive")?;
    if !passive.is_undefined() {
        found.passive = Some(vm.to_bool(passive));
    }
    let signal = vm.get_name(object, "signal")?;
    found.signal = vm.hold(signal);
    Ok(found)
}

fn add_listener(vm: &mut Vm, a: &Args) -> Res<Value> {
    let target = this_target(vm, a)?;
    let name = text_arg(vm, a, 0)?;
    let f = vm.arg(a, 1);
    let v = vm.arg(a, 2);
    let options = options(vm, v)?;
    if !f.is_obj() {
        if f.is_nullish() {
            return Ok(Value::UNDEFINED);
        }
        return vm.type_error("parameter 2 is not of type 'EventListener'");
    }
    if let Some(signal) = options.signal.as_obj() {
        let aborted = vm.get_name(signal, "aborted")?;
        if vm.to_bool(aborted) {
            return Ok(Value::UNDEFINED);
        }
        // The listener goes when the signal says so.
        let name = vm.string(&name);
        let data = vec![a.this, name, f, Value::bool(options.capture)];
        let off = vm.closure("", 0, remove_captured, data);
        let add = vm.get_name(signal, "addEventListener")?;
        let abort = vm.string("abort");
        vm.call(add, options.signal, &[abort, Value::obj(off)])?;
    }
    vm.charge(size_of::<Listener>() + name.len());
    let world = world(vm);
    world.watch.number += 1;
    let number = world.watch.number;
    let list = world.listeners.entry(target).or_default();
    let same = |l: &Listener| !l.handler && l.value == f && l.capture == options.capture;
    if list.iter().any(|l| same(l) && *l.name == *name) {
        return Ok(Value::UNDEFINED);
    }
    if list.len() >= MAX_LISTENERS {
        return vm.range_error("too many listeners");
    }
    // Scrolling must not wait for listeners of the whole page.
    let passive = options.passive.unwrap_or_else(|| {
        target == Target::Window && matches!(&*name, "touchstart" | "touchmove" | "wheel")
    });
    list.push(Listener {
        name: name.into(),
        value: f,
        handler: false,
        written: None,
        capture: options.capture,
        once: options.once,
        passive,
        number,
    });
    Ok(Value::UNDEFINED)
}

fn take_away(vm: &mut Vm, target: Target, name: &str, f: Value, capture: bool) {
    if let Some(list) = world(vm).listeners.get_mut(&target) {
        list.retain(|l| l.handler || l.value != f || l.capture != capture || *l.name != *name);
    }
}

fn remove_captured(vm: &mut Vm, a: &Args) -> Res<Value> {
    let [this, name, f, capture] = [0, 1, 2, 3].map(|n| vm.captured(a, n));
    let name = vm.to_text(name)?;
    if let Some(target) = target_of(vm, this) {
        take_away(vm, target, &name, f, capture == Value::TRUE);
    }
    Ok(Value::UNDEFINED)
}

fn remove_listener(vm: &mut Vm, a: &Args) -> Res<Value> {
    let target = this_target(vm, a)?;
    let name = text_arg(vm, a, 0)?;
    let (f, v) = (vm.arg(a, 1), vm.arg(a, 2));
    let capture = match v.as_obj() {
        Some(object) => vm.get_name(object, "capture")?,
        None => v,
    };
    let capture = vm.to_bool(capture);
    take_away(vm, target, &name, f, capture);
    Ok(Value::UNDEFINED)
}

fn dispatch_event(vm: &mut Vm, a: &Args) -> Res<Value> {
    let target = this_target(vm, a)?;
    let v = vm.arg(a, 0);
    let Some(event) = event_of(vm, v) else {
        return vm.type_error("parameter 1 is not of type 'Event'");
    };
    if event.dispatching || event.name.is_empty() {
        return fail(
            vm,
            "InvalidStateError",
            "The event is already being dispatched",
        );
    }
    event.trusted = false;
    // A click does the same as one with the mouse.
    let is_click = &*event.name == "click";
    if let Target::Node(id) = target
        && is_click
    {
        return crate::act::click_with(vm, id, v).map(Value::bool);
    }
    dispatch(vm, target, v).map(Value::bool)
}

pub(crate) const TARGET: &[Member] = &[
    method("addEventListener", 2, add_listener),
    method("dispatchEvent", 1, dispatch_event),
    method("removeEventListener", 2, remove_listener),
];

pub(crate) const NEW_TARGET: fang_js::NativeFn = new_target;

// Event

/// The constructor of all kinds of events.
pub(crate) fn construct(vm: &mut Vm, a: &Args) -> Res<Value> {
    let name = vm.native_name(a);
    let class = crate::table::by_name(name).unwrap_or(Class::Event);
    let proto = vm.proto_of_new(a, class as u16)?;
    let name = text_arg(vm, a, 0)?;
    let mut init = Init::new(class);
    let mut composed = false;
    if let Some(object) = vm.arg(a, 1).as_obj() {
        let flag = |vm: &mut Vm, name| {
            let v = vm.get_name(object, name)?;
            Ok(vm.to_bool(v))
        };
        init.bubbles = flag(vm, "bubbles")?;
        init.cancelable = flag(vm, "cancelable")?;
        composed = flag(vm, "composed")?;
        let mut at = Some(class);
        while let Some(class) = at {
            let (parent, names) = own_fields(class);
            for name in names {
                let v = vm.get_name(object, name)?;
                if v.is_undefined() {
                    continue;
                }
                let kind = FIELDS.iter().find(|(field, _)| field == name);
                let v = match kind.map(|(_, kind)| *kind) {
                    Some(Number) => Value::num(vm.to_number(v)?),
                    Some(Flag) => Value::bool(vm.to_bool(v)),
                    Some(Text) => Value::str(vm.to_string(v)?),
                    _ => v,
                };
                vm.hold(v);
                init.fields.push((name, v));
            }
            at = parent;
        }
    }
    let v = new_event(vm, &name, init, proto)?;
    if let Some(event) = event_of(vm, v) {
        event.composed = composed;
    }
    Ok(v)
}

/// `document.createEvent`.
pub(crate) fn create(vm: &mut Vm, name: &str) -> Res<Value> {
    let class = match name.to_ascii_lowercase().as_str() {
        "event" | "events" | "htmlevents" | "svgevents" => Class::Event,
        "uievent" | "uievents" => Class::UIEvent,
        "mouseevent" | "mouseevents" => Class::MouseEvent,
        "keyboardevent" => Class::KeyboardEvent,
        "customevent" => Class::CustomEvent,
        "focusevent" => Class::FocusEvent,
        "compositionevent" | "textevent" => Class::CompositionEvent,
        "messageevent" => Class::MessageEvent,
        "hashchangeevent" => Class::HashChangeEvent,
        "dragevent" => Class::DragEvent,
        _ => {
            return fail(
                vm,
                "NotSupportedError",
                "This kind of event is not supported",
            );
        }
    };
    let proto = vm.class_proto(class as u16);
    new_event(vm, "", Init::new(class), proto)
}

fn field_value(vm: &mut Vm, v: Value, name: &str) -> Value {
    let found = event_of(vm, v).and_then(|event| {
        let mut fields = event.fields.iter();
        fields.find(|(own, _)| *own == name).map(|(_, v)| *v)
    });
    found.unwrap_or_else(|| {
        let kind = FIELDS.iter().find(|(field, _)| *field == name);
        match kind.map(|(_, kind)| *kind) {
            Some(Number) => Value::int(0),
            Some(Flag) => Value::FALSE,
            Some(Text) => vm.string(""),
            Some(Null) => Value::NULL,
            _ => Value::UNDEFINED,
        }
    })
}

/// Getter of everything that only carries a value.
pub(crate) fn field(vm: &mut Vm, a: &Args) -> Res<Value> {
    let name = vm.native_name(a);
    this_event(vm, a)?;
    Ok(field_value(vm, a.this, name))
}

/// Getter for places that are calculated from another one.
fn place(vm: &mut Vm, a: &Args) -> Res<Value> {
    this_event(vm, a)?;
    let name = vm.native_name(a);
    let own = if name.ends_with(['X', 'x']) {
        "clientX"
    } else {
        "clientY"
    };
    let v = field_value(vm, a.this, own);
    let mut n = v.as_num().unwrap_or(0.0);
    let look = page(vm).look();
    if name == "pageY" {
        n += f64::from(look.scroll);
    }
    if name.starts_with("offset")
        && let Some(target) = this_event(vm, a)?.target.as_obj()
        && let Some(id) = node_of(vm, Value::obj(target))
        && let Some(area) = page(vm).areas(id).first()
    {
        n -= f64::from(if name == "offsetX" {
            area.x
        } else {
            area.y - look.scroll
        });
    }
    Ok(Value::num(n))
}

fn modifier(vm: &mut Vm, a: &Args) -> Res<Value> {
    this_event(vm, a)?;
    let name = text_arg(vm, a, 0)?;
    let name = match name.as_str() {
        "Control" => "ctrlKey",
        "Shift" => "shiftKey",
        "Alt" => "altKey",
        "Meta" => "metaKey",
        _ => return Ok(Value::FALSE),
    };
    Ok(field_value(vm, a.this, name))
}

fn prevent(vm: &mut Vm, a: &Args) -> Res<Value> {
    let event = this_event(vm, a)?;
    event.prevented |= event.cancelable && !event.passive;
    Ok(Value::UNDEFINED)
}

fn stop(vm: &mut Vm, a: &Args) -> Res<Value> {
    this_event(vm, a)?.stopped = true;
    Ok(Value::UNDEFINED)
}

fn stop_now(vm: &mut Vm, a: &Args) -> Res<Value> {
    let event = this_event(vm, a)?;
    (event.stopped, event.stopped_now) = (true, true);
    Ok(Value::UNDEFINED)
}

fn init_event(vm: &mut Vm, a: &Args) -> Res<Value> {
    let name = text_arg(vm, a, 0)?;
    let (bubbles, cancelable) = (vm.arg(a, 1), vm.arg(a, 2));
    let (bubbles, cancelable) = (vm.to_bool(bubbles), vm.to_bool(cancelable));
    let names: &[&'static str] = match vm.native_name(a) {
        "initCustomEvent" => &["detail"],
        "initUIEvent" => &["view", "detail"],
        "initMouseEvent" => &[
            "view",
            "detail",
            "screenX",
            "screenY",
            "clientX",
            "clientY",
            "ctrlKey",
            "altKey",
            "shiftKey",
            "metaKey",
            "button",
            "relatedTarget",
        ],
        "initMessageEvent" => &["data", "origin", "lastEventId", "source", "ports"],
        _ => &[],
    };
    let fields = names.iter().enumerate();
    let fields = fields
        .map(|(at, name)| (*name, vm.arg(a, at + 3)))
        .collect();
    let event = this_event(vm, a)?;
    if !event.dispatching {
        event.name = name.into();
        (event.bubbles, event.cancelable) = (bubbles, cancelable);
        event.prevented = false;
        event.fields = fields;
    }
    Ok(Value::UNDEFINED)
}

fn path(vm: &mut Vm, a: &Args) -> Res<Value> {
    let path = this_event(vm, a)?.path.clone();
    let path = path.into_iter().map(|target| target_value(vm, target));
    let path = path.collect();
    Ok(Value::obj(vm.array(path)))
}

macro_rules! flag {
    ($name:literal, $field:ident) => {
        getter($name, |vm, a| Ok(Value::bool(this_event(vm, a)?.$field)))
    };
}

pub(crate) const EVENT: &[Member] = &[
    getter("type", |vm, a| {
        let name = this_event(vm, a)?.name.clone();
        Ok(vm.string(&name))
    }),
    getter("target", |vm, a| Ok(this_event(vm, a)?.target)),
    getter("srcElement", |vm, a| Ok(this_event(vm, a)?.target)),
    getter("currentTarget", |vm, a| Ok(this_event(vm, a)?.current)),
    getter("eventPhase", |vm, a| {
        Ok(Value::int(this_event(vm, a)?.phase.into()))
    }),
    getter("timeStamp", |vm, a| Ok(Value::num(this_event(vm, a)?.time))),
    flag!("bubbles", bubbles),
    flag!("cancelable", cancelable),
    flag!("composed", composed),
    flag!("isTrusted", trusted),
    flag!("defaultPrevented", prevented),
    accessor(
        "returnValue",
        |vm, a| Ok(Value::bool(!this_event(vm, a)?.prevented)),
        |vm, a| {
            let v = vm.arg(a, 0);
            if vm.to_bool(v) {
                Ok(Value::UNDEFINED)
            } else {
                prevent(vm, a)
            }
        },
    ),
    accessor(
        "cancelBubble",
        |vm, a| Ok(Value::bool(this_event(vm, a)?.stopped)),
        |vm, a| {
            let v = vm.arg(a, 0);
            if vm.to_bool(v) {
                stop(vm, a)
            } else {
                Ok(Value::UNDEFINED)
            }
        },
    ),
    method("composedPath", 0, path),
    method("initEvent", 1, init_event),
    method("preventDefault", 0, prevent),
    method("stopImmediatePropagation", 0, stop_now),
    method("stopPropagation", 0, stop),
    Member::Const("NONE", 0.0),
    Member::Const("CAPTURING_PHASE", 1.0),
    Member::Const("AT_TARGET", 2.0),
    Member::Const("BUBBLING_PHASE", 3.0),
];

pub(crate) const PHASES: &[Member] = &[
    Member::Const("NONE", 0.0),
    Member::Const("CAPTURING_PHASE", 1.0),
    Member::Const("AT_TARGET", 2.0),
    Member::Const("BUBBLING_PHASE", 3.0),
];

pub(crate) const MOUSE: &[Member] = &[
    getter("screenX", field),
    getter("screenY", field),
    getter("clientX", field),
    getter("clientY", field),
    getter("ctrlKey", field),
    getter("shiftKey", field),
    getter("altKey", field),
    getter("metaKey", field),
    getter("button", field),
    getter("buttons", field),
    getter("relatedTarget", field),
    getter("movementX", field),
    getter("movementY", field),
    getter("pageX", place),
    getter("pageY", place),
    getter("x", place),
    getter("y", place),
    getter("offsetX", place),
    getter("offsetY", place),
    getter("layerX", place),
    getter("layerY", place),
    method("getModifierState", 1, modifier),
    method("initMouseEvent", 1, init_event),
];

pub(crate) const KEYBOARD: &[Member] = &[
    getter("key", field),
    getter("code", field),
    getter("location", field),
    getter("ctrlKey", field),
    getter("shiftKey", field),
    getter("altKey", field),
    getter("metaKey", field),
    getter("repeat", field),
    getter("isComposing", field),
    getter("keyCode", field),
    getter("charCode", field),
    getter("which", field),
    method("getModifierState", 1, modifier),
];

pub(crate) const UI: &[Member] = &[
    getter("view", field),
    getter("detail", field),
    method("initUIEvent", 1, init_event),
];

pub(crate) const CUSTOM: &[Member] = &[
    getter("detail", field),
    method("initCustomEvent", 1, init_event),
];

pub(crate) const MESSAGE: &[Member] = &[
    getter("data", field),
    getter("origin", field),
    getter("lastEventId", field),
    getter("source", field),
    getter("ports", field),
    method("initMessageEvent", 1, init_event),
];

// Errors

/// Tells the page about an error that nobody has caught.
pub(crate) fn report(vm: &mut Vm, error: Value) -> Res<()> {
    vm.hold(error);
    let info = vm.error_info(error);
    let text = format!("Uncaught {info}");
    let (mut file, mut line, mut column) = (String::new(), 0, 0);
    if let ScriptError::Thrown { trace, .. } = &info
        && let Some(first) = trace.first()
    {
        (file, line, column) = (first.file.clone(), first.line, first.column);
    }
    // Another site keeps its errors to itself.
    let (text, error) = if is_foreign(vm, &file) {
        (file, line, column) = (String::new(), 0, 0);
        ("Script error.".to_owned(), Value::NULL)
    } else {
        let end = text.rfind(" (").unwrap_or(text.len());
        (text[..end].to_owned(), error)
    };
    let log = format!("Uncaught {info}");
    // An error in a handler for errors is not reported again.
    if std::mem::replace(&mut world(vm).watch.reporting, true) {
        page(vm).log(&log);
        return Ok(());
    }
    let init = Init::new(Class::ErrorEvent)
        .cancelable()
        .with("message", vm.string(&text))
        .with("filename", vm.string(&file))
        .with("lineno", Value::int(line as i32))
        .with("colno", Value::int(column as i32))
        .with("error", error);
    let result = fire(vm, Target::Window, "error", init);
    world(vm).watch.reporting = false;
    if result? {
        page(vm).log(&log);
    }
    Ok(())
}
