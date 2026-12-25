//! For a host with many classes and objects, such as a page with its document.
//!
//! Classes are static tables that are filled when a script first looks into them, like the
//! built-in objects. Objects of the host can belong to groups that live and die together.

use std::any::Any;

use crate::builtins::ctor;
use crate::heap::{Marker, weak_key};
use crate::object::*;
use crate::value::*;
use crate::vm::{Args, NativeDef, NativeFn, Res, Vm};

/// A class of the host.
pub struct Interface {
    pub name: &'static str,
    /// The class that it extends: its place in the table.
    pub parent: Option<u16>,
    pub ctor: NativeDef,
    pub members: &'static [Member],
    pub statics: &'static [Member],
    /// Scripts find it by its name in the global object.
    pub global: bool,
}

/// A property of the prototype of a class, or of the class itself.
pub enum Member {
    Method(NativeDef),
    /// An accessor that cannot be set.
    Get(NativeDef),
    /// An accessor with a getter and a setter.
    Both(NativeDef, NativeDef),
    Const(&'static str, f64),
    /// The method for `for of`.
    Iterator(NativeDef),
    /// `entries`, `forEach`, `keys`, `values` and `for of`, as arrays have them.
    LikeArray,
    /// Members that several classes share.
    All(&'static [Member]),
}

/// A native function for the tables. `extra` can be read with [`Vm::extra`], so that many
/// properties can share a function.
pub const fn native(name: &'static str, len: u8, f: NativeFn, extra: &'static str) -> NativeDef {
    NativeDef {
        name,
        len,
        ctor: false,
        f,
        extra,
    }
}

pub const fn method(name: &'static str, len: u8, f: NativeFn) -> Member {
    Member::Method(native(name, len, f, ""))
}

pub const fn getter(name: &'static str, f: NativeFn) -> Member {
    Member::Get(native(name, 0, f, ""))
}

pub const fn accessor(name: &'static str, get: NativeFn, set: NativeFn) -> Member {
    Member::Both(native(name, 0, get, ""), native(name, 1, set, ""))
}

/// Like `accessor`, with a text for both functions.
pub const fn accessor_of(
    name: &'static str,
    get: NativeFn,
    set: NativeFn,
    extra: &'static str,
) -> Member {
    Member::Both(native(name, 0, get, extra), native(name, 1, set, extra))
}

impl Interface {
    /// A class that scripts cannot make objects of.
    pub const fn new(
        name: &'static str,
        parent: Option<u16>,
        members: &'static [Member],
    ) -> Interface {
        Interface::with(name, parent, 0, illegal, members)
    }

    pub const fn with(
        name: &'static str,
        parent: Option<u16>,
        len: u8,
        make: NativeFn,
        members: &'static [Member],
    ) -> Interface {
        Interface {
            name,
            parent,
            ctor: ctor(name, len, make),
            members,
            statics: &[],
            global: true,
        }
    }
}

fn illegal(vm: &mut Vm, _: &Args) -> Res<Value> {
    vm.type_error("Illegal constructor")
}

/// Things of the host that can be reached from each other, such as the nodes of a tree. If
/// a script holds one of them, all stay.
#[derive(Default)]
pub struct Group {
    /// The host itself holds it.
    pub always: bool,
    /// The objects that scripts see. One that nobody holds is freed even while the group
    /// lives, unless that could be noticed: it has properties or is a weak key, or the host
    /// sets the second value.
    pub members: Vec<(ObjId, bool)>,
    /// Values that stay as long as the group.
    pub values: Vec<Value>,
    /// Numbers of other groups that stay as long as this one.
    pub links: Vec<u32>,
}

/// How the collector asks the host.
#[derive(Clone, Copy)]
pub struct Keeper {
    pub groups: fn(&mut dyn Any) -> Vec<Group>,
    /// Called after a collection with the groups that are still alive.
    pub done: fn(&mut dyn Any, &[bool]),
}

/// The tables of a host and where their objects are.
#[derive(Clone, Copy, Default)]
pub(crate) struct Classes {
    table: &'static [Interface],
    first: u32,
}

impl Classes {
    pub fn trace(&self, m: &mut Marker) {
        for i in 0..self.table.len() as u32 * 2 {
            m.obj(ObjId(self.first + i));
        }
    }
}

/// Fills a class or a prototype of the host. Does nothing for other objects.
pub(crate) fn fill(vm: &mut Vm, id: ObjId) {
    let classes = vm.classes;
    let n = id.0.wrapping_sub(classes.first) as usize;
    let Some(class) = classes.table.get(n / 2) else {
        return;
    };
    let proto = ObjId(classes.first + (n as u32 | 1));
    let members = if n.is_multiple_of(2) {
        let key = Key::Str(vm.names.prototype);
        vm.heap.add_prop(id, key, Value::obj(proto), 0);
        class.statics
    } else {
        if class.members.len() > 4 {
            let parent = vm.heap.proto(id);
            vm.heap.to_dict(id, parent);
        }
        let ctor = Value::obj(ObjId(id.0 - 1));
        let key = Key::Str(vm.names.constructor);
        vm.heap.add_prop(id, key, ctor, attr::HIDDEN);
        let tag = Value::str(vm.heap.intern(class.name));
        let key = Key::Sym(vm.syms.to_string_tag);
        vm.heap.add_prop(id, key, tag, attr::C);
        class.members
    };
    for member in members {
        add_member(vm, id, member);
    }
}

fn add_member(vm: &mut Vm, id: ObjId, member: &'static Member) {
    let shown = attr::ALL;
    let (key, value, attrs) = match member {
        Member::Method(d) => {
            let key = Key::Str(vm.heap.intern(d.name));
            (key, Value::obj(vm.native(d)), shown)
        }
        Member::Get(d) | Member::Both(d, _) => {
            let get = Value::obj(vm.native(d));
            let set = match member {
                Member::Both(_, d) => Value::obj(vm.native(d)),
                _ => Value::UNDEFINED,
            };
            let pair = vm.make_accessor(get, set);
            let key = Key::Str(vm.heap.intern(d.name));
            (key, pair, attr::E | attr::C | attr::ACCESSOR)
        }
        Member::Const(name, n) => (Key::Str(vm.heap.intern(name)), Value::num(*n), attr::E),
        Member::Iterator(d) => {
            let key = Key::Sym(vm.syms.iterator);
            (key, Value::obj(vm.native(d)), attr::HIDDEN)
        }
        Member::All(members) => {
            for member in *members {
                add_member(vm, id, member);
            }
            return;
        }
        Member::LikeArray => {
            for name in ["entries", "forEach", "keys", "values"] {
                let key = Key::Str(vm.heap.intern(name));
                let from = vm.intr.array_proto;
                let found = vm.own_plain(from, key).ok().flatten();
                let value = found.map_or(Value::UNDEFINED, |own| own.value);
                vm.heap.add_prop(id, key, value, shown);
            }
            let key = Key::Sym(vm.syms.iterator);
            (key, vm.intr.array_values, attr::HIDDEN)
        }
    };
    vm.heap.add_prop(id, key, value, attrs);
}

impl Vm {
    /// Makes the classes of the host, still empty. Must come first in a new runtime, and
    /// only once. `global` is the class of the global object.
    pub(crate) fn add_classes(&mut self, table: &'static [Interface], global: u16) {
        let mut objects = Vec::with_capacity(table.len() * 2);
        for _ in 0..table.len() * 2 {
            let o = Object::new(ShapeId::NONE, Kind::Ordinary);
            objects.push(self.heap.add_obj(o));
        }
        let first = objects.first().map_or(0, |o| o.0);
        assert!(
            objects
                .iter()
                .enumerate()
                .all(|(i, o)| o.0 == first + i as u32),
            "classes are made in a new runtime"
        );
        self.classes = Classes { table, first };
        for (i, class) in table.iter().enumerate() {
            let (ctor, proto) = (objects[i * 2], objects[i * 2 + 1]);
            let parent = class.parent.map(|p| p as usize * 2);
            let above = parent.map_or(self.intr.function_proto, |p| objects[p]);
            let shape = self.heap.root_shape(above);
            let o = self.heap.obj_mut(ctor);
            (o.shape, o.kind) = (shape, Kind::Native(&class.ctor));
            o.flags = flag::LAZY | flag::IS_PROTO;
            let above = parent.map_or(self.intr.object_proto, |p| objects[p + 1]);
            let shape = self.heap.root_shape(above);
            let o = self.heap.obj_mut(proto);
            o.shape = shape;
            o.flags = flag::LAZY | flag::IS_PROTO;
        }
        // The global object is still empty, so it can simply get another prototype.
        let shape = self.heap.root_shape(objects[global as usize * 2 + 1]);
        self.heap.obj_mut(self.global).shape = shape;
        // A look at the global object fills it, so that the names do not get lost.
        let key = Key::Str(self.names.prototype);
        let _ = self.own_plain(self.global, key);
        for (i, class) in table.iter().enumerate().filter(|(_, class)| class.global) {
            let key = Key::Str(self.heap.intern(class.name));
            let value = Value::obj(objects[i * 2]);
            self.heap.add_prop(self.global, key, value, attr::HIDDEN);
        }
    }

    /// The prototype of a class of the host.
    pub fn class_proto(&self, class: u16) -> ObjId {
        ObjId(self.classes.first + u32::from(class) * 2 + 1)
    }

    /// The constructor of a class of the host.
    pub fn class_ctor(&self, class: u16) -> ObjId {
        ObjId(self.classes.first + u32::from(class) * 2)
    }

    /// In the constructor of a class of the host: the prototype for the new object. Throws
    /// if it was called without `new`.
    pub fn proto_of_new(&mut self, a: &Args, class: u16) -> Res<ObjId> {
        let own = self.class_proto(class);
        let Some(target) = a.new_target.as_obj() else {
            return self.type_error("this class needs new");
        };
        if target == a.callee {
            return Ok(own);
        }
        let v = self.get(target, Key::Str(self.names.prototype))?;
        Ok(v.as_obj().unwrap_or(own))
    }

    /// The text from the table for the function that runs now.
    pub fn extra(&self, a: &Args) -> &'static str {
        match &self.heap.obj(a.callee).kind {
            Kind::Native(d) => d.extra,
            _ => "",
        }
    }

    /// The name in the table for the function that runs now.
    pub fn native_name(&self, a: &Args) -> &'static str {
        match &self.heap.obj(a.callee).kind {
            Kind::Native(d) => d.name,
            _ => "",
        }
    }

    /// Changes the prototype of an object of the host.
    pub fn set_proto(&mut self, o: ObjId, proto: ObjId) -> Res<bool> {
        self.set_proto_of(o, proto)
    }

    /// The prototype of an object.
    pub fn proto(&mut self, o: ObjId) -> Res<Option<ObjId>> {
        Ok(Some(self.proto_of(o)?).filter(|proto| !proto.is_none()))
    }

    /// Counts memory outside the heap that goes away with its objects, so that collections
    /// come early enough. It counts until the next one.
    pub fn charge(&mut self, bytes: usize) {
        self.heap.bytes = self.heap.bytes.saturating_add(bytes);
    }

    /// Runs a script in the global scope.
    pub fn run_text(&mut self, name: &str, source: &str) -> Res<Value> {
        self.run_script(name, source.as_bytes())
    }

    /// Whether no script function is running, so that jobs may run.
    pub fn is_idle(&self) -> bool {
        self.frames.is_empty()
    }

    /// Runs the next waiting job, such as a function given to `then`. Gives false if there
    /// is none.
    pub fn next_job(&mut self) -> Res<bool> {
        self.run_job()
    }

    /// Tells the host about promises that were rejected and nobody listens to.
    pub fn report_rejections(&mut self) {
        self.tell_rejections();
    }

    /// What is known about a thrown value.
    pub fn error_info(&mut self, v: Value) -> crate::ScriptError {
        self.describe_error(v)
    }

    /// A function with the given parameter and body, as attributes such as `onclick` have
    /// them. The names in `scope` are looked up in these objects first, the last one first.
    pub fn function_from(
        &mut self,
        name: &str,
        params: &str,
        body: &str,
        scope: &[Value],
    ) -> Res<Value> {
        // The objects are parameters around it, because a `with` needs a name.
        let names: Vec<String> = (0..scope.len()).map(|i| format!("$scope{i}")).collect();
        let around: String = names.iter().map(|n| format!("with({n}) ")).collect();
        // The body must be complete on its own, so that it cannot close the function.
        let check = format!("(function({params}){{{body}\n}})");
        self.check_syntax(name, &format!("function f({params}){{{body}\n}}"))?;
        let text = format!("(function({}){{{around} return {check}}})", names.join(","));
        let maker = self.run_script(name, text.as_bytes())?;
        self.call(maker, Value::UNDEFINED, scope)
    }

    fn check_syntax(&mut self, name: &str, text: &str) -> Res<()> {
        let script = self.new_script(name, text.as_bytes(), false);
        self.compile_script(&script, crate::code::FnKind::Script, false, 0, None)?;
        Ok(())
    }
}

impl Marker<'_> {
    /// Marks what groups keep alive, together with weak maps. Tells which groups live.
    pub fn outside(&mut self, groups: &[Group]) -> Vec<bool> {
        let mut alive = vec![false; groups.len()];
        let mut of: FastMap<ObjId, u32> = FastMap::default();
        for (i, group) in groups.iter().enumerate() {
            of.extend(group.members.iter().map(|(o, _)| (*o, i as u32)));
        }
        let mut weak: FastMap<ObjId, ()> = FastMap::default();
        let mut wake: Vec<u32> = (0..groups.len() as u32)
            .filter(|i| groups[*i as usize].always)
            .collect();
        let mut seen = 0;
        loop {
            self.ephemerons();
            // Weak maps that turned up can have members as their keys.
            while let Some(&id) = self.weak.get(seen) {
                seen += 1;
                for key in self.weak_keys(id) {
                    if let Some(group) = of.get(&key) {
                        weak.insert(key, ());
                        if alive[*group as usize] {
                            self.obj(key);
                        }
                    }
                }
            }
            let hosts = std::mem::take(&mut self.hosts);
            wake.extend(hosts.iter().filter_map(|o| of.get(o)));
            if wake.is_empty() {
                if self.is_done() {
                    return alive;
                }
                continue;
            }
            while let Some(i) = wake.pop() {
                if std::mem::replace(&mut alive[i as usize], true) {
                    continue;
                }
                let group = &groups[i as usize];
                self.values(&group.values);
                wake.extend(&group.links);
                for (o, keep) in &group.members {
                    if *keep || weak.contains_key(o) || self.heap.is_special(*o) {
                        self.obj(*o);
                    }
                }
            }
        }
    }

    fn weak_keys(&self, id: ObjId) -> Vec<ObjId> {
        let keys = |m: &FastMap<u64, Value>| {
            let keys = m.keys().filter_map(|k| weak_key(*k).as_obj());
            keys.collect()
        };
        match &self.heap.obj(id).kind {
            Kind::WeakMap(m) | Kind::WeakSet(m) => keys(m),
            Kind::WeakRef(v) => v.as_obj().into_iter().collect(),
            Kind::Registry(r) => r.cells.iter().filter_map(|c| c.target.as_obj()).collect(),
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HostClass, Limits, NoHost, Runtime};

    static THING: HostClass = HostClass {
        drop: Some(|data, id| {
            if let Some(world) = data.downcast_mut::<World>() {
                world.objects[id as usize] = None;
            }
        }),
        ..HostClass::new("Thing")
    };

    /// Things with a number. Those with the same tens belong together.
    #[derive(Default)]
    struct World {
        objects: Vec<Option<ObjId>>,
        values: Vec<(usize, Value)>,
        alive: Vec<bool>,
    }

    fn world(vm: &mut Vm) -> &mut World {
        vm.data.downcast_mut().unwrap()
    }

    const KEEPER: Keeper = Keeper {
        groups: |data| {
            let world = data.downcast_mut::<World>().unwrap();
            let group = |n: usize| Group {
                always: n == 0,
                members: (world.objects.iter().enumerate())
                    .filter(|(i, _)| i / 10 == n)
                    .filter_map(|(_, o)| Some(((*o)?, false)))
                    .collect(),
                values: (world.values.iter())
                    .filter(|(at, _)| *at == n)
                    .map(|(_, v)| *v)
                    .collect(),
                links: if n == 3 { vec![4] } else { Vec::new() },
            };
            (0..5).map(group).collect()
        },
        done: |data, alive| data.downcast_mut::<World>().unwrap().alive = alive.to_vec(),
    };

    fn thing(vm: &mut Vm, a: &Args) -> Res<Value> {
        let n = vm.to_integer(vm.arg(a, 0))? as usize;
        if let Some(o) = world(vm).objects[n] {
            return Ok(Value::obj(o));
        }
        let proto = vm.class_proto(1);
        let o = vm.host_object(&THING, n as u64, proto);
        world(vm).objects[n] = Some(o);
        Ok(Value::obj(o))
    }

    static TABLE: &[Interface] = &[
        Interface::new("Base", None, &[method("base", 0, |_, _| Ok(Value::int(7)))]),
        Interface {
            statics: &[Member::Const("ONE", 1.0)],
            ..Interface::with(
                "Thing",
                Some(0),
                1,
                |vm, a| {
                    vm.proto_of_new(a, 1)?;
                    thing(vm, a)
                },
                &[
                    accessor_of(
                        "word",
                        |vm, a| {
                            let text = vm.extra(a);
                            Ok(vm.string(text))
                        },
                        |_, _| Ok(Value::UNDEFINED),
                        "extra",
                    ),
                    Member::LikeArray,
                ],
            )
        },
    ];

    fn runtime() -> Runtime {
        let mut r = Runtime::new(Limits::default(), Box::new(NoHost));
        r.add_classes(TABLE, 0);
        r.set_keeper(KEEPER);
        r.set_data(Box::new(World {
            objects: vec![None; 50],
            ..World::default()
        }));
        r.define_function("thing", 1, thing).unwrap();
        r
    }

    fn run(r: &mut Runtime, source: &str) -> String {
        let text = r.eval("t.js", source);
        let text = text.and_then(|v| r.enter(|vm| vm.to_text(v)));
        text.unwrap_or_else(|e| e.to_string())
    }

    #[test]
    fn classes_are_filled_when_used() {
        let mut r = runtime();
        for (source, want) in [
            ("base()", "7"),
            ("thing(1).word + thing(1).base()", "extra7"),
            (
                "thing(1) instanceof Thing && thing(1) instanceof Base",
                "true",
            ),
            ("Object.prototype.toString.call(thing(1))", "[object Thing]"),
            ("Thing.ONE + Thing.name + Thing.length", "1Thing1"),
            ("Object.getPrototypeOf(Thing) === Base", "true"),
            ("Thing.prototype.constructor === Thing", "true"),
            ("Thing.prototype[Symbol.iterator] === [].values", "true"),
            (
                "class A extends Thing { constructor() { super(2) } }; new A().word",
                "extra",
            ),
        ] {
            assert_eq!(run(&mut r, source), want, "{source}");
        }
        assert!(run(&mut r, "new Base").contains("Illegal constructor"));
        assert!(run(&mut r, "Thing(1)").contains("TypeError"));
        r.collect_garbage();
        assert_eq!(run(&mut r, "typeof Thing + base()"), "function7");
    }

    #[test]
    fn groups_live_together() {
        let mut r = runtime();
        let there = |r: &mut Runtime| -> Vec<usize> {
            r.collect_garbage();
            let world = r.data().downcast_mut::<World>().unwrap();
            let all = world.objects.iter().enumerate();
            all.filter_map(|(i, o)| o.map(|_| i)).collect()
        };
        // A plain object can be made again, one with a property cannot.
        run(&mut r, "thing(1); thing(2).x = 1; thing(11).x = 1; 0");
        assert_eq!(there(&mut r), [2]);
        run(&mut r, "var held = thing(10); thing(11).x = 5; 0");
        assert_eq!(there(&mut r), [2, 10, 11]);
        assert_eq!(run(&mut r, "thing(11).x"), "5");
        // Weak keys are remembered, even if the map turns up late.
        run(&mut r, "var map = new WeakMap([[thing(3), {a: 1}]]); 0");
        assert_eq!(there(&mut r), [2, 3, 10, 11]);
        assert_eq!(run(&mut r, "map.get(thing(3)).a"), "1");
        run(&mut r, "held = map = null; 0");
        assert_eq!(there(&mut r), [2]);
        // Values of a group can hold other groups, and links go one way.
        let v = r.eval("t.js", "[thing(30)]").unwrap();
        let world = r.data().downcast_mut::<World>().unwrap();
        world.values.push((0, v));
        assert_eq!(there(&mut r), [2, 30]);
        let world = r.data().downcast_mut::<World>().unwrap();
        assert_eq!(world.alive, [true, false, false, true, true]);
    }

    #[test]
    fn handlers_see_their_objects() {
        let mut r = runtime();
        let mut call = |body: &str| {
            let made = r.enter(|vm| {
                let o = vm.object();
                let v = vm.string("own");
                vm.put_name(o, "word", v)?;
                let f = vm.function_from("x.js", "event", body, &[Value::obj(o)])?;
                let v = vm.call(f, Value::int(3), &[Value::int(4)])?;
                vm.to_text(v)
            });
            made.unwrap_or_else(|e| e.to_string())
        };
        assert_eq!(call("return word + event + this // x"), "own43");
        assert!(call("}), (function(){").contains("SyntaxError"));
        assert!(call("return (").contains("SyntaxError"));
    }
}
