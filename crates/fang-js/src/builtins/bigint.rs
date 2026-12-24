//! `BigInt`

use super::*;
use crate::bigint::Big;
use crate::convert::Hint;
use crate::vm::{Args, Res};

pub(crate) const CTOR: NativeDef = ctor("BigInt", 1, |vm, a| {
    if !a.new_target.is_undefined() {
        return vm.type_error("BigInt cannot be used with new");
    }
    let v = vm.arg(a, 0);
    let v = vm.to_primitive(v, Hint::Number)?;
    if let Some(n) = v.as_num() {
        if n.fract() != 0.0 || !n.is_finite() {
            return vm.range_error("only whole numbers can become a BigInt");
        }
        return Ok(vm.heap.big(Big::from_f64(n)));
    }
    to_bigint(vm, v).map(Value::big)
});

/// `ToBigInt`
pub(crate) fn to_bigint(vm: &mut Vm, v: Value) -> Res<BigId> {
    let v = vm.to_primitive(v, Hint::Number)?;
    let b = match v.unpack() {
        Unpacked::Big(b) => return Ok(b),
        Unpacked::Bool(b) => Big::from_i64(b as i64),
        Unpacked::Str(s) => {
            let text = vm.heap.flat(s).trim(true, true).to_rust();
            vm.tick(text.len().pow(2) / 256)?;
            match Big::parse(&text) {
                Some(b) => b,
                None => return vm.syntax_error("the text is not a BigInt"),
            }
        }
        _ => {
            let what = vm.describe(v);
            return vm.type_error(&format!("cannot convert {what} to a BigInt"));
        }
    };
    let v = vm.heap.big(b);
    vm.temp.push(v);
    v.as_big().map_or_else(|| vm.type_error("no BigInt"), Ok)
}

pub(crate) const STATICS: &[Item] = &[
    prototype(|i| i.bigint_proto),
    m("asIntN", 2, |vm, a| wrap(vm, a, true)),
    m("asUintN", 2, |vm, a| wrap(vm, a, false)),
];

fn wrap(vm: &mut Vm, a: &Args, signed: bool) -> Res<Value> {
    let bits = vm.arg(a, 0);
    let bits = vm.to_index(bits)? as u64;
    let v = vm.arg(a, 1);
    let v = to_bigint(vm, v)?;
    let b = vm.heap.get_big(v);
    // Far more bits than the number has change nothing, unless it is negative.
    if bits as usize > (b.len() + 1) * 32 && (signed || !b.is_neg()) {
        return Ok(Value::big(v));
    }
    if bits as usize > crate::bigint::MAX_DIGITS * 32 {
        return vm.range_error("the BigInt is too big");
    }
    let r = b.wrap(bits, signed);
    Ok(vm.heap.big(r))
}

fn this_big(vm: &mut Vm, a: &Args) -> Res<BigId> {
    if let Some(b) = a.this.as_big() {
        return Ok(b);
    }
    if let Some(o) = a.this.as_obj()
        && let Kind::Prim(v) = vm.heap.obj(o).kind
        && let Some(b) = v.as_big()
    {
        return Ok(b);
    }
    vm.type_error("this is not a BigInt")
}

fn to_text(vm: &mut Vm, a: &Args, radix: Value) -> Res<Value> {
    let b = this_big(vm, a)?;
    let radix = if radix.is_undefined() {
        10.0
    } else {
        vm.to_integer(radix)?
    };
    if !(2.0..=36.0).contains(&radix) {
        return vm.range_error("the radix must be between 2 and 36");
    }
    vm.tick(vm.heap.get_big(b).len().pow(2) / 64)?;
    let s = vm.heap.get_big(b).to_string_radix(radix as u32);
    Ok(vm.string(&s))
}

pub(crate) const PROTO: &[Item] = &[
    constructor(|i| i.bigint_ctor),
    m("toLocaleString", 0, |vm, a| {
        to_text(vm, a, Value::UNDEFINED)
    }),
    m("toString", 0, |vm, a| {
        let r = vm.arg(a, 0);
        to_text(vm, a, r)
    }),
    m("valueOf", 0, |vm, a| this_big(vm, a).map(Value::big)),
    tag("BigInt"),
];
