//! `Proxy`. Every operation asks the handler and checks that the answer fits the target.

use super::object::{proto_value, to_desc};
use super::*;
use crate::props::{Desc, Own};
use crate::vm::{Args, Res};

pub(crate) struct ProxyData {
    pub target: ObjId,
    /// Nothing if the proxy was revoked.
    pub handler: ObjId,
    pub callable: bool,
    pub constructor: bool,
}

pub(crate) const CTOR: NativeDef = ctor("Proxy", 2, |vm, a| {
    if a.new_target.is_undefined() {
        return vm.type_error("Proxy needs new");
    }
    create(vm, a).map(Value::obj)
});

pub(crate) const STATICS: &[Item] = &[m("revocable", 2, |vm, a| {
    let p = create(vm, a)?;
    let revoke = vm.closure(
        "",
        0,
        |vm, a| {
            if let Some(p) = vm.captured(a, 0).as_obj()
                && let Kind::Proxy(d) = &mut vm.heap.obj_mut(p).kind
            {
                d.target = ObjId::NONE;
                d.handler = ObjId::NONE;
            }
            vm.set_captured(a, 0, Value::NULL);
            Ok(Value::UNDEFINED)
        },
        vec![Value::obj(p)],
    );
    let o = vm.object();
    vm.heap
        .add_prop(o, Key::Str(vm.names.proxy), Value::obj(p), attr::ALL);
    vm.heap
        .add_prop(o, Key::Str(vm.names.revoke), Value::obj(revoke), attr::ALL);
    Ok(Value::obj(o))
})];

fn create(vm: &mut Vm, a: &Args) -> Res<ObjId> {
    let t = vm.arg(a, 0);
    let (Some(target), Some(handler)) = (t.as_obj(), vm.arg(a, 1).as_obj()) else {
        return vm.type_error("Proxy needs a target and a handler that are objects");
    };
    let (callable, constructor) = (vm.is_callable(t), vm.is_constructor(t));
    let d = ProxyData {
        target,
        handler,
        callable,
        constructor,
    };
    Ok(vm.object_of(ObjId::NONE, Kind::Proxy(Box::new(d))))
}

/// The target, the handler and the function for an operation, or undefined.
fn trap(vm: &mut Vm, id: ObjId, name: StrId) -> Res<(ObjId, Value, Value)> {
    // Proxies of proxies call each other natively.
    if !vm.native_stack.ok() {
        return vm.range_error("too much recursion");
    }
    let (target, handler) = match &vm.heap.obj(id).kind {
        Kind::Proxy(d) => (d.target, d.handler),
        _ => (ObjId::NONE, ObjId::NONE),
    };
    if handler.is_none() {
        return vm.type_error("the proxy was revoked");
    }
    vm.tick(1)?;
    vm.temp.extend([Value::obj(target), Value::obj(handler)]);
    let f = vm.get_method(Value::obj(handler), Key::Str(name))?;
    Ok((target, Value::obj(handler), f))
}

fn broken<T>(vm: &mut Vm, name: StrId) -> Res<T> {
    let name = vm.heap.text(name).to_rust();
    vm.type_error(&format!(
        "the '{name}' function of the proxy gave an answer that does not fit the target"
    ))
}

pub(crate) fn call(
    vm: &mut Vm,
    id: ObjId,
    base: usize,
    argc: usize,
    new_target: Value,
) -> Res<Value> {
    let is_new = !new_target.is_undefined();
    let name = if is_new {
        vm.names.construct
    } else {
        vm.names.apply
    };
    let args = vm.stack[base..base + argc].to_vec();
    let this = vm.stack[base - 1];
    let (target, handler, f) = trap(vm, id, name)?;
    let target = Value::obj(target);
    if f.is_undefined() {
        if is_new {
            return vm.construct(target, &args, new_target);
        }
        return vm.call(target, this, &args);
    }
    let list = Value::obj(vm.array(args));
    if !is_new {
        return vm.call(f, handler, &[target, this, list]);
    }
    let r = vm.call(f, handler, &[target, list, new_target])?;
    if !r.is_obj() {
        return vm.type_error("a proxy must construct an object");
    }
    Ok(r)
}

pub(crate) fn get_own(vm: &mut Vm, id: ObjId, key: Key) -> Res<Option<Own>> {
    let name = vm.names.get_own;
    let (target, handler, f) = trap(vm, id, name)?;
    if f.is_undefined() {
        return vm.get_own(target, key);
    }
    let k = vm.key_value(key);
    let r = vm.call(f, handler, &[Value::obj(target), k])?;
    if !r.is_obj() && !r.is_undefined() {
        return broken(vm, name);
    }
    let real = vm.get_own(target, key)?;
    if r.is_undefined() {
        if let Some(p) = real
            && (p.attrs & attr::C == 0 || !vm.is_extensible(target)?)
        {
            return broken(vm, name);
        }
        return Ok(None);
    }
    let extensible = vm.is_extensible(target)?;
    let mut d = to_desc(vm, r)?;
    // Missing parts get their normal values.
    if d.is_accessor() {
        d.get.get_or_insert(Value::UNDEFINED);
        d.set.get_or_insert(Value::UNDEFINED);
    } else {
        d.value.get_or_insert(Value::UNDEFINED);
    }
    d.mask = if d.is_accessor() {
        attr::E | attr::C
    } else {
        attr::ALL
    };
    if !compatible(vm, extensible, &d, real) {
        return broken(vm, name);
    }
    if d.attrs & attr::C == 0 {
        match real {
            None => return broken(vm, name),
            Some(p) if p.attrs & attr::C != 0 => return broken(vm, name),
            Some(p) if d.is_data() && d.attrs & attr::W == 0 && p.attrs & attr::W != 0 => {
                return broken(vm, name);
            }
            _ => {}
        }
    }
    let value = if d.is_accessor() {
        vm.make_accessor(
            d.get.unwrap_or(Value::UNDEFINED),
            d.set.unwrap_or(Value::UNDEFINED),
        )
    } else {
        vm.hold(d.value.unwrap_or(Value::UNDEFINED))
    };
    let attrs = d.attrs & d.mask | if d.is_accessor() { attr::ACCESSOR } else { 0 };
    Ok(Some(Own { value, attrs }))
}

/// `IsCompatiblePropertyDescriptor`
fn compatible(vm: &mut Vm, extensible: bool, d: &Desc, old: Option<Own>) -> bool {
    let Some(old) = old else { return extensible };
    if old.attrs & attr::C != 0 {
        return true;
    }
    let was_accessor = old.attrs & attr::ACCESSOR != 0;
    if d.mask & d.attrs & attr::C != 0
        || d.mask & attr::E != 0 && (d.attrs ^ old.attrs) & attr::E != 0
        || d.is_accessor() && !was_accessor
        || d.is_data() && was_accessor
    {
        return false;
    }
    if was_accessor {
        let (get, set) = vm.accessor(old.value);
        return d.get.is_none_or(|g| g == get) && d.set.is_none_or(|s| s == set);
    }
    old.attrs & attr::W != 0
        || d.mask & d.attrs & attr::W == 0 && d.value.is_none_or(|v| vm.same_value(v, old.value))
}

pub(crate) fn define(vm: &mut Vm, id: ObjId, key: Key, d: Desc) -> Res<bool> {
    let name = vm.names.define_property;
    let (target, handler, f) = trap(vm, id, name)?;
    if f.is_undefined() {
        return vm.define_own(target, key, d);
    }
    let k = vm.key_value(key);
    let o = vm.object();
    let n = vm.names;
    for (name, v) in [(n.value, d.value), (n.get, d.get), (n.set, d.set)] {
        if let Some(v) = v {
            vm.heap.add_prop(o, Key::Str(name), v, attr::ALL);
        }
    }
    for (name, bit) in [
        (n.writable, attr::W),
        (n.enumerable, attr::E),
        (n.configurable, attr::C),
    ] {
        if d.mask & bit != 0 {
            vm.heap.add_prop(
                o,
                Key::Str(name),
                Value::bool(d.attrs & bit != 0),
                attr::ALL,
            );
        }
    }
    let r = vm.call(f, handler, &[Value::obj(target), k, Value::obj(o)])?;
    if !vm.to_bool(r) {
        return Ok(false);
    }
    let real = vm.get_own(target, key)?;
    let extensible = vm.is_extensible(target)?;
    let fixed = d.mask & attr::C != 0 && d.attrs & attr::C == 0;
    let ok = match real {
        None => extensible && !fixed,
        Some(p) => {
            compatible(vm, extensible, &d, real)
                && !(fixed && p.attrs & attr::C != 0)
                && !(p.attrs & (attr::ACCESSOR | attr::C) == 0
                    && p.attrs & attr::W != 0
                    && d.mask & attr::W != 0
                    && d.attrs & attr::W == 0)
        }
    };
    if ok { Ok(true) } else { broken(vm, name) }
}

pub(crate) fn has(vm: &mut Vm, id: ObjId, key: Key) -> Res<bool> {
    let name = vm.names.has;
    let (target, handler, f) = trap(vm, id, name)?;
    if f.is_undefined() {
        return vm.has(target, key);
    }
    let k = vm.key_value(key);
    let r = vm.call(f, handler, &[Value::obj(target), k])?;
    let r = vm.to_bool(r);
    if !r
        && let Some(p) = vm.get_own(target, key)?
        && (p.attrs & attr::C == 0 || !vm.is_extensible(target)?)
    {
        return broken(vm, name);
    }
    Ok(r)
}

pub(crate) fn get(vm: &mut Vm, id: ObjId, key: Key, receiver: Value) -> Res<Value> {
    let name = vm.names.get;
    let (target, handler, f) = trap(vm, id, name)?;
    if f.is_undefined() {
        return vm.get_with(target, key, receiver);
    }
    let k = vm.key_value(key);
    let r = vm.call(f, handler, &[Value::obj(target), k, receiver])?;
    if let Some(p) = vm.get_own(target, key)?
        && p.attrs & attr::C == 0
    {
        let wrong = if p.attrs & attr::ACCESSOR != 0 {
            vm.accessor(p.value).0.is_undefined() && !r.is_undefined()
        } else {
            p.attrs & attr::W == 0 && !vm.same_value(p.value, r)
        };
        if wrong {
            return broken(vm, name);
        }
    }
    Ok(r)
}

pub(crate) fn set(vm: &mut Vm, id: ObjId, key: Key, value: Value, receiver: Value) -> Res<bool> {
    let name = vm.names.set;
    let (target, handler, f) = trap(vm, id, name)?;
    if f.is_undefined() {
        return vm.set_with(target, key, value, receiver);
    }
    let k = vm.key_value(key);
    let r = vm.call(f, handler, &[Value::obj(target), k, value, receiver])?;
    if !vm.to_bool(r) {
        return Ok(false);
    }
    if let Some(p) = vm.get_own(target, key)?
        && p.attrs & attr::C == 0
    {
        let wrong = if p.attrs & attr::ACCESSOR != 0 {
            vm.accessor(p.value).1.is_undefined()
        } else {
            p.attrs & attr::W == 0 && !vm.same_value(p.value, value)
        };
        if wrong {
            return broken(vm, name);
        }
    }
    Ok(true)
}

pub(crate) fn delete(vm: &mut Vm, id: ObjId, key: Key) -> Res<bool> {
    let name = vm.names.delete_property;
    let (target, handler, f) = trap(vm, id, name)?;
    if f.is_undefined() {
        return vm.delete(target, key);
    }
    let k = vm.key_value(key);
    let r = vm.call(f, handler, &[Value::obj(target), k])?;
    if !vm.to_bool(r) {
        return Ok(false);
    }
    if let Some(p) = vm.get_own(target, key)?
        && (p.attrs & attr::C == 0 || !vm.is_extensible(target)?)
    {
        return broken(vm, name);
    }
    Ok(true)
}

pub(crate) fn get_proto(vm: &mut Vm, id: ObjId) -> Res<ObjId> {
    let name = vm.names.get_proto;
    let (target, handler, f) = trap(vm, id, name)?;
    if f.is_undefined() {
        return vm.proto_of(target);
    }
    let r = vm.call(f, handler, &[Value::obj(target)])?;
    if !r.is_obj() && !r.is_null() {
        return broken(vm, name);
    }
    let p = r.as_obj().unwrap_or(ObjId::NONE);
    if !vm.is_extensible(target)? && vm.proto_of(target)? != p {
        return broken(vm, name);
    }
    Ok(p)
}

pub(crate) fn set_proto(vm: &mut Vm, id: ObjId, proto: ObjId) -> Res<bool> {
    let name = vm.names.set_proto;
    let (target, handler, f) = trap(vm, id, name)?;
    if f.is_undefined() {
        return vm.set_proto_of(target, proto);
    }
    let r = vm.call(f, handler, &[Value::obj(target), proto_value(proto)])?;
    if !vm.to_bool(r) {
        return Ok(false);
    }
    if !vm.is_extensible(target)? && vm.proto_of(target)? != proto {
        return broken(vm, name);
    }
    Ok(true)
}

pub(crate) fn is_extensible(vm: &mut Vm, id: ObjId) -> Res<bool> {
    let name = vm.names.is_extensible;
    let (target, handler, f) = trap(vm, id, name)?;
    if f.is_undefined() {
        return vm.is_extensible(target);
    }
    let r = vm.call(f, handler, &[Value::obj(target)])?;
    let r = vm.to_bool(r);
    if vm.is_extensible(target)? != r {
        return broken(vm, name);
    }
    Ok(r)
}

pub(crate) fn prevent_extensions(vm: &mut Vm, id: ObjId) -> Res<bool> {
    let name = vm.names.prevent_extensions;
    let (target, handler, f) = trap(vm, id, name)?;
    if f.is_undefined() {
        return vm.prevent_extensions(target);
    }
    let r = vm.call(f, handler, &[Value::obj(target)])?;
    let r = vm.to_bool(r);
    if r && vm.is_extensible(target)? {
        return broken(vm, name);
    }
    Ok(r)
}

pub(crate) fn own_keys(vm: &mut Vm, id: ObjId) -> Res<Vec<Key>> {
    let name = vm.names.own_keys;
    let (target, handler, f) = trap(vm, id, name)?;
    if f.is_undefined() {
        return vm.own_keys(target);
    }
    let r = vm.call(f, handler, &[Value::obj(target)])?;
    let Some(list) = r.as_obj() else {
        return broken(vm, name);
    };
    let n = vm.length_of(list)?;
    let mut keys = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for i in 0..n.min(u32::MAX as f64) as u32 {
        vm.tick(1)?;
        let k = vm.get(list, Key::Index(i))?;
        if !k.is_str() && k.as_sym().is_none() {
            return broken(vm, name);
        }
        let k = vm.to_key(k)?;
        if let Key::Str(s) = k {
            vm.temp.push(Value::str(s));
        }
        if !seen.insert(k) {
            return broken(vm, name);
        }
        keys.push(k);
    }
    let extensible = vm.is_extensible(target)?;
    let real = vm.own_keys(target)?;
    let mut found = 0;
    for k in real {
        let fixed = vm
            .get_own(target, k)?
            .is_some_and(|p| p.attrs & attr::C == 0);
        let listed = seen.contains(&k);
        if !listed && (fixed || !extensible) {
            return broken(vm, name);
        }
        found += listed as usize;
    }
    if !extensible && found != keys.len() {
        return broken(vm, name);
    }
    Ok(keys)
}
