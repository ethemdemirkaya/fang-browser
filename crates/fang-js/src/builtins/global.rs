//! Properties of the global object.

use super::*;
use crate::string::{Buf, Text};
use crate::vm::{Args, Res};

pub(crate) static EVAL: NativeDef = def("eval", 1, |vm, a| {
    let v = vm.arg(a, 0);
    vm.indirect_eval(v)
});

pub(crate) static PARSE_FLOAT: NativeDef = def("parseFloat", 1, |vm, a| {
    let v = vm.arg(a, 0);
    let s = vm.to_string(v)?;
    Ok(Value::num(crate::number::parse_float(vm.heap.flat(s))))
});

pub(crate) static PARSE_INT: NativeDef = def("parseInt", 2, |vm, a| {
    let v = vm.arg(a, 0);
    let r = vm.arg(a, 1);
    // Whole numbers are what sites give it most of the time.
    if v.is_int() && r.is_undefined() {
        return Ok(v);
    }
    let s = vm.to_string(v)?;
    let r = vm.to_int32(r)?;
    Ok(Value::num(crate::number::parse_int(vm.heap.flat(s), r)))
});

macro_rules! objects {
    ($($name:literal: $field:ident,)*) => {
        pub(crate) const ITEMS: &[Item] = &[
            Item::Obj("globalThis", |i| i.global, attr::HIDDEN),
            Item::Num("Infinity", f64::INFINITY),
            Item::Num("NaN", f64::NAN),
            Item::Undefined("undefined"),
            Item::Known(Name::Text("eval"), |i| i.eval, attr::HIDDEN),
            Item::Known(Name::Text("parseFloat"), |i| i.parse_float, attr::HIDDEN),
            Item::Known(Name::Text("parseInt"), |i| i.parse_int, attr::HIDDEN),
            m("isFinite", 1, |vm, a| {
                let v = vm.arg(a, 0);
                Ok(Value::bool(vm.to_number(v)?.is_finite()))
            }),
            m("isNaN", 1, |vm, a| {
                let v = vm.arg(a, 0);
                Ok(Value::bool(vm.to_number(v)?.is_nan()))
            }),
            m("decodeURI", 1, |vm, a| decode(vm, a, b";/?:@&=+$,#")),
            m("decodeURIComponent", 1, |vm, a| decode(vm, a, b"")),
            m("encodeURI", 1, |vm, a| encode(vm, a, b";/?:@&=+$,#-_.!~*'()")),
            m("encodeURIComponent", 1, |vm, a| encode(vm, a, b"-_.!~*'()")),
            m("escape", 1, escape),
            m("unescape", 1, unescape),
            $(Item::Obj($name, |i| i.$field, attr::HIDDEN),)*
        ];
    };
}

objects! {
    "Object": object_ctor,
    "Function": function_ctor,
    "Array": array_ctor,
    "String": string_ctor,
    "Number": number_ctor,
    "Boolean": boolean_ctor,
    "Symbol": symbol_ctor,
    "BigInt": bigint_ctor,
    "Math": math,
    "JSON": json,
    "Reflect": reflect,
    "Date": date_ctor,
    "RegExp": regexp_ctor,
    "Error": error_ctor,
    "TypeError": type_error_ctor,
    "RangeError": range_error_ctor,
    "ReferenceError": reference_error_ctor,
    "SyntaxError": syntax_error_ctor,
    "EvalError": eval_error_ctor,
    "URIError": uri_error_ctor,
    "AggregateError": aggregate_error_ctor,
    "Iterator": iterator_ctor,
    "Map": map_ctor,
    "Set": set_ctor,
    "WeakMap": weak_map_ctor,
    "WeakSet": weak_set_ctor,
    "WeakRef": weak_ref_ctor,
    "FinalizationRegistry": registry_ctor,
    "Promise": promise_ctor,
    "Proxy": proxy_ctor,
    "ArrayBuffer": buffer_ctor,
    "DataView": view_ctor,
    "Int8Array": int8_ctor,
    "Uint8Array": uint8_ctor,
    "Uint8ClampedArray": clamped_ctor,
    "Int16Array": int16_ctor,
    "Uint16Array": uint16_ctor,
    "Int32Array": int32_ctor,
    "Uint32Array": uint32_ctor,
    "Float16Array": float16_ctor,
    "Float32Array": float32_ctor,
    "Float64Array": float64_ctor,
    "BigInt64Array": big_int64_ctor,
    "BigUint64Array": big_uint64_ctor,
}

fn uri_error<T>(vm: &mut Vm) -> Res<T> {
    let e = vm.make_error(vm.intr.uri_error_proto, "the text is not a correct URI");
    vm.throw(e)
}

fn encode(vm: &mut Vm, a: &Args, keep: &[u8]) -> Res<Value> {
    let v = vm.arg(a, 0);
    let s = vm.to_string(v)?;
    let t = vm.heap.flat(s);
    let mut out = Buf::new();
    let mut i = 0;
    while i < t.len() {
        let (c, n) = t.code_point(i);
        i += n;
        let Some(c) = char::from_u32(c) else {
            return uri_error(vm);
        };
        if c.is_ascii_alphanumeric() || c.is_ascii() && keep.contains(&(c as u8)) {
            out.unit(c as u16);
        } else {
            let mut b = [0; 4];
            for b in c.encode_utf8(&mut b).bytes() {
                out.str(&format!("%{b:02X}"));
            }
        }
    }
    vm.tick(out.len() / 8)?;
    let s = vm.heap.string(out);
    Ok(Value::str(s))
}

/// The value of two hexadecimal digits.
fn hex(t: Text, at: usize, n: usize) -> Option<u32> {
    if at + n > t.len() {
        return None;
    }
    t.slice(at, at + n).units().try_fold(0, |v, u| {
        Some(v * 16 + char::from_u32(u as u32)?.to_digit(16)?)
    })
}

fn decode(vm: &mut Vm, a: &Args, keep: &[u8]) -> Res<Value> {
    let v = vm.arg(a, 0);
    let s = vm.to_string(v)?;
    let t = vm.heap.flat(s);
    let mut out = Buf::new();
    let mut i = 0;
    while i < t.len() {
        if t.at(i) != 37 {
            out.unit(t.at(i));
            i += 1;
            continue;
        }
        let start = i;
        let Some(first) = hex(t, i + 1, 2) else {
            return uri_error(vm);
        };
        i += 3;
        if first < 128 {
            if keep.contains(&(first as u8)) {
                out.push(t.slice(start, i));
            } else {
                out.unit(first as u16);
            }
            continue;
        }
        let n = (first as u8).leading_ones() as usize;
        if !(2..=4).contains(&n) {
            return uri_error(vm);
        }
        let mut bytes = vec![first as u8];
        for _ in 1..n {
            let next = if t.get(i) == Some(37) {
                hex(t, i + 1, 2)
            } else {
                None
            };
            let Some(b) = next else { return uri_error(vm) };
            bytes.push(b as u8);
            i += 3;
        }
        match std::str::from_utf8(&bytes) {
            Ok(s) => out.str(s),
            Err(_) => return uri_error(vm),
        }
    }
    vm.tick(out.len() / 8)?;
    let s = vm.heap.string(out);
    Ok(Value::str(s))
}

fn escape(vm: &mut Vm, a: &Args) -> Res<Value> {
    let v = vm.arg(a, 0);
    let s = vm.to_string(v)?;
    let mut out = Buf::new();
    for u in vm.heap.flat(s).units() {
        if u < 128 && ((u as u8).is_ascii_alphanumeric() || b"@*_+-./".contains(&(u as u8))) {
            out.unit(u);
        } else if u < 256 {
            out.str(&format!("%{u:02X}"));
        } else {
            out.str(&format!("%u{u:04X}"));
        }
    }
    let s = vm.heap.string(out);
    Ok(Value::str(s))
}

fn unescape(vm: &mut Vm, a: &Args) -> Res<Value> {
    let v = vm.arg(a, 0);
    let s = vm.to_string(v)?;
    let t = vm.heap.flat(s);
    let mut out = Buf::new();
    let mut i = 0;
    while i < t.len() {
        if t.at(i) == 37 {
            if t.get(i + 1) == Some(b'u' as u16)
                && let Some(n) = hex(t, i + 2, 4)
            {
                out.unit(n as u16);
                i += 6;
                continue;
            }
            if let Some(n) = hex(t, i + 1, 2) {
                out.unit(n as u16);
                i += 3;
                continue;
            }
        }
        out.unit(t.at(i));
        i += 1;
    }
    let s = vm.heap.string(out);
    Ok(Value::str(s))
}
