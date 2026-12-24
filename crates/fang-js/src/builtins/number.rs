//! `Number` and `Boolean`

use super::*;
use crate::convert::Numeric;
use crate::number as num;
use crate::vm::{Args, Res};

pub(crate) const CTOR: NativeDef = ctor("Number", 1, |vm, a| {
    let mut n = 0.0;
    if a.len > 0 {
        let v = vm.arg(a, 0);
        n = match vm.to_numeric(v)? {
            Numeric::Num(n) => n,
            Numeric::Big(b) => vm.heap.get_big(b).to_f64(),
        };
    }
    boxed(vm, a, Value::num(n), |i| i.number_proto)
});

/// The value itself, or an object around it after `new`.
fn boxed(vm: &mut Vm, a: &Args, v: Value, proto: ObjRef) -> Res<Value> {
    if a.new_target.is_undefined() {
        return Ok(v);
    }
    let p = vm.proto_for(a.new_target, proto)?;
    Ok(Value::obj(vm.object_of(p, Kind::Prim(v))))
}

fn test(vm: &mut Vm, a: &Args, f: fn(f64) -> bool) -> Res<Value> {
    Ok(Value::bool(vm.arg(a, 0).as_num().is_some_and(f)))
}

pub(crate) const STATICS: &[Item] = &[
    prototype(|i| i.number_proto),
    Item::Num("MAX_SAFE_INTEGER", 9007199254740991.0),
    Item::Num("MIN_SAFE_INTEGER", -9007199254740991.0),
    Item::Num("MAX_VALUE", f64::MAX),
    Item::Num("MIN_VALUE", 5e-324),
    Item::Num("EPSILON", f64::EPSILON),
    Item::Num("POSITIVE_INFINITY", f64::INFINITY),
    Item::Num("NEGATIVE_INFINITY", f64::NEG_INFINITY),
    Item::Num("NaN", f64::NAN),
    m("isFinite", 1, |vm, a| test(vm, a, |n| n.is_finite())),
    m("isInteger", 1, |vm, a| {
        test(vm, a, |n| n.is_finite() && n.fract() == 0.0)
    }),
    m("isNaN", 1, |vm, a| test(vm, a, |n| n.is_nan())),
    m("isSafeInteger", 1, |vm, a| {
        test(vm, a, |n| n.fract() == 0.0 && n.abs() <= 9007199254740991.0)
    }),
    Item::Known(Name::Text("parseFloat"), |i| i.parse_float, attr::HIDDEN),
    Item::Known(Name::Text("parseInt"), |i| i.parse_int, attr::HIDDEN),
];

fn this_number(vm: &mut Vm, a: &Args) -> Res<f64> {
    if let Some(n) = a.this.as_num() {
        return Ok(n);
    }
    if let Some(o) = a.this.as_obj()
        && let Kind::Prim(v) = vm.heap.obj(o).kind
        && let Some(n) = v.as_num()
    {
        return Ok(n);
    }
    vm.type_error("this is not a number")
}

/// A number of digits given to a method.
fn digits(vm: &mut Vm, v: Value, low: f64, high: f64) -> Res<i32> {
    let n = vm.to_integer(v)?;
    if !(low..=high).contains(&n) {
        return vm.range_error(&format!(
            "the number of digits must be between {low} and {high}"
        ));
    }
    Ok(n as i32)
}

pub(crate) const PROTO: &[Item] = &[
    constructor(|i| i.number_ctor),
    m("toExponential", 1, |vm, a| {
        let n = this_number(vm, a)?;
        let d = vm.arg(a, 0);
        let places = vm.to_integer(d)?;
        if !n.is_finite() {
            return Ok(vm.string(&num::to_string(n)));
        }
        let places = digits(vm, Value::num(places), 0.0, 100.0)?;
        let s = num::to_exponential(n, if d.is_undefined() { None } else { Some(places) });
        Ok(vm.string(&s))
    }),
    m("toFixed", 1, |vm, a| {
        let n = this_number(vm, a)?;
        let d = vm.arg(a, 0);
        let places = digits(vm, d, 0.0, 100.0)?;
        Ok(vm.string(&num::to_fixed(n, places)))
    }),
    m("toLocaleString", 0, |vm, a| {
        let n = this_number(vm, a)?;
        Ok(vm.string(&local(n)))
    }),
    m("toPrecision", 1, |vm, a| {
        let n = this_number(vm, a)?;
        let d = vm.arg(a, 0);
        if d.is_undefined() {
            return Ok(vm.string(&num::to_string(n)));
        }
        let p = vm.to_integer(d)?;
        if !n.is_finite() {
            return Ok(vm.string(&num::to_string(n)));
        }
        let p = digits(vm, Value::num(p), 1.0, 100.0)?;
        Ok(vm.string(&num::to_precision(n, p)))
    }),
    m("toString", 1, |vm, a| {
        let n = this_number(vm, a)?;
        let r = vm.arg(a, 0);
        let radix = if r.is_undefined() {
            10.0
        } else {
            vm.to_integer(r)?
        };
        if !(2.0..=36.0).contains(&radix) {
            return vm.range_error("the radix must be between 2 and 36");
        }
        if radix == 10.0 {
            return vm.to_string(Value::num(n)).map(Value::str);
        }
        Ok(vm.string(&num::to_radix(n, radix as u32)))
    }),
    m("valueOf", 0, |vm, a| this_number(vm, a).map(Value::num)),
];

/// The English form with commas, because there is no other language data here.
fn local(n: f64) -> String {
    if !n.is_finite() {
        return if n.is_nan() {
            "NaN".into()
        } else if n > 0.0 {
            "\u{221E}".into()
        } else {
            "-\u{221E}".into()
        };
    }
    let text = num::to_fixed(n.abs(), 3);
    let (whole, part) = text.split_once('.').unwrap_or((&text, ""));
    let mut out = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    let part = part.trim_end_matches('0');
    if !part.is_empty() {
        out.push('.');
        out.push_str(part);
    }
    if n < 0.0 { format!("-{out}") } else { out }
}

pub(crate) const BOOLEAN: NativeDef = ctor("Boolean", 1, |vm, a| {
    let v = vm.arg(a, 0);
    let v = Value::bool(vm.to_bool(v));
    boxed(vm, a, v, |i| i.boolean_proto)
});

fn this_bool(vm: &mut Vm, a: &Args) -> Res<Value> {
    if a.this.is_bool() {
        return Ok(a.this);
    }
    if let Some(o) = a.this.as_obj()
        && let Kind::Prim(v) = vm.heap.obj(o).kind
        && v.is_bool()
    {
        return Ok(v);
    }
    vm.type_error("this is not a boolean")
}

pub(crate) const BOOLEAN_PROTO: &[Item] = &[
    constructor(|i| i.boolean_ctor),
    m("toString", 0, |vm, a| {
        let v = this_bool(vm, a)?;
        vm.to_string(v).map(Value::str)
    }),
    m("valueOf", 0, this_bool),
];
