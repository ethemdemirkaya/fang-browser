//! `Object`

use super::*;
use crate::props::{Desc, Own};
use crate::vm::{Args, Res};

pub(crate) const CTOR: NativeDef = ctor("Object", 1, construct);

pub(crate) const STATICS: &[Item] = &[
    prototype(|i| i.object_proto),
    m("assign", 2, assign),
    m("create", 2, create),
    m("defineProperties", 2, define_properties),
    m("defineProperty", 3, define_property),
    m("entries", 1, |vm, a| list(vm, a, 2)),
    m("freeze", 1, |vm, a| seal(vm, a, true)),
    m("fromEntries", 1, from_entries),
    m("getOwnPropertyDescriptor", 2, get_own_property_descriptor),
    m("getOwnPropertyDescriptors", 1, get_own_property_descriptors),
    m("getOwnPropertyNames", 1, |vm, a| own_names(vm, a, false)),
    m("getOwnPropertySymbols", 1, |vm, a| own_names(vm, a, true)),
    m("getPrototypeOf", 1, get_prototype_of),
    m("groupBy", 2, group_by),
    m("hasOwn", 2, has_own),
    m("is", 2, |vm, a| {
        let (x, y) = (vm.arg(a, 0), vm.arg(a, 1));
        Ok(Value::bool(vm.same_value(x, y)))
    }),
    m("isExtensible", 1, |vm, a| match vm.arg(a, 0).as_obj() {
        Some(o) => vm.is_extensible(o).map(Value::bool),
        None => Ok(Value::FALSE),
    }),
    m("isFrozen", 1, |vm, a| is_sealed(vm, a, true)),
    m("isSealed", 1, |vm, a| is_sealed(vm, a, false)),
    m("keys", 1, |vm, a| list(vm, a, 0)),
    m("preventExtensions", 1, |vm, a| {
        let v = vm.arg(a, 0);
        if let Some(o) = v.as_obj()
            && !vm.prevent_extensions(o)?
        {
            return vm.type_error("cannot prevent extensions");
        }
        Ok(v)
    }),
    m("seal", 1, |vm, a| seal(vm, a, false)),
    m("setPrototypeOf", 2, set_prototype_of),
    m("values", 1, |vm, a| list(vm, a, 1)),
];

pub(crate) const PROTO: &[Item] = &[
    constructor(|i| i.object_ctor),
    m("__defineGetter__", 2, |vm, a| define_old(vm, a, true)),
    m("__defineSetter__", 2, |vm, a| define_old(vm, a, false)),
    m("hasOwnProperty", 1, |vm, a| {
        let k = vm.arg(a, 0);
        let k = vm.to_key(k)?;
        let o = vm.to_object(a.this)?;
        vm.has_own(o, k).map(Value::bool)
    }),
    m("__lookupGetter__", 1, |vm, a| lookup_old(vm, a, true)),
    m("__lookupSetter__", 1, |vm, a| lookup_old(vm, a, false)),
    m("isPrototypeOf", 1, |vm, a| {
        let Some(mut o) = vm.arg(a, 0).as_obj() else {
            return Ok(Value::FALSE);
        };
        let this = vm.to_object(a.this)?;
        loop {
            o = vm.proto_of(o)?;
            if o.is_none() {
                return Ok(Value::FALSE);
            }
            if o == this {
                return Ok(Value::TRUE);
            }
            vm.tick(1)?;
        }
    }),
    m("propertyIsEnumerable", 1, |vm, a| {
        let k = vm.arg(a, 0);
        let k = vm.to_key(k)?;
        let o = vm.to_object(a.this)?;
        Ok(Value::bool(
            vm.get_own(o, k)?.is_some_and(|p| p.attrs & attr::E != 0),
        ))
    }),
    m("toString", 0, to_string),
    m("valueOf", 0, |vm, a| vm.to_object(a.this).map(Value::obj)),
    m("toLocaleString", 0, |vm, a| {
        let key = Key::Str(vm.names.to_string);
        vm.invoke_method(a.this, key, &[])
    }),
    Item::Get(
        Name::Text("__proto__"),
        def("get __proto__", 0, |vm, a| {
            let o = vm.to_object(a.this)?;
            let p = vm.proto_of(o)?;
            Ok(proto_value(p))
        }),
        Some(def("set __proto__", 1, |vm, a| {
            if a.this.is_nullish() {
                return vm.type_error("this is null or undefined");
            }
            let p = vm.arg(a, 0);
            if let (Some(o), true) = (a.this.as_obj(), p.is_obj() || p.is_null())
                && !vm.set_proto_of(o, p.as_obj().unwrap_or(ObjId::NONE))?
            {
                return vm.type_error("cannot change the prototype");
            }
            Ok(Value::UNDEFINED)
        })),
    ),
];

pub(crate) fn proto_value(p: ObjId) -> Value {
    if p.is_none() {
        Value::NULL
    } else {
        Value::obj(p)
    }
}

fn construct(vm: &mut Vm, a: &Args) -> Res<Value> {
    if !a.new_target.is_undefined() && a.new_target != Value::obj(a.callee) {
        let p = vm.proto_for(a.new_target, |i| i.object_proto)?;
        return Ok(Value::obj(vm.object_of(p, Kind::Ordinary)));
    }
    let v = vm.arg(a, 0);
    if v.is_nullish() {
        return Ok(Value::obj(vm.object()));
    }
    vm.to_object(v).map(Value::obj)
}

fn assign(vm: &mut Vm, a: &Args) -> Res<Value> {
    let to = vm.arg(a, 0);
    let to = vm.to_object(to)?;
    for i in 1..a.len {
        let from = vm.arg(a, i);
        if from.is_nullish() {
            continue;
        }
        let from = vm.to_object(from)?;
        for k in vm.own_keys(from)? {
            vm.tick(1)?;
            if vm.get_own(from, k)?.is_some_and(|p| p.attrs & attr::E != 0) {
                let v = vm.get(from, k)?;
                vm.put(to, k, v)?;
            }
        }
    }
    Ok(Value::obj(to))
}

fn create(vm: &mut Vm, a: &Args) -> Res<Value> {
    let p = vm.arg(a, 0);
    if !p.is_obj() && !p.is_null() {
        return vm.type_error("the prototype must be an object or null");
    }
    let o = vm.object_of(p.as_obj().unwrap_or(ObjId::NONE), Kind::Ordinary);
    let props = vm.arg(a, 1);
    if !props.is_undefined() {
        define_all(vm, o, props)?;
    }
    Ok(Value::obj(o))
}

/// `ToPropertyDescriptor`
pub(crate) fn to_desc(vm: &mut Vm, v: Value) -> Res<Desc> {
    let Some(o) = v.as_obj() else {
        return vm.type_error("a property description must be an object");
    };
    let mut d = Desc::default();
    let n = vm.names;
    for (name, bit) in [(n.enumerable, attr::E), (n.configurable, attr::C)] {
        if vm.has(o, Key::Str(name))? {
            let v = vm.get(o, Key::Str(name))?;
            d.mask |= bit;
            if vm.to_bool(v) {
                d.attrs |= bit;
            }
        }
    }
    if vm.has(o, Key::Str(n.value))? {
        d.value = Some(vm.get(o, Key::Str(n.value))?);
    }
    if vm.has(o, Key::Str(n.writable))? {
        let v = vm.get(o, Key::Str(n.writable))?;
        d.mask |= attr::W;
        if vm.to_bool(v) {
            d.attrs |= attr::W;
        }
    }
    for (name, is_get) in [(n.get, true), (n.set, false)] {
        if vm.has(o, Key::Str(name))? {
            let f = vm.get(o, Key::Str(name))?;
            if !f.is_undefined() && !vm.is_callable(f) {
                return vm.type_error("a getter or setter must be a function");
            }
            if is_get {
                d.get = Some(f);
            } else {
                d.set = Some(f);
            }
        }
    }
    if d.is_accessor() && d.is_data() {
        return vm.type_error("a property cannot have both a value and a getter or setter");
    }
    Ok(d)
}

/// `FromPropertyDescriptor`
pub(crate) fn from_own(vm: &mut Vm, own: Own) -> Value {
    let o = vm.object();
    let n = vm.names;
    if own.attrs & attr::ACCESSOR != 0 {
        let (get, set) = vm.accessor(own.value);
        vm.heap.add_prop(o, Key::Str(n.get), get, attr::ALL);
        vm.heap.add_prop(o, Key::Str(n.set), set, attr::ALL);
    } else {
        vm.heap.add_prop(o, Key::Str(n.value), own.value, attr::ALL);
        vm.heap.add_prop(
            o,
            Key::Str(n.writable),
            Value::bool(own.attrs & attr::W != 0),
            attr::ALL,
        );
    }
    vm.heap.add_prop(
        o,
        Key::Str(n.enumerable),
        Value::bool(own.attrs & attr::E != 0),
        attr::ALL,
    );
    vm.heap.add_prop(
        o,
        Key::Str(n.configurable),
        Value::bool(own.attrs & attr::C != 0),
        attr::ALL,
    );
    Value::obj(o)
}

fn define_all(vm: &mut Vm, o: ObjId, props: Value) -> Res<()> {
    let props = vm.to_object(props)?;
    let mut all = Vec::new();
    for k in vm.own_keys(props)? {
        if vm
            .get_own(props, k)?
            .is_some_and(|p| p.attrs & attr::E != 0)
        {
            let v = vm.get(props, k)?;
            all.push((k, to_desc(vm, v)?));
        }
    }
    for (k, d) in all {
        vm.define(o, k, d)?;
    }
    Ok(())
}

fn define_properties(vm: &mut Vm, a: &Args) -> Res<Value> {
    let Some(o) = vm.arg(a, 0).as_obj() else {
        return vm.type_error("Object.defineProperties needs an object");
    };
    let props = vm.arg(a, 1);
    define_all(vm, o, props)?;
    Ok(Value::obj(o))
}

fn define_property(vm: &mut Vm, a: &Args) -> Res<Value> {
    let Some(o) = vm.arg(a, 0).as_obj() else {
        return vm.type_error("Object.defineProperty needs an object");
    };
    let k = vm.arg(a, 1);
    let k = vm.to_key(k)?;
    let d = vm.arg(a, 2);
    let d = to_desc(vm, d)?;
    vm.define(o, k, d)?;
    Ok(Value::obj(o))
}

/// Keys, values or both. `what` is 0, 1 or 2.
fn list(vm: &mut Vm, a: &Args, what: u8) -> Res<Value> {
    let v = vm.arg(a, 0);
    let o = vm.to_object(v)?;
    let mut out = Vec::new();
    if what == 0 {
        for k in vm.listed_keys(o)? {
            out.push(vm.key_value(k));
        }
        return Ok(Value::obj(vm.array(out)));
    }
    for k in vm.own_keys(o)? {
        vm.tick(1)?;
        if matches!(k, Key::Sym(_)) || !vm.get_own(o, k)?.is_some_and(|p| p.attrs & attr::E != 0) {
            continue;
        }
        let v = vm.get(o, k)?;
        out.push(if what == 1 {
            v
        } else {
            let k = vm.key_value(k);
            Value::obj(vm.array(vec![k, v]))
        });
    }
    Ok(Value::obj(vm.array(out)))
}

fn seal(vm: &mut Vm, a: &Args, frozen: bool) -> Res<Value> {
    let v = vm.arg(a, 0);
    if let Some(o) = v.as_obj()
        && !vm.seal(o, frozen)?
    {
        return vm.type_error("the object cannot be frozen");
    }
    Ok(v)
}

fn is_sealed(vm: &mut Vm, a: &Args, frozen: bool) -> Res<Value> {
    let Some(o) = vm.arg(a, 0).as_obj() else {
        return Ok(Value::TRUE);
    };
    if vm.is_extensible(o)? {
        return Ok(Value::FALSE);
    }
    for k in vm.own_keys(o)? {
        if let Some(p) = vm.get_own(o, k)?
            && (p.attrs & attr::C != 0
                || frozen && p.attrs & attr::ACCESSOR == 0 && p.attrs & attr::W != 0)
        {
            return Ok(Value::FALSE);
        }
    }
    Ok(Value::TRUE)
}

fn from_entries(vm: &mut Vm, a: &Args) -> Res<Value> {
    let v = vm.arg(a, 0);
    if v.is_nullish() {
        return vm.type_error("Object.fromEntries needs something to go through");
    }
    let o = vm.object();
    vm.for_each_of(v, |vm, e| {
        let Some(e) = e.as_obj() else {
            return vm.type_error("an entry is not an object");
        };
        let k = vm.get(e, Key::Index(0))?;
        let v = vm.get(e, Key::Index(1))?;
        let k = vm.to_key(k)?;
        vm.create(o, k, v)
    })?;
    Ok(Value::obj(o))
}

fn get_own_property_descriptor(vm: &mut Vm, a: &Args) -> Res<Value> {
    let v = vm.arg(a, 0);
    let o = vm.to_object(v)?;
    let k = vm.arg(a, 1);
    let k = vm.to_key(k)?;
    match vm.get_own(o, k)? {
        Some(own) => Ok(from_own(vm, own)),
        None => Ok(Value::UNDEFINED),
    }
}

fn get_own_property_descriptors(vm: &mut Vm, a: &Args) -> Res<Value> {
    let v = vm.arg(a, 0);
    let o = vm.to_object(v)?;
    let out = vm.object();
    for k in vm.own_keys(o)? {
        if let Some(own) = vm.get_own(o, k)? {
            let d = from_own(vm, own);
            vm.create(out, k, d)?;
        }
    }
    Ok(Value::obj(out))
}

fn own_names(vm: &mut Vm, a: &Args, symbols: bool) -> Res<Value> {
    let v = vm.arg(a, 0);
    let o = vm.to_object(v)?;
    let mut out = Vec::new();
    for k in vm.own_keys(o)? {
        if matches!(k, Key::Sym(_)) == symbols {
            out.push(vm.key_value(k));
        }
    }
    Ok(Value::obj(vm.array(out)))
}

fn get_prototype_of(vm: &mut Vm, a: &Args) -> Res<Value> {
    let v = vm.arg(a, 0);
    let o = vm.to_object(v)?;
    vm.proto_of(o).map(proto_value)
}

fn set_prototype_of(vm: &mut Vm, a: &Args) -> Res<Value> {
    let (v, p) = (vm.arg(a, 0), vm.arg(a, 1));
    if v.is_nullish() {
        return vm.type_error("Object.setPrototypeOf needs an object");
    }
    if !p.is_obj() && !p.is_null() {
        return vm.type_error("the prototype must be an object or null");
    }
    if let Some(o) = v.as_obj()
        && !vm.set_proto_of(o, p.as_obj().unwrap_or(ObjId::NONE))?
    {
        return vm.type_error("cannot change the prototype");
    }
    Ok(v)
}

/// Groups of `Object.groupBy` and `Map.groupBy` in the order they were found.
pub(crate) fn groups(vm: &mut Vm, a: &Args, keys: bool) -> Res<Vec<(Value, ObjId)>> {
    let (v, f) = (vm.arg(a, 0), vm.arg(a, 1));
    if v.is_nullish() {
        return vm.type_error("groupBy needs something to go through");
    }
    if !vm.is_callable(f) {
        return vm.type_error("the second argument of groupBy is not a function");
    }
    let index = vm.object_of(ObjId::NONE, Kind::Map(Box::default()));
    let mut i = 0.0;
    vm.for_each_of(v, |vm, v| {
        let mut k = vm.call(f, Value::UNDEFINED, &[v, Value::num(i)])?;
        i += 1.0;
        if keys {
            let key = vm.to_key(k)?;
            k = vm.key_value(key);
        }
        let list = match collections::map_get(vm, index, k).as_obj() {
            Some(l) => l,
            None => {
                let l = vm.array(Vec::new());
                collections::map_set(vm, index, k, Value::obj(l));
                l
            }
        };
        vm.push_elem(Value::obj(list), v);
        Ok(())
    })?;
    Ok(collections::entries(vm, index)
        .into_iter()
        .filter_map(|(k, v)| Some((k, v.as_obj()?)))
        .collect())
}

fn group_by(vm: &mut Vm, a: &Args) -> Res<Value> {
    let all = groups(vm, a, true)?;
    let o = vm.object_of(ObjId::NONE, Kind::Ordinary);
    for (k, v) in all {
        let k = vm.to_key(k)?;
        vm.create(o, k, Value::obj(v))?;
    }
    Ok(Value::obj(o))
}

fn has_own(vm: &mut Vm, a: &Args) -> Res<Value> {
    let v = vm.arg(a, 0);
    let o = vm.to_object(v)?;
    let k = vm.arg(a, 1);
    let k = vm.to_key(k)?;
    vm.has_own(o, k).map(Value::bool)
}

fn define_old(vm: &mut Vm, a: &Args, is_get: bool) -> Res<Value> {
    let o = vm.to_object(a.this)?;
    let f = vm.arg(a, 1);
    if !vm.is_callable(f) {
        return vm.type_error("a getter or setter must be a function");
    }
    let k = vm.arg(a, 0);
    let k = vm.to_key(k)?;
    let mut d = Desc {
        mask: attr::E | attr::C,
        attrs: attr::E | attr::C,
        ..Desc::default()
    };
    if is_get {
        d.get = Some(f);
    } else {
        d.set = Some(f);
    }
    vm.define(o, k, d)?;
    Ok(Value::UNDEFINED)
}

fn lookup_old(vm: &mut Vm, a: &Args, is_get: bool) -> Res<Value> {
    let mut o = vm.to_object(a.this)?;
    let k = vm.arg(a, 0);
    let k = vm.to_key(k)?;
    while !o.is_none() {
        if let Some(own) = vm.get_own(o, k)? {
            if own.attrs & attr::ACCESSOR == 0 {
                return Ok(Value::UNDEFINED);
            }
            let (get, set) = vm.accessor(own.value);
            return Ok(if is_get { get } else { set });
        }
        o = vm.proto_of(o)?;
    }
    Ok(Value::UNDEFINED)
}

/// `IsArray`
pub(crate) fn is_array(vm: &mut Vm, v: Value) -> Res<bool> {
    let Some(mut o) = v.as_obj() else {
        return Ok(false);
    };
    loop {
        match &vm.heap.obj(o).kind {
            Kind::Array => return Ok(true),
            Kind::Proxy(p) => {
                if p.handler.is_none() {
                    return vm.type_error("the proxy was revoked");
                }
                o = p.target;
            }
            _ => return Ok(false),
        }
    }
}

pub(crate) fn to_string(vm: &mut Vm, a: &Args) -> Res<Value> {
    if a.this.is_nullish() {
        return Ok(vm.string(if a.this.is_null() {
            "[object Null]"
        } else {
            "[object Undefined]"
        }));
    }
    let o = vm.to_object(a.this)?;
    let name = if is_array(vm, Value::obj(o))? {
        "Array"
    } else {
        match &vm.heap.obj(o).kind {
            Kind::Arguments | Kind::Mapped(_) => "Arguments",
            Kind::Error(_) => "Error",
            Kind::Date(_) => "Date",
            Kind::RegExp(_) => "RegExp",
            Kind::Prim(v) => match v.unpack() {
                Unpacked::Str(_) => "String",
                Unpacked::Bool(_) => "Boolean",
                Unpacked::Int(_) | Unpacked::Double(_) => "Number",
                _ => "Object",
            },
            Kind::Host(h) => h.class.name,
            _ if vm.is_callable(Value::obj(o)) => "Function",
            _ => "Object",
        }
    };
    let tag = vm.get(o, Key::Sym(vm.syms.to_string_tag))?;
    let name = match tag.as_str() {
        Some(t) => vm.heap.flat(t).to_units(),
        None => name.encode_utf16().collect(),
    };
    let mut b = crate::string::Buf::new();
    b.str("[object ");
    b.push(crate::string::Text::Wide(&name));
    b.str("]");
    let s = vm.heap.string(b);
    Ok(vm.hold(Value::str(s)))
}
