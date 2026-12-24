//! `Reflect`

use super::object::{from_own, proto_value, to_desc};
use super::*;
use crate::vm::{Args, Res};

fn target(vm: &mut Vm, a: &Args) -> Res<ObjId> {
    match vm.arg(a, 0).as_obj() {
        Some(o) => Ok(o),
        None => vm.type_error("the target is not an object"),
    }
}

fn key(vm: &mut Vm, a: &Args) -> Res<Key> {
    let k = vm.arg(a, 1);
    let k = vm.to_key(k)?;
    if let Key::Str(s) = k {
        vm.temp.push(Value::str(s));
    }
    Ok(k)
}

pub(crate) const ITEMS: &[Item] = &[
    m("apply", 3, |vm, a| {
        let (f, this, list) = (vm.arg(a, 0), vm.arg(a, 1), vm.arg(a, 2));
        if !vm.is_callable(f) {
            return vm.type_error("the target is not a function");
        }
        let args = function::list_from(vm, list)?;
        vm.call(f, this, &args)
    }),
    m("construct", 2, |vm, a| {
        let (f, list) = (vm.arg(a, 0), vm.arg(a, 1));
        let nt = if a.len > 2 { vm.arg(a, 2) } else { f };
        if !vm.is_constructor(f) || !vm.is_constructor(nt) {
            return vm.type_error("the target is not a constructor");
        }
        let args = function::list_from(vm, list)?;
        vm.construct(f, &args, nt)
    }),
    m("defineProperty", 3, |vm, a| {
        let o = target(vm, a)?;
        let k = key(vm, a)?;
        let d = vm.arg(a, 2);
        let d = to_desc(vm, d)?;
        vm.define_own(o, k, d).map(Value::bool)
    }),
    m("deleteProperty", 2, |vm, a| {
        let o = target(vm, a)?;
        let k = key(vm, a)?;
        vm.delete(o, k).map(Value::bool)
    }),
    m("get", 2, |vm, a| {
        let o = target(vm, a)?;
        let k = key(vm, a)?;
        let receiver = if a.len > 2 {
            vm.arg(a, 2)
        } else {
            Value::obj(o)
        };
        vm.get_with(o, k, receiver)
    }),
    m("getOwnPropertyDescriptor", 2, |vm, a| {
        let o = target(vm, a)?;
        let k = key(vm, a)?;
        match vm.get_own(o, k)? {
            Some(own) => Ok(from_own(vm, own)),
            None => Ok(Value::UNDEFINED),
        }
    }),
    m("getPrototypeOf", 1, |vm, a| {
        let o = target(vm, a)?;
        vm.proto_of(o).map(proto_value)
    }),
    m("has", 2, |vm, a| {
        let o = target(vm, a)?;
        let k = key(vm, a)?;
        vm.has(o, k).map(Value::bool)
    }),
    m("isExtensible", 1, |vm, a| {
        let o = target(vm, a)?;
        vm.is_extensible(o).map(Value::bool)
    }),
    m("ownKeys", 1, |vm, a| {
        let o = target(vm, a)?;
        let keys = vm.own_keys(o)?;
        let keys = keys.into_iter().map(|k| vm.key_value(k)).collect();
        Ok(Value::obj(vm.array(keys)))
    }),
    m("preventExtensions", 1, |vm, a| {
        let o = target(vm, a)?;
        vm.prevent_extensions(o).map(Value::bool)
    }),
    m("set", 3, |vm, a| {
        let o = target(vm, a)?;
        let k = key(vm, a)?;
        let receiver = if a.len > 3 {
            vm.arg(a, 3)
        } else {
            Value::obj(o)
        };
        let v = vm.arg(a, 2);
        vm.set_with(o, k, v, receiver).map(Value::bool)
    }),
    m("setPrototypeOf", 2, |vm, a| {
        let o = target(vm, a)?;
        let p = vm.arg(a, 1);
        if !p.is_obj() && !p.is_null() {
            return vm.type_error("the prototype must be an object or null");
        }
        vm.set_proto_of(o, p.as_obj().unwrap_or(ObjId::NONE))
            .map(Value::bool)
    }),
    tag("Reflect"),
];
