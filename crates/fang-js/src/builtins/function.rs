//! `Function` and the other kinds of functions that can be made from text.

use super::*;
use crate::code::FnKind;
use crate::string::{Buf, from_wtf8};
use crate::vm::{Args, Res};

pub(crate) const CTOR: NativeDef = ctor("Function", 1, |vm, a| vm.make_function(a, false, false));
pub(crate) const GENERATOR: NativeDef = ctor("GeneratorFunction", 1, |vm, a| {
    vm.make_function(a, false, true)
});
pub(crate) const ASYNC: NativeDef =
    ctor("AsyncFunction", 1, |vm, a| vm.make_function(a, true, false));
pub(crate) const ASYNC_GENERATOR: NativeDef = ctor("AsyncGeneratorFunction", 1, |vm, a| {
    vm.make_function(a, true, true)
});

pub(crate) static THROWER: NativeDef = def("", 0, |vm, a| {
    // Old functions could tell who called them. Asking for it is no error there, but there
    // is no answer.
    if let Some(o) = a.this.as_obj()
        && let Kind::Function { info, .. } = &vm.heap.obj(o).kind
        && info.pre.kind == FnKind::Normal
        && !(info.pre.strict || info.pre.is_async || info.pre.is_gen)
    {
        return Ok(Value::UNDEFINED);
    }
    vm.type_error("'caller', 'callee' and 'arguments' cannot be used here")
});

pub(crate) static HAS_INSTANCE: NativeDef = def("[Symbol.hasInstance]", 1, |vm, a| {
    let v = vm.arg(a, 0);
    vm.ordinary_instance(a.this, v).map(Value::bool)
});

pub(crate) const PROTO: &[Item] = &[
    constructor(|i| i.function_ctor),
    m("apply", 2, |vm, a| {
        if !vm.is_callable(a.this) {
            return vm.type_error("Function.prototype.apply needs a function");
        }
        let list = vm.arg(a, 1);
        let args = if list.is_nullish() {
            Vec::new()
        } else {
            list_from(vm, list)?
        };
        let this = vm.arg(a, 0);
        vm.call(a.this, this, &args)
    }),
    m("bind", 1, bind),
    m("call", 1, |vm, a| {
        let this = vm.arg(a, 0);
        let args: Vec<Value> = vm.args(a).iter().skip(1).copied().collect();
        vm.call(a.this, this, &args)
    }),
    m("toString", 0, to_string),
    Item::Known(
        Name::Sym(|s| s.has_instance),
        |i| i.function_has_instance,
        FIXED,
    ),
    Item::Known(
        Name::Text("caller"),
        |i| i.thrower,
        attr::C | attr::ACCESSOR,
    ),
    Item::Known(
        Name::Text("arguments"),
        |i| i.thrower,
        attr::C | attr::ACCESSOR,
    ),
];

/// `CreateListFromArrayLike`
pub(crate) fn list_from(vm: &mut Vm, v: Value) -> Res<Vec<Value>> {
    let Some(o) = v.as_obj() else {
        return vm.type_error("the list of arguments is not an object");
    };
    if let Some(items) = vm.dense(o)
        && items.iter().all(|v| !v.is_empty())
    {
        return Ok(items.clone());
    }
    let n = vm.length_of(o)?;
    if n > 5_000_000.0 {
        return vm.range_error("too many arguments");
    }
    vm.tick(n as usize)?;
    let mut out = Vec::new();
    for i in 0..n as u32 {
        out.push(vm.get(o, Key::Index(i))?);
    }
    Ok(out)
}

fn bind(vm: &mut Vm, a: &Args) -> Res<Value> {
    let Some(target) = a.this.as_obj().filter(|_| vm.is_callable(a.this)) else {
        return vm.type_error("Function.prototype.bind needs a function");
    };
    let args: Vec<Value> = vm.args(a).iter().skip(1).copied().collect();
    let given = args.len() as f64;
    let proto = vm.proto_of(target)?;
    let this = vm.arg(a, 0);
    let f = vm.object_of(proto, Kind::Bound(Box::new(Bound { target, this, args })));
    let mut len = 0.0;
    let length = Key::Str(vm.names.length);
    if vm.has_own(target, length)?
        && let Some(n) = vm.get(target, length)?.as_num()
    {
        len = if n.is_infinite() {
            n.max(0.0)
        } else {
            (vm.to_integer(Value::num(n))? - given).max(0.0)
        };
    }
    vm.heap.add_prop(f, length, Value::num(len), attr::C);
    let name = Key::Str(vm.names.name);
    let n = vm.get(target, name)?;
    let mut b = Buf::new();
    b.str("bound ");
    if let Some(n) = n.as_str() {
        b.push(vm.heap.flat(n));
    }
    let s = vm.heap.string(b);
    vm.heap.add_prop(f, name, Value::str(s), attr::C);
    Ok(Value::obj(f))
}

fn to_string(vm: &mut Vm, a: &Args) -> Res<Value> {
    if !vm.is_callable(a.this) {
        return vm.type_error("Function.prototype.toString needs a function");
    }
    let Some(o) = a.this.as_obj() else {
        return Ok(Value::UNDEFINED);
    };
    let name = match &vm.heap.obj(o).kind {
        Kind::Function { info, .. }
            if info.pre.kind != FnKind::Field && info.pre.kind != FnKind::StaticBlock =>
        {
            let p = &info.pre;
            let text = from_wtf8(&info.script.source[p.start as usize..p.end as usize]);
            let s = vm.heap.string(text);
            return Ok(vm.hold(Value::str(s)));
        }
        Kind::Native(d) => d.name.to_string(),
        Kind::Closure(c) => vm.heap.text(c.name).to_rust(),
        _ => String::new(),
    };
    // `get [Symbol.species]` and similar names are allowed here, others are left out.
    let word = name.rsplit(' ').next().unwrap_or_default();
    let ok = word.starts_with('[')
        || word
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$');
    let name = if ok { name } else { String::new() };
    Ok(vm.string(&format!("function {name}() {{ [native code] }}")))
}
