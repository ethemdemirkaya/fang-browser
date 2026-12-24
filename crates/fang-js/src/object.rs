//! Objects and their layouts.
//!
//! Objects that got the same properties in the same order share one `Shape`, so an object
//! itself holds only its values. A shape can also be used to remember where a property is.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::rc::Rc;

use crate::builtins::{collections, iterator, promise, proxy, regexp, typed};
use crate::code::FuncInfo;
use crate::generator::Coroutine;
use crate::value::*;
use crate::vm::NativeDef;

/// A fast hash for keys that are already small numbers.
#[derive(Default)]
pub(crate) struct Fx(u64);

impl Hasher for Fx {
    fn finish(&self) -> u64 {
        // The table looks at the top bits and the low bits.
        self.0 ^ self.0 >> 32
    }
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|&b| self.write_u64(b as u64));
    }
    fn write_u32(&mut self, n: u32) {
        self.write_u64(n as u64);
    }
    fn write_u8(&mut self, n: u8) {
        self.write_u64(n as u64);
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x517C_C1B7_2722_0A95);
    }
    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64);
    }
}

pub(crate) type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<Fx>>;

/// What is allowed with a property.
pub(crate) mod attr {
    pub const W: u8 = 1;
    pub const E: u8 = 2;
    pub const C: u8 = 4;
    /// The slot holds a pair of functions.
    pub const ACCESSOR: u8 = 8;
    /// A normal property.
    pub const ALL: u8 = W | E | C;
    /// Methods of built-in objects.
    pub const HIDDEN: u8 = W | C;
}

/// Where a property is: its slot and attributes.
#[derive(Clone, Copy)]
pub(crate) struct Place {
    pub slot: u32,
    pub attrs: u8,
}

pub(crate) enum Next {
    None,
    One(u32, u8, ShapeId),
    Many(Box<FastMap<(u32, u8), ShapeId>>),
}

/// The layout of an object that has many properties or lost one. Only one object uses it.
#[derive(Default)]
pub(crate) struct Dict {
    /// Key and attributes per slot. `GONE` marks a removed property.
    pub entries: Vec<(u32, u8)>,
    pub index: FastMap<u32, u32>,
}

pub(crate) const GONE: u32 = u32::MAX;

pub(crate) struct Shape {
    pub proto: ObjId,
    /// The layout without the last property.
    pub parent: ShapeId,
    pub key: u32,
    pub attrs: u8,
    /// Slots in use.
    pub count: u32,
    pub next: Next,
    /// Finds keys in long layouts. Handed on to the child when one is made.
    pub table: Option<Box<FastMap<u32, Place>>>,
    pub dict: Option<Box<Dict>>,
}

/// Properties whose names are array indexes.
pub(crate) enum Elems {
    /// Normal properties from 0 on. Holes are `EMPTY`.
    Dense(Vec<Value>),
    /// Few indexes far apart, or some with special attributes.
    Sparse(std::collections::BTreeMap<u32, (Value, u8)>),
}

pub(crate) mod flag {
    /// New properties are not allowed.
    pub const NO_NEW: u8 = 1;
    /// Some object has this one as its prototype. Layout changes must be announced.
    pub const IS_PROTO: u8 = 2;
    /// A function whose `name`, `length` and `prototype` were not made yet. Most functions
    /// are never asked for them.
    pub const LAZY: u8 = 4;
    /// The length of the array must not change.
    pub const FIXED_LENGTH: u8 = 8;
    /// `document.all` and nothing else.
    pub const HTMLDDA: u8 = 16;
    /// The elements cannot be written or removed.
    pub const FROZEN: u8 = 32;
    /// The elements cannot be removed.
    pub const SEALED: u8 = 64;
}

pub(crate) struct Object {
    pub shape: ShapeId,
    /// Only used by arrays.
    pub length: u32,
    pub flags: u8,
    pub slots: Box<[Value]>,
    pub elems: Option<Box<Elems>>,
    pub kind: Kind,
}

/// What makes an object special.
pub(crate) enum Kind {
    Ordinary,
    Array,
    Function {
        env: EnvId,
        info: Rc<FuncInfo>,
    },
    Native(&'static NativeDef),
    /// A native function that carries values.
    Closure(Box<NativeClosure>),
    Bound(Box<Bound>),
    Proxy(Box<proxy::ProxyData>),
    /// Variables that `eval` added to a function. Never seen by scripts.
    Vars,
    /// The two functions of an accessor property. Never seen by scripts.
    Accessor(Box<(Value, Value)>),
    Error(Box<[TraceEntry]>),
    /// `new Number(1)` and friends.
    Prim(Value),
    Arguments,
    /// `arguments` that follows the parameters: which variable each index stands for.
    Mapped(Box<(EnvId, Vec<Option<u32>>)>),
    Date(f64),
    RegExp(Box<regexp::RegExpData>),
    Map(Box<collections::Table>),
    Set(Box<collections::Table>),
    WeakMap(Box<FastMap<u64, Value>>),
    WeakSet(Box<FastMap<u64, Value>>),
    WeakRef(Value),
    Registry(Box<collections::Registry>),
    Promise(Box<promise::PromiseData>),
    Generator(Box<Coroutine>),
    Buffer(Box<typed::BufferData>),
    Typed(Box<typed::View>),
    DataView(Box<typed::View>),
    Iter(Box<iterator::Iter>),
    /// The exports of a module: index into the module list.
    Namespace(u32),
    /// A variable of another module.
    Binding(EnvId, u32),
    /// Fields that a class adds to new objects.
    /// The box keeps all objects small.
    #[allow(clippy::box_collection)]
    Fields(Box<Vec<Field>>),
    Host(Box<HostData>),
}

pub(crate) struct NativeClosure {
    pub def: NativeDef,
    pub name: StrId,
    pub data: Vec<Value>,
}

pub(crate) struct Bound {
    pub target: ObjId,
    pub this: Value,
    pub args: Vec<Value>,
}

pub(crate) struct Field {
    pub key: FieldKey,
    /// A function that gives the start value, the value itself, or `EMPTY`.
    pub init: Value,
    pub is_fn: bool,
}

pub(crate) enum FieldKey {
    Public(Key),
    Private(SymId),
    /// Methods and accessors with private names: the function pair or the function.
    PrivateMethod(SymId, Value, u8),
}

/// One line of a stack trace. Line numbers are worked out only when somebody asks.
#[derive(Clone)]
pub(crate) struct TraceEntry {
    pub info: Rc<FuncInfo>,
    pub pos: u32,
}

/// An object that stands for something of the host, such as a DOM node.
pub struct HostData {
    pub class: &'static HostClass,
    pub id: u64,
}

/// How objects of one host type behave. All functions are optional.
pub struct HostClass {
    pub name: &'static str,
    /// Called with the id when the object was collected.
    pub drop: Option<fn(&mut dyn std::any::Any, u64)>,
    /// Properties that the host works out, such as `list[0]` or `dataset.x`. Asked before
    /// the normal properties. `None` means the host does not have it.
    pub get: Option<HostGet>,
    /// Gives false if the host does not take the property.
    pub set: Option<HostSet>,
    pub delete: Option<HostDelete>,
    /// The names that `get` answers.
    pub keys: Option<fn(&mut crate::Vm, u64) -> Vec<Key>>,
}

pub type HostGet = fn(&mut crate::Vm, u64, Key) -> crate::Res<Option<Value>>;
pub type HostSet = fn(&mut crate::Vm, u64, Key, Value) -> crate::Res<bool>;
pub type HostDelete = fn(&mut crate::Vm, u64, Key) -> crate::Res<Option<bool>>;

impl HostClass {
    pub const fn new(name: &'static str) -> HostClass {
        HostClass {
            name,
            drop: None,
            get: None,
            set: None,
            delete: None,
            keys: None,
        }
    }
}

impl Object {
    pub fn new(shape: ShapeId, kind: Kind) -> Object {
        Object {
            shape,
            length: 0,
            flags: 0,
            slots: Box::default(),
            elems: None,
            kind,
        }
    }

    pub fn has(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }

    /// Bytes outside the object itself.
    pub fn extra(&self) -> usize {
        let elems = match self.elems.as_deref() {
            None => 0,
            Some(Elems::Dense(v)) => 40 + v.capacity() * 8,
            Some(Elems::Sparse(m)) => 40 + m.len() * 32,
        };
        let kind = match &self.kind {
            Kind::Closure(c) => 80 + c.data.capacity() * 8,
            Kind::Bound(b) => 48 + b.args.capacity() * 8,
            Kind::Map(t) | Kind::Set(t) => t.bytes(),
            Kind::WeakMap(m) | Kind::WeakSet(m) => 64 + m.capacity() * 17,
            Kind::Promise(_) => 80,
            Kind::Generator(c) => c.bytes(),
            Kind::Buffer(b) => 48 + b.bytes.capacity(),
            Kind::Typed(_) | Kind::DataView(_) | Kind::Iter(_) | Kind::Host(_) => 64,
            Kind::RegExp(_) | Kind::Accessor(_) | Kind::Proxy(_) => 32,
            Kind::Error(t) => t.len() * 16,
            Kind::Mapped(m) => 32 + m.1.capacity() * 8,
            Kind::Fields(f) => 24 + f.capacity() * 40,
            _ => 0,
        };
        let slots = if self.slots.is_empty() {
            0
        } else {
            16 + self.slots.len() * 8
        };
        elems + kind + slots
    }
}
