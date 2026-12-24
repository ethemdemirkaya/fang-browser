//! The objects and functions that every script finds.
//!
//! Each object is described by a static table and starts empty. It is filled when a script
//! looks into it for the first time, so a page pays only for what it uses.

pub(crate) mod array;
pub(crate) mod base64;
pub(crate) mod bigint;
pub(crate) mod collections;
pub(crate) mod date;
pub(crate) mod error;
pub(crate) mod function;
pub(crate) mod global;
pub(crate) mod helpers;
pub(crate) mod iterator;
pub(crate) mod json;
pub(crate) mod math;
pub(crate) mod number;
pub(crate) mod object;
pub(crate) mod promise;
pub(crate) mod proxy;
pub(crate) mod reflect;
pub(crate) mod regexp;
pub(crate) mod string;
pub(crate) mod symbol;
pub(crate) mod typed;
pub(crate) mod typed_array;

use crate::heap::{Heap, Marker};
use crate::object::*;
use crate::symbols::Symbols;
use crate::value::*;
use crate::vm::{NativeDef, NativeFn, Vm};

type ObjRef = fn(&Intrinsics) -> ObjId;
type SymRef = fn(&Symbols) -> SymId;

/// Name of a built-in property.
pub(crate) enum Name {
    Text(&'static str),
    Sym(SymRef),
}

/// One property of a built-in object.
pub(crate) enum Item {
    Method(NativeDef),
    /// A method with a symbol as its name, and its attributes.
    SymMethod(SymRef, NativeDef, u8),
    /// An accessor with a getter and maybe a setter.
    Get(Name, NativeDef, Option<NativeDef>),
    Num(&'static str, f64),
    Text(Name, &'static str, u8),
    /// Another built-in object.
    Obj(&'static str, ObjRef, u8),
    /// A value that the engine itself knows, too.
    Known(Name, fn(&Intrinsics) -> Value, u8),
    /// The same value as another property of this object.
    Alias(Name, &'static str),
    Sym(&'static str, SymRef),
    Undefined(&'static str),
    /// `Array.prototype[Symbol.unscopables]`
    Unscopables,
    /// The same function as in `Array.prototype`.
    OfArray(&'static str),
}

pub(crate) enum What {
    Plain,
    Array,
    Func(NativeDef),
    Prim(PrimKind),
}

pub(crate) enum PrimKind {
    Zero,
    False,
    EmptyText,
}

/// A built-in object.
pub(crate) struct Spec {
    pub what: What,
    pub proto: ObjRef,
    pub items: &'static [Item],
}

/// Attributes that nobody can change.
pub(crate) const FIXED: u8 = 0;

pub(crate) const fn def(name: &'static str, len: u8, f: NativeFn) -> NativeDef {
    NativeDef {
        name,
        len,
        ctor: false,
        f,
        extra: "",
    }
}

pub(crate) const fn ctor(name: &'static str, len: u8, f: NativeFn) -> NativeDef {
    NativeDef {
        name,
        len,
        ctor: true,
        f,
        extra: "",
    }
}

/// A method.
pub(crate) const fn m(name: &'static str, len: u8, f: NativeFn) -> Item {
    Item::Method(def(name, len, f))
}

pub(crate) const fn sym_m(sym: SymRef, name: &'static str, len: u8, f: NativeFn) -> Item {
    Item::SymMethod(sym, def(name, len, f), attr::HIDDEN)
}

/// A getter. `full` is the name of the function, such as `get size`.
pub(crate) const fn getter(name: &'static str, full: &'static str, f: NativeFn) -> Item {
    Item::Get(Name::Text(name), def(full, 0, f), None)
}

pub(crate) const fn tag(text: &'static str) -> Item {
    Item::Text(Name::Sym(|s| s.to_string_tag), text, attr::C)
}

/// `prototype` of a constructor.
pub(crate) const fn prototype(p: ObjRef) -> Item {
    Item::Obj("prototype", p, FIXED)
}

pub(crate) const fn constructor(c: ObjRef) -> Item {
    Item::Obj("constructor", c, attr::HIDDEN)
}

/// `get [Symbol.species]`
pub(crate) const SPECIES: Item = Item::Get(
    Name::Sym(|s| s.species),
    def("get [Symbol.species]", 0, |_, a| Ok(a.this)),
    None,
);

pub(crate) const fn class(def: NativeDef, items: &'static [Item]) -> Spec {
    Spec {
        what: What::Func(def),
        proto: |i| i.function_proto,
        items,
    }
}

pub(crate) const fn proto(items: &'static [Item]) -> Spec {
    Spec {
        what: What::Plain,
        proto: |i| i.object_proto,
        items,
    }
}

pub(crate) const fn child(parent: ObjRef, items: &'static [Item]) -> Spec {
    Spec {
        what: What::Plain,
        proto: parent,
        items,
    }
}

macro_rules! intrinsics {
    ($($name:ident: $spec:expr,)*) => {
        /// The built-in objects. Their ids follow each other in the order of `SPECS`.
        #[derive(Clone)]
        pub(crate) struct Intrinsics {
            $(pub $name: ObjId,)*
            pub thrower: Value,
            pub array_values: Value,
            pub function_has_instance: Value,
            pub eval: Value,
            pub array_iter_next: Value,
            pub map_iter_next: Value,
            pub set_iter_next: Value,
            pub generator_next: Value,
            pub regexp_exec: Value,
            pub promise_then: Value,
            pub parse_float: Value,
            pub parse_int: Value,
            pub typed_values: Value,
        }

        static SPECS: &[Spec] = &[$($spec,)*];

        impl Intrinsics {
            fn new(first: u32) -> Intrinsics {
                let mut id = first;
                $(let $name = ObjId(id); id += 1;)*
                debug_assert_eq!((id - first) as usize, SPECS.len());
                let u = Value::UNDEFINED;
                Intrinsics {
                    $($name,)*
                    thrower: u, array_values: u, function_has_instance: u, eval: u, array_iter_next: u,
                    map_iter_next: u, set_iter_next: u, generator_next: u, regexp_exec: u, promise_then: u, parse_float: u, parse_int: u, typed_values: u,
                }
            }
        }
    };
}

intrinsics! {
    object_proto: Spec { what: What::Plain, proto: |_| ObjId::NONE, items: object::PROTO },
    function_proto: Spec { what: What::Func(def("", 0, |_, _| Ok(Value::UNDEFINED))), proto: |i| i.object_proto, items: function::PROTO },
    global: proto(global::ITEMS),
    object_ctor: class(object::CTOR, object::STATICS),
    function_ctor: class(function::CTOR, &[prototype(|i| i.function_proto)]),
    array_ctor: class(array::CTOR, array::STATICS),
    array_proto: Spec { what: What::Array, proto: |i| i.object_proto, items: array::PROTO },
    string_ctor: class(string::CTOR, string::STATICS),
    string_proto: Spec { what: What::Prim(PrimKind::EmptyText), proto: |i| i.object_proto, items: string::PROTO },
    number_ctor: class(number::CTOR, number::STATICS),
    number_proto: Spec { what: What::Prim(PrimKind::Zero), proto: |i| i.object_proto, items: number::PROTO },
    boolean_ctor: class(number::BOOLEAN, &[prototype(|i| i.boolean_proto)]),
    boolean_proto: Spec { what: What::Prim(PrimKind::False), proto: |i| i.object_proto, items: number::BOOLEAN_PROTO },
    symbol_ctor: class(symbol::CTOR, symbol::STATICS),
    symbol_proto: proto(symbol::PROTO),
    bigint_ctor: class(bigint::CTOR, bigint::STATICS),
    bigint_proto: proto(bigint::PROTO),
    math: proto(math::ITEMS),
    json: proto(json::ITEMS),
    reflect: proto(reflect::ITEMS),
    date_ctor: class(date::CTOR, date::STATICS),
    date_proto: proto(date::PROTO),
    regexp_ctor: class(regexp::CTOR, regexp::STATICS),
    regexp_proto: proto(regexp::PROTO),
    regexp_iter_proto: child(|i| i.iterator_proto, regexp::ITER_PROTO),
    error_ctor: class(error::CTOR, error::STATICS),
    error_proto: proto(error::PROTO),
    type_error_ctor: error::sub(error::TYPE, &[prototype(|i| i.type_error_proto)]),
    type_error_proto: child(|i| i.error_proto, error::TYPE_PROTO),
    range_error_ctor: error::sub(error::RANGE, &[prototype(|i| i.range_error_proto)]),
    range_error_proto: child(|i| i.error_proto, error::RANGE_PROTO),
    reference_error_ctor: error::sub(error::REFERENCE, &[prototype(|i| i.reference_error_proto)]),
    reference_error_proto: child(|i| i.error_proto, error::REFERENCE_PROTO),
    syntax_error_ctor: error::sub(error::SYNTAX, &[prototype(|i| i.syntax_error_proto)]),
    syntax_error_proto: child(|i| i.error_proto, error::SYNTAX_PROTO),
    eval_error_ctor: error::sub(error::EVAL, &[prototype(|i| i.eval_error_proto)]),
    eval_error_proto: child(|i| i.error_proto, error::EVAL_PROTO),
    uri_error_ctor: error::sub(error::URI, &[prototype(|i| i.uri_error_proto)]),
    uri_error_proto: child(|i| i.error_proto, error::URI_PROTO),
    aggregate_error_ctor: error::sub(error::AGGREGATE, &[prototype(|i| i.aggregate_error_proto)]),
    aggregate_error_proto: child(|i| i.error_proto, error::AGGREGATE_PROTO),
    iterator_ctor: class(helpers::CTOR, helpers::STATICS),
    iterator_proto: proto(helpers::PROTO),
    async_iterator_proto: proto(iterator::ASYNC_PROTO),
    array_iter_proto: child(|i| i.iterator_proto, iterator::ARRAY_ITER),
    map_iter_proto: child(|i| i.iterator_proto, iterator::MAP_ITER),
    set_iter_proto: child(|i| i.iterator_proto, iterator::SET_ITER),
    string_iter_proto: child(|i| i.iterator_proto, iterator::STRING_ITER),
    from_sync_proto: child(|i| i.async_iterator_proto, iterator::FROM_SYNC),
    helper_proto: child(|i| i.iterator_proto, helpers::HELPER_PROTO),
    wrap_proto: child(|i| i.iterator_proto, helpers::WRAP_PROTO),
    generator_function: Spec { what: What::Func(function::GENERATOR), proto: |i| i.function_ctor, items: &[prototype(|i| i.generator_function_proto)] },
    generator_function_proto: child(|i| i.function_proto, iterator::GENERATOR_FUNCTION_PROTO),
    generator_proto: child(|i| i.iterator_proto, iterator::GENERATOR_PROTO),
    async_function: Spec { what: What::Func(function::ASYNC), proto: |i| i.function_ctor, items: &[prototype(|i| i.async_function_proto)] },
    async_function_proto: child(|i| i.function_proto, iterator::ASYNC_FUNCTION_PROTO),
    async_generator_function: Spec { what: What::Func(function::ASYNC_GENERATOR), proto: |i| i.function_ctor, items: &[prototype(|i| i.async_generator_function_proto)] },
    async_generator_function_proto: child(|i| i.function_proto, iterator::ASYNC_GENERATOR_FUNCTION_PROTO),
    async_generator_proto: child(|i| i.async_iterator_proto, iterator::ASYNC_GENERATOR_PROTO),
    map_ctor: class(collections::MAP, collections::MAP_STATICS),
    map_proto: proto(collections::MAP_PROTO),
    set_ctor: class(collections::SET, &[prototype(|i| i.set_proto), SPECIES]),
    set_proto: proto(collections::SET_PROTO),
    weak_map_ctor: class(collections::WEAK_MAP, &[prototype(|i| i.weak_map_proto)]),
    weak_map_proto: proto(collections::WEAK_MAP_PROTO),
    weak_set_ctor: class(collections::WEAK_SET, &[prototype(|i| i.weak_set_proto)]),
    weak_set_proto: proto(collections::WEAK_SET_PROTO),
    weak_ref_ctor: class(collections::WEAK_REF, &[prototype(|i| i.weak_ref_proto)]),
    weak_ref_proto: proto(collections::WEAK_REF_PROTO),
    registry_ctor: class(collections::REGISTRY, &[prototype(|i| i.registry_proto)]),
    registry_proto: proto(collections::REGISTRY_PROTO),
    promise_ctor: class(promise::CTOR, promise::STATICS),
    promise_proto: proto(promise::PROTO),
    proxy_ctor: class(proxy::CTOR, proxy::STATICS),
    buffer_ctor: class(typed::BUFFER, typed::BUFFER_STATICS),
    buffer_proto: proto(typed::BUFFER_PROTO),
    view_ctor: class(typed::VIEW, &[prototype(|i| i.view_proto)]),
    view_proto: proto(typed::VIEW_PROTO),
    typed_ctor: class(typed_array::BASE, typed_array::BASE_STATICS),
    typed_proto: proto(typed_array::BASE_PROTO),
    int8_ctor: typed_array::ctor_of(0),
    int8_proto: typed_array::proto_of(0),
    uint8_ctor: typed_array::ctor_of(1),
    uint8_proto: typed_array::proto_of(1),
    clamped_ctor: typed_array::ctor_of(2),
    clamped_proto: typed_array::proto_of(2),
    int16_ctor: typed_array::ctor_of(3),
    int16_proto: typed_array::proto_of(3),
    uint16_ctor: typed_array::ctor_of(4),
    uint16_proto: typed_array::proto_of(4),
    int32_ctor: typed_array::ctor_of(5),
    int32_proto: typed_array::proto_of(5),
    uint32_ctor: typed_array::ctor_of(6),
    uint32_proto: typed_array::proto_of(6),
    float16_ctor: typed_array::ctor_of(7),
    float16_proto: typed_array::proto_of(7),
    float32_ctor: typed_array::ctor_of(8),
    float32_proto: typed_array::proto_of(8),
    float64_ctor: typed_array::ctor_of(9),
    float64_proto: typed_array::proto_of(9),
    big_int64_ctor: typed_array::ctor_of(10),
    big_int64_proto: typed_array::proto_of(10),
    big_uint64_ctor: typed_array::ctor_of(11),
    big_uint64_proto: typed_array::proto_of(11),
}

impl Intrinsics {
    pub fn trace(&self, m: &mut Marker) {
        for i in 0..SPECS.len() as u32 {
            m.obj(ObjId(self.object_proto.0 + i));
        }
        m.values(&[
            self.thrower,
            self.array_values,
            self.function_has_instance,
            self.eval,
            self.array_iter_next,
            self.map_iter_next,
            self.set_iter_next,
            self.generator_next,
            self.regexp_exec,
            self.promise_then,
            self.parse_float,
            self.parse_int,
            self.typed_values,
        ]);
    }

    /// Makes all built-in objects, still empty. The heap must be new.
    pub fn create(heap: &mut Heap) -> Intrinsics {
        let first = heap.add_obj(Object::new(ShapeId::NONE, Kind::Ordinary));
        for _ in 1..SPECS.len() {
            heap.add_obj(Object::new(ShapeId::NONE, Kind::Ordinary));
        }
        let mut i = Intrinsics::new(first.0);
        for (n, s) in SPECS.iter().enumerate() {
            let id = ObjId(first.0 + n as u32);
            let shape = heap.root_shape((s.proto)(&i));
            let kind = match &s.what {
                What::Plain => Kind::Ordinary,
                What::Array => Kind::Array,
                What::Func(d) => Kind::Native(d),
                What::Prim(p) => Kind::Prim(match p {
                    PrimKind::Zero => Value::int(0),
                    PrimKind::False => Value::FALSE,
                    PrimKind::EmptyText => Value::str(heap.empty),
                }),
            };
            let o = heap.obj_mut(id);
            o.shape = shape;
            o.kind = kind;
            // Places in these objects can be remembered even though each has its own layout.
            o.flags = flag::LAZY | flag::IS_PROTO;
        }
        let mut func = |d: &'static NativeDef| {
            let shape = heap.root_shape(i.function_proto);
            let mut o = Object::new(shape, Kind::Native(d));
            o.flags = flag::LAZY;
            Value::obj(heap.add_obj(o))
        };
        i.array_values = func(&array::VALUES);
        i.function_has_instance = func(&function::HAS_INSTANCE);
        i.eval = func(&global::EVAL);
        i.array_iter_next = func(&iterator::ARRAY_NEXT);
        i.map_iter_next = func(&iterator::MAP_NEXT);
        i.set_iter_next = func(&iterator::SET_NEXT);
        i.generator_next = func(&iterator::GENERATOR_NEXT);
        i.regexp_exec = func(&regexp::EXEC);
        i.promise_then = func(&promise::THEN);
        i.parse_float = func(&global::PARSE_FLOAT);
        i.parse_int = func(&global::PARSE_INT);
        i.typed_values = func(&typed_array::VALUES);
        let thrower = func(&function::THROWER);
        if let Some(o) = thrower.as_obj() {
            heap.obj_mut(o).flags |= flag::NO_NEW;
        }
        let shape = heap.root_shape(ObjId::NONE);
        let pair = Object::new(shape, Kind::Accessor(Box::new((thrower, thrower))));
        i.thrower = Value::obj(heap.add_obj(pair));
        i
    }
}

/// Fills a built-in object. Does nothing for others.
pub(crate) fn fill(vm: &mut Vm, id: ObjId) {
    let n = id.0.wrapping_sub(vm.intr.object_proto.0) as usize;
    let Some(spec) = SPECS.get(n) else {
        return crate::bind::fill(vm, id);
    };
    let parent = vm.heap.proto(id);
    if spec.items.len() > 4 {
        // Nobody else will have this layout.
        vm.heap.to_dict(id, parent);
    }
    for item in spec.items {
        add_item(vm, id, item);
    }
}

fn key(vm: &mut Vm, n: &Name) -> Key {
    match n {
        Name::Text(t) => Key::Str(vm.heap.intern(t)),
        Name::Sym(s) => Key::Sym(s(&vm.syms)),
    }
}

fn add_item(vm: &mut Vm, id: ObjId, item: &'static Item) {
    let (key, value, attrs) = match item {
        Item::Method(d) => {
            let f = vm.native(d);
            (
                Key::Str(vm.heap.intern(d.name)),
                Value::obj(f),
                attr::HIDDEN,
            )
        }
        Item::SymMethod(s, d, attrs) => (Key::Sym(s(&vm.syms)), Value::obj(vm.native(d)), *attrs),
        Item::Get(n, get, set) => {
            let get = Value::obj(vm.native(get));
            let set = set
                .as_ref()
                .map_or(Value::UNDEFINED, |d| Value::obj(vm.native(d)));
            let pair = vm.make_accessor(get, set);
            (key(vm, n), pair, attr::C | attr::ACCESSOR)
        }
        Item::Num(n, v) => (Key::Str(vm.heap.intern(n)), Value::num(*v), FIXED),
        Item::Text(n, t, attrs) => (key(vm, n), Value::str(vm.heap.intern(t)), *attrs),
        Item::Obj(n, o, attrs) => (Key::Str(vm.heap.intern(n)), Value::obj(o(&vm.intr)), *attrs),
        Item::Known(n, v, attrs) => (key(vm, n), v(&vm.intr), *attrs),
        Item::Alias(n, from) => {
            let from = Key::Str(vm.heap.intern(from));
            let v = vm
                .own_stored(id, from)
                .map_or(Value::UNDEFINED, |o| o.value);
            (key(vm, n), v, attr::HIDDEN)
        }
        Item::Sym(n, s) => (Key::Str(vm.heap.intern(n)), Value::sym(s(&vm.syms)), FIXED),
        Item::Undefined(n) => (Key::Str(vm.heap.intern(n)), Value::UNDEFINED, FIXED),
        Item::OfArray(n) => {
            let k = Key::Str(vm.heap.intern(n));
            let from = vm.intr.array_proto;
            let v = vm
                .own_plain(from, k)
                .ok()
                .flatten()
                .map_or(Value::UNDEFINED, |o| o.value);
            (k, v, attr::HIDDEN)
        }
        Item::Unscopables => {
            let o = vm.object_of(ObjId::NONE, Kind::Ordinary);
            for n in array::UNSCOPABLES {
                let k = Key::Str(vm.heap.intern(n));
                vm.heap.add_prop(o, k, Value::TRUE, attr::ALL);
            }
            (Key::Sym(vm.syms.unscopables), Value::obj(o), attr::C)
        }
    };
    vm.heap.add_prop(id, key, value, attrs);
}
