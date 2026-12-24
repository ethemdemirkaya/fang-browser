//! `Error` and its children.

use super::*;
use crate::vm::{Args, Res};

pub(crate) const CTOR: NativeDef = ctor("Error", 1, |vm, a| make(vm, a, |i| i.error_proto));
pub(crate) const TYPE: NativeDef =
    ctor("TypeError", 1, |vm, a| make(vm, a, |i| i.type_error_proto));
pub(crate) const RANGE: NativeDef = ctor("RangeError", 1, |vm, a| {
    make(vm, a, |i| i.range_error_proto)
});
pub(crate) const REFERENCE: NativeDef = ctor("ReferenceError", 1, |vm, a| {
    make(vm, a, |i| i.reference_error_proto)
});
pub(crate) const SYNTAX: NativeDef = ctor("SyntaxError", 1, |vm, a| {
    make(vm, a, |i| i.syntax_error_proto)
});
pub(crate) const EVAL: NativeDef =
    ctor("EvalError", 1, |vm, a| make(vm, a, |i| i.eval_error_proto));
pub(crate) const URI: NativeDef = ctor("URIError", 1, |vm, a| make(vm, a, |i| i.uri_error_proto));
pub(crate) const AGGREGATE: NativeDef = ctor("AggregateError", 2, aggregate);

pub(crate) const STATICS: &[Item] = &[
    prototype(|i| i.error_proto),
    m("isError", 1, |vm, a| {
        let is = vm
            .arg(a, 0)
            .as_obj()
            .is_some_and(|o| matches!(vm.heap.obj(o).kind, Kind::Error(_)));
        Ok(Value::bool(is))
    }),
    // Many sites call this without asking whether it is there.
    m("captureStackTrace", 1, |vm, a| {
        if let Some(o) = vm.arg(a, 0).as_obj() {
            let trace = vm.trace();
            let text = stack_text(vm, &trace);
            let text = vm.string(&text);
            let key = Key::Str(vm.names.stack);
            vm.define(o, key, crate::props::Desc::data(text, attr::HIDDEN))?;
        }
        Ok(Value::UNDEFINED)
    }),
];

const fn text(name: &'static str, value: &'static str) -> Item {
    Item::Text(Name::Text(name), value, attr::HIDDEN)
}

pub(crate) const fn sub(d: NativeDef, items: &'static [Item]) -> Spec {
    Spec {
        what: What::Func(d),
        proto: |i| i.error_ctor,
        items,
    }
}

pub(crate) const PROTO: &[Item] = &[
    constructor(|i| i.error_ctor),
    text("name", "Error"),
    text("message", ""),
    m("toString", 0, to_string),
    Item::Get(
        Name::Text("stack"),
        def("get stack", 0, get_stack),
        Some(def("set stack", 1, set_stack)),
    ),
];
pub(crate) const TYPE_PROTO: &[Item] = &[
    constructor(|i| i.type_error_ctor),
    text("name", "TypeError"),
    text("message", ""),
];
pub(crate) const RANGE_PROTO: &[Item] = &[
    constructor(|i| i.range_error_ctor),
    text("name", "RangeError"),
    text("message", ""),
];
pub(crate) const REFERENCE_PROTO: &[Item] = &[
    constructor(|i| i.reference_error_ctor),
    text("name", "ReferenceError"),
    text("message", ""),
];
pub(crate) const SYNTAX_PROTO: &[Item] = &[
    constructor(|i| i.syntax_error_ctor),
    text("name", "SyntaxError"),
    text("message", ""),
];
pub(crate) const EVAL_PROTO: &[Item] = &[
    constructor(|i| i.eval_error_ctor),
    text("name", "EvalError"),
    text("message", ""),
];
pub(crate) const URI_PROTO: &[Item] = &[
    constructor(|i| i.uri_error_ctor),
    text("name", "URIError"),
    text("message", ""),
];
pub(crate) const AGGREGATE_PROTO: &[Item] = &[
    constructor(|i| i.aggregate_error_ctor),
    text("name", "AggregateError"),
    text("message", ""),
];

fn new_target(a: &Args) -> Value {
    if a.new_target.is_undefined() {
        Value::obj(a.callee)
    } else {
        a.new_target
    }
}

fn finish(vm: &mut Vm, o: ObjId, message: Value, options: Value) -> Res<()> {
    if !message.is_undefined() {
        let s = vm.to_string(message)?;
        vm.heap
            .add_prop(o, Key::Str(vm.names.message), Value::str(s), attr::HIDDEN);
    }
    let cause = Key::Str(vm.names.cause);
    if let Some(opt) = options.as_obj()
        && vm.has(opt, cause)?
    {
        let v = vm.get(opt, cause)?;
        vm.heap.add_prop(o, cause, v, attr::HIDDEN);
    }
    Ok(())
}

fn make(vm: &mut Vm, a: &Args, proto: fn(&Intrinsics) -> ObjId) -> Res<Value> {
    let p = vm.proto_for(new_target(a), proto)?;
    let trace = vm.trace();
    let o = vm.object_of(p, Kind::Error(trace));
    let (message, options) = (vm.arg(a, 0), vm.arg(a, 1));
    finish(vm, o, message, options)?;
    Ok(Value::obj(o))
}

fn aggregate(vm: &mut Vm, a: &Args) -> Res<Value> {
    let p = vm.proto_for(new_target(a), |i| i.aggregate_error_proto)?;
    let trace = vm.trace();
    let o = vm.object_of(p, Kind::Error(trace));
    let (message, options) = (vm.arg(a, 1), vm.arg(a, 2));
    finish(vm, o, message, options)?;
    let list = vm.arg(a, 0);
    let list = vm.collect(list)?;
    let list = vm.array(list);
    vm.heap
        .add_prop(o, Key::Str(vm.names.errors), Value::obj(list), attr::HIDDEN);
    Ok(Value::obj(o))
}

fn to_string(vm: &mut Vm, a: &Args) -> Res<Value> {
    let Some(o) = a.this.as_obj() else {
        return vm.type_error("Error.prototype.toString needs an object");
    };
    let name = vm.get(o, Key::Str(vm.names.name))?;
    let name = if name.is_undefined() {
        vm.heap.intern("Error")
    } else {
        vm.to_string(name)?
    };
    let message = vm.get(o, Key::Str(vm.names.message))?;
    let message = if message.is_undefined() {
        vm.heap.empty
    } else {
        vm.to_string(message)?
    };
    if vm.heap.str_len(name) == 0 {
        return Ok(Value::str(message));
    }
    if vm.heap.str_len(message) == 0 {
        return Ok(Value::str(name));
    }
    let colon = vm.heap.intern(": ");
    let s = vm.add_strings(name, colon)?;
    vm.add_strings(s, message).map(Value::str)
}

/// The lines after the message, in the form that sites know from other browsers.
pub(crate) fn stack_text(vm: &mut Vm, trace: &[TraceEntry]) -> String {
    let mut out = String::new();
    for t in trace {
        let (line, column) = t.info.script.line_column(t.pos);
        let name = t.info.name.get();
        let name = if name.is_none() {
            String::new()
        } else {
            vm.heap.text(name).to_rust()
        };
        let place = format!("{}:{line}:{column}", t.info.script.name);
        if !out.is_empty() {
            out.push('\n');
        }
        if name.is_empty() {
            out.push_str(&format!("    at {place}"));
        } else {
            out.push_str(&format!("    at {name} ({place})"));
        }
    }
    out
}

fn get_stack(vm: &mut Vm, a: &Args) -> Res<Value> {
    let Some(o) = a.this.as_obj() else {
        return vm.type_error("the getter of stack needs an object");
    };
    let Kind::Error(t) = &vm.heap.obj(o).kind else {
        return Ok(Value::UNDEFINED);
    };
    let t = t.clone();
    // Only plain texts are used, so that asking for the stack never runs a script.
    let mut head = Vec::new();
    for k in [vm.names.name, vm.names.message] {
        let mut cur = o;
        while !cur.is_none() && !matches!(vm.heap.obj(cur).kind, Kind::Proxy(_)) {
            if let Some(own) = vm.own_plain(cur, Key::Str(k))? {
                if let Some(s) = own.value.as_str() {
                    let s = vm.heap.flat(s).to_rust();
                    if !s.is_empty() {
                        head.push(s);
                    }
                }
                break;
            }
            cur = vm.heap.proto(cur);
        }
    }
    let mut text = head.join(": ");
    let lines = stack_text(vm, &t);
    if !lines.is_empty() {
        text.push('\n');
        text.push_str(&lines);
    }
    Ok(vm.string(&text))
}

fn set_stack(vm: &mut Vm, a: &Args) -> Res<Value> {
    let Some(o) = a.this.as_obj() else {
        return vm.type_error("the setter of stack needs an object");
    };
    let v = vm.arg(a, 0);
    if !v.is_str() {
        return vm.type_error("the stack must be a text");
    }
    let key = Key::Str(vm.names.stack);
    helpers::set_own(vm, o, vm.intr.error_proto, key, v)?;
    Ok(Value::UNDEFINED)
}
