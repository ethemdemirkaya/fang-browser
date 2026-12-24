//! `Int8Array` and its relatives.

use super::array::{compare_function, merge_sort};
use super::iterator::over_array;
use super::typed::*;
use super::*;
use crate::string::Buf;
use crate::vm::{Args, Res};
use std::cmp::Ordering;

pub(crate) const BASE: NativeDef = ctor("TypedArray", 0, |vm, _| {
    vm.type_error("TypedArray cannot be used directly")
});

pub(crate) const BASE_STATICS: &[Item] = &[
    m("from", 1, from),
    m("of", 0, |vm, a| {
        let all = vm.args(a).to_vec();
        if !vm.is_constructor(a.this) {
            return vm.type_error("this is not a constructor");
        }
        let o = create(vm, a.this, all.len())?;
        for (i, v) in all.into_iter().enumerate() {
            vm.put(o, Key::Index(i as u32), v)?;
        }
        Ok(Value::obj(o))
    }),
    prototype(|i| i.typed_proto),
    SPECIES,
];

macro_rules! kinds {
    ($($n:literal $name:literal $size:literal $ctor:ident $proto:ident,)*) => {
        const CTORS: [NativeDef; 12] = [$(ctor($name, 3, |vm, a| construct(vm, a, $n, |i| i.$proto)),)*];
        const STATICS: [&[Item]; 12] = [$(&[Item::Num("BYTES_PER_ELEMENT", $size), prototype(|i| i.$proto)],)*];
        const PROTOS: [&[Item]; 12] = [$(&[Item::Num("BYTES_PER_ELEMENT", $size), constructor(|i| i.$ctor)],)*];
        const NAMES: [&str; 12] = [$($name,)*];
        fn default_ctor(i: &Intrinsics, kind: Elem) -> ObjId {
            [$(i.$ctor,)*][kind as usize]
        }
        fn default_proto(i: &Intrinsics, kind: Elem) -> ObjId {
            [$(i.$proto,)*][kind as usize]
        }
    };
}

kinds! {
    0 "Int8Array" 1.0 int8_ctor int8_proto,
    1 "Uint8Array" 1.0 uint8_ctor uint8_proto,
    2 "Uint8ClampedArray" 1.0 clamped_ctor clamped_proto,
    3 "Int16Array" 2.0 int16_ctor int16_proto,
    4 "Uint16Array" 2.0 uint16_ctor uint16_proto,
    5 "Int32Array" 4.0 int32_ctor int32_proto,
    6 "Uint32Array" 4.0 uint32_ctor uint32_proto,
    7 "Float16Array" 2.0 float16_ctor float16_proto,
    8 "Float32Array" 4.0 float32_ctor float32_proto,
    9 "Float64Array" 8.0 float64_ctor float64_proto,
    10 "BigInt64Array" 8.0 big_int64_ctor big_int64_proto,
    11 "BigUint64Array" 8.0 big_uint64_ctor big_uint64_proto,
}

pub(crate) const fn ctor_of(n: usize) -> Spec {
    Spec {
        what: What::Func(CTORS[n]),
        proto: |i| i.typed_ctor,
        items: if n == 1 { base64::STATICS } else { STATICS[n] },
    }
}

pub(crate) const fn proto_of(n: usize) -> Spec {
    Spec {
        what: What::Plain,
        proto: |i| i.typed_proto,
        items: if n == 1 { base64::PROTO } else { PROTOS[n] },
    }
}

fn new_view(
    vm: &mut Vm,
    proto: ObjId,
    kind: Elem,
    buffer: ObjId,
    offset: usize,
    length: Option<usize>,
) -> ObjId {
    vm.object_of(
        proto,
        Kind::Typed(Box::new(View {
            buffer,
            offset,
            length,
            kind,
        })),
    )
}

/// A new array with its own buffer.
fn fresh(vm: &mut Vm, proto: ObjId, kind: Elem, n: usize) -> Res<ObjId> {
    if n > vm.limits.memory / kind.size() {
        return vm.range_error("the array is too big");
    }
    let b = new_buffer(vm, vm.intr.buffer_proto, n * kind.size(), None)?;
    Ok(new_view(vm, proto, kind, b, 0, Some(n)))
}

fn construct(vm: &mut Vm, a: &Args, n: usize, proto: ObjRef) -> Res<Value> {
    if a.new_target.is_undefined() {
        return vm.type_error(&format!("{} needs new", NAMES[n]));
    }
    let kind = Elem::ALL[n];
    let v = vm.arg(a, 0);
    let Some(from) = v.as_obj() else {
        let n = vm.to_index(v)?;
        let p = vm.proto_for(a.new_target, proto)?;
        return fresh(vm, p, kind, n).map(Value::obj);
    };
    let p = vm.proto_for(a.new_target, proto)?;
    match &vm.heap.obj(from).kind {
        Kind::Buffer(_) => {
            let (x, n) = (vm.arg(a, 1), vm.arg(a, 2));
            let offset = vm.to_index(x)?;
            if offset % kind.size() != 0 {
                return vm.range_error("the start does not fit the size of the elements");
            }
            let n = if n.is_undefined() {
                None
            } else {
                Some(vm.to_index(n)?)
            };
            let b = buffer(vm, from);
            if b.detached {
                return vm.type_error("the buffer is detached");
            }
            let (total, can_grow) = (b.bytes.len(), b.max.is_some());
            let length = match n {
                Some(n) => {
                    if n.saturating_mul(kind.size()).saturating_add(offset) > total {
                        return vm.range_error("the end is outside the buffer");
                    }
                    Some(n)
                }
                None if can_grow => {
                    if offset > total {
                        return vm.range_error("the start is outside the buffer");
                    }
                    None
                }
                None => {
                    if total % kind.size() != 0 || offset > total {
                        return vm.range_error("the buffer does not fit the size of the elements");
                    }
                    Some((total - offset) / kind.size())
                }
            };
            Ok(Value::obj(new_view(vm, p, kind, from, offset, length)))
        }
        Kind::Typed(_) => {
            let Some(n) = length(vm, from) else {
                return vm.type_error("the buffer is detached or too small");
            };
            if view(vm, from).kind.is_big() != kind.is_big() {
                return vm.type_error("BigInt and number arrays cannot be mixed");
            }
            let o = fresh(vm, p, kind, n)?;
            copy_elems(vm, from, 0, o, 0, n)?;
            Ok(Value::obj(o))
        }
        _ => {
            let method = vm.get_method(v, Key::Sym(vm.syms.iterator))?;
            let items = if method.is_undefined() {
                None
            } else if let Some(items) = vm.plain_items(v) {
                Some(items)
            } else {
                let (iter, next) = vm.iterator_by(v, method)?;
                vm.temp.extend([iter, next]);
                let mut items = Vec::new();
                vm.each_next(iter, next, |vm, v| {
                    vm.hold(v);
                    items.push(v);
                    vm.reserve(items.len() * 16)
                })?;
                Some(items)
            };
            let n = match &items {
                Some(i) => i.len(),
                None => vm.length_of(from)? as usize,
            };
            let o = fresh(vm, p, kind, n)?;
            for i in 0..n {
                let v = match &items {
                    Some(items) => items[i],
                    None => vm.get(from, Key::Index(i as u32))?,
                };
                vm.put(o, Key::Index(i as u32), v)?;
                vm.tick(1)?;
            }
            Ok(Value::obj(o))
        }
    }
}

/// Copies elements between two arrays, which may share a buffer.
fn copy_elems(vm: &mut Vm, from: ObjId, at: usize, to: ObjId, start: usize, n: usize) -> Res<()> {
    vm.tick(n / 8)?;
    let (f, t) = (view(vm, from), view(vm, to));
    let same = f.kind == t.kind || matches!((f.kind, t.kind), (Elem::Clamped, Elem::U8));
    let size = f.kind.size();
    if same {
        let part =
            buffer(vm, f.buffer).bytes[f.offset + at * size..f.offset + (at + n) * size].to_vec();
        let (b, o) = (t.buffer, t.offset + start * size);
        buffer_mut(vm, b).bytes[o..o + n * size].copy_from_slice(&part);
        return Ok(());
    }
    // Read everything first, because the arrays may overlap.
    let kind = f.kind;
    let part =
        buffer(vm, f.buffer).bytes[f.offset + at * size..f.offset + (at + n) * size].to_vec();
    let kind_to = t.kind;
    for (i, c) in part.chunks_exact(size).enumerate() {
        let mut b = [0; 8];
        b[..size].copy_from_slice(c);
        let v = if kind.is_big() {
            None
        } else {
            Some(kind.read(vm, &b))
        };
        // The two big types have the same bytes.
        let b = match v {
            Some(v) => kind_to.write(vm, v)?,
            None => b,
        };
        put_bytes(vm, to, start + i, &b);
    }
    Ok(())
}

fn is_typed(vm: &Vm, v: Value) -> Option<ObjId> {
    v.as_obj()
        .filter(|&o| matches!(vm.heap.obj(o).kind, Kind::Typed(_)))
}

/// `ValidateTypedArray`: the array and its length.
fn valid(vm: &mut Vm, v: Value) -> Res<(ObjId, usize)> {
    let Some(o) = is_typed(vm, v) else {
        return vm.type_error("this is not a typed array");
    };
    match length(vm, o) {
        Some(n) => Ok((o, n)),
        None => vm.type_error("the buffer is detached or too small"),
    }
}

/// `TypedArrayCreateFromCtor`
fn create(vm: &mut Vm, class: Value, n: usize) -> Res<ObjId> {
    let v = vm.construct(class, &[Value::num(n as f64)], class)?;
    let (o, len) = valid(vm, v)?;
    if len < n {
        return vm.type_error("the new array is too short");
    }
    Ok(o)
}

fn species_of(vm: &mut Vm, o: ObjId) -> Res<Value> {
    let default = default_ctor(&vm.intr, view(vm, o).kind);
    let c = vm.get(o, Key::Str(vm.names.constructor))?;
    if c == Value::obj(default) && vm.heap.obj(vm.intr.typed_ctor).has(flag::LAZY) {
        return Ok(c);
    }
    promise::species_of(vm, c, default)
}

/// `TypedArraySpeciesCreate`
fn species(vm: &mut Vm, o: ObjId, n: usize) -> Res<ObjId> {
    let kind = view(vm, o).kind;
    let class = species_of(vm, o)?;
    let new = create(vm, class, n)?;
    check_content(vm, new, kind)?;
    Ok(new)
}

fn check_content(vm: &mut Vm, new: ObjId, kind: Elem) -> Res<()> {
    if view(vm, new).kind.is_big() != kind.is_big() {
        return vm.type_error("BigInt and number arrays cannot be mixed");
    }
    Ok(())
}

fn elem(vm: &mut Vm, o: ObjId, i: usize) -> Value {
    let v = get_elem(vm, o, i).unwrap_or(Value::UNDEFINED);
    if v.as_big().is_some() { vm.hold(v) } else { v }
}

fn function(vm: &mut Vm, a: &Args) -> Res<Value> {
    let f = vm.arg(a, 0);
    if !vm.is_callable(f) {
        return vm.type_error("the argument is not a function");
    }
    Ok(f)
}

/// Calls the function for each element until `stop` says so. Gives the place.
fn search(vm: &mut Vm, a: &Args, back: bool, wanted: bool) -> Res<Option<(usize, Value)>> {
    let (o, n) = valid(vm, a.this)?;
    let f = function(vm, a)?;
    let t = vm.arg(a, 1);
    let held = vm.temp.len();
    for i in 0..n {
        vm.temp.truncate(held);
        let i = if back { n - 1 - i } else { i };
        let v = elem(vm, o, i);
        vm.hold(v);
        let r = vm.call(f, t, &[v, Value::num(i as f64), a.this])?;
        if vm.to_bool(r) == wanted {
            return Ok(Some((i, v)));
        }
        vm.tick(1)?;
    }
    Ok(None)
}

fn index_result(r: Option<(usize, Value)>) -> Value {
    r.map_or(Value::int(-1), |r| Value::num(r.0 as f64))
}

fn reduce(vm: &mut Vm, a: &Args, back: bool) -> Res<Value> {
    let (o, n) = valid(vm, a.this)?;
    let f = function(vm, a)?;
    let mut acc = if a.len > 1 { Some(vm.arg(a, 1)) } else { None };
    let held = vm.temp.len();
    for i in 0..n {
        let i = if back { n - 1 - i } else { i };
        let v = elem(vm, o, i);
        let new = match acc {
            None => v,
            Some(x) => vm.call(f, Value::UNDEFINED, &[x, v, Value::num(i as f64), a.this])?,
        };
        vm.temp.truncate(held);
        acc = Some(vm.hold(new));
        vm.tick(1)?;
    }
    match acc {
        Some(v) => Ok(v),
        None => vm.type_error("reduce of an empty array without a start value"),
    }
}

/// `indexOf`, `lastIndexOf` and `includes`.
fn index_of(vm: &mut Vm, a: &Args, back: bool, includes: bool) -> Res<Value> {
    let (o, n) = valid(vm, a.this)?;
    let none = if includes {
        Value::FALSE
    } else {
        Value::int(-1)
    };
    if n == 0 {
        return Ok(none);
    }
    let (v, x) = (vm.arg(a, 0), vm.arg(a, 1));
    let len = n as f64;
    let from = if back {
        let x = if a.len > 1 { vm.to_integer(x)? } else { len };
        if x < 0.0 { len + x } else { x.min(len - 1.0) }
    } else {
        vm.relative(x, len, 0.0)?
    };
    if from < 0.0 {
        return Ok(none);
    }
    let mut i = from as usize;
    while i < n {
        let e = get_elem(vm, o, i);
        let same = match e {
            Some(e) if includes => vm.same_value_zero(e, v),
            Some(e) => vm.strict_eq(e, v),
            None => includes && v.is_undefined(),
        };
        if same {
            return Ok(if includes {
                Value::TRUE
            } else {
                Value::num(i as f64)
            });
        }
        vm.tick(1)?;
        if back {
            if i == 0 {
                break;
            }
            i -= 1;
        } else {
            i += 1;
        }
    }
    Ok(none)
}

fn compare_elems(vm: &mut Vm, x: Value, y: Value) -> Ordering {
    match (x.as_num(), y.as_num()) {
        // Smaller first, -0 before 0 and NaN last.
        (Some(x), Some(y)) => match (x.is_nan(), y.is_nan()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            _ => x.total_cmp(&y),
        },
        _ => match (x.as_big(), y.as_big()) {
            (Some(x), Some(y)) => vm.heap.get_big(x).cmp(vm.heap.get_big(y)),
            _ => Ordering::Equal,
        },
    }
}

fn sorted(vm: &mut Vm, o: ObjId, n: usize, f: Value) -> Res<Vec<Value>> {
    let mut all = Vec::with_capacity(n);
    for i in 0..n {
        all.push(elem(vm, o, i));
    }
    vm.tick(n * 2)?;
    if f.is_undefined() {
        all.sort_by(|&x, &y| compare_elems(vm, x, y));
        return Ok(all);
    }
    merge_sort(vm, all, |vm, x, y| {
        let held = vm.temp.len();
        let r = vm.call(f, Value::UNDEFINED, &[x, y])?;
        let n = vm.to_number(r)?;
        vm.temp.truncate(held);
        Ok(n.partial_cmp(&0.0).unwrap_or(Ordering::Equal))
    })
}

fn put_all(vm: &mut Vm, o: ObjId, all: Vec<Value>) -> Res<()> {
    let kind = view(vm, o).kind;
    for (i, v) in all.into_iter().enumerate() {
        let b = kind.write(vm, v)?;
        put_bytes(vm, o, i, &b);
    }
    Ok(())
}

/// A new array of the same type with its own buffer.
fn same_type(vm: &mut Vm, o: ObjId, n: usize) -> Res<ObjId> {
    let kind = view(vm, o).kind;
    fresh(vm, default_proto(&vm.intr, kind), kind, n)
}

pub(crate) const BASE_PROTO: &[Item] = &[
    constructor(|i| i.typed_ctor),
    getter("buffer", "get buffer", |vm, a| match is_typed(vm, a.this) {
        Some(o) => Ok(Value::obj(view(vm, o).buffer)),
        None => vm.type_error("this is not a typed array"),
    }),
    getter("byteLength", "get byteLength", |vm, a| {
        match is_typed(vm, a.this) {
            Some(o) => {
                let n = length(vm, o).unwrap_or(0) * view(vm, o).kind.size();
                Ok(Value::num(n as f64))
            }
            None => vm.type_error("this is not a typed array"),
        }
    }),
    getter("byteOffset", "get byteOffset", |vm, a| {
        match is_typed(vm, a.this) {
            Some(o) => {
                let at = if length(vm, o).is_some() {
                    view(vm, o).offset
                } else {
                    0
                };
                Ok(Value::num(at as f64))
            }
            None => vm.type_error("this is not a typed array"),
        }
    }),
    getter("length", "get length", |vm, a| match is_typed(vm, a.this) {
        Some(o) => Ok(Value::num(length(vm, o).unwrap_or(0) as f64)),
        None => vm.type_error("this is not a typed array"),
    }),
    Item::Get(
        Name::Sym(|s| s.to_string_tag),
        def("get [Symbol.toStringTag]", 0, |vm, a| {
            match is_typed(vm, a.this) {
                Some(o) => {
                    let name = NAMES[view(vm, o).kind as usize];
                    Ok(Value::str(vm.heap.intern(name)))
                }
                None => Ok(Value::UNDEFINED),
            }
        }),
        None,
    ),
    m("at", 1, |vm, a| {
        let (o, n) = valid(vm, a.this)?;
        let v = vm.arg(a, 0);
        let i = vm.to_integer(v)?;
        let i = if i < 0.0 { n as f64 + i } else { i };
        if i < 0.0 || i >= n as f64 {
            return Ok(Value::UNDEFINED);
        }
        Ok(elem(vm, o, i as usize))
    }),
    m("copyWithin", 2, |vm, a| {
        let (o, n) = valid(vm, a.this)?;
        let (t, x, y) = (vm.arg(a, 0), vm.arg(a, 1), vm.arg(a, 2));
        let len = n as f64;
        let (to, from, end) = (
            vm.relative(t, len, 0.0)?,
            vm.relative(x, len, 0.0)?,
            vm.relative(y, len, len)?,
        );
        let count = (end - from).min(len - to);
        if count > 0.0 {
            // The arguments may have made the buffer smaller.
            let (_, now) = valid(vm, a.this)?;
            let (to, from, count) = (to as usize, from as usize, count as usize);
            let count = count
                .min(now.saturating_sub(from))
                .min(now.saturating_sub(to));
            if count > 0 {
                copy_elems(vm, o, from, o, to, count)?;
            }
        }
        Ok(a.this)
    }),
    m("entries", 0, |vm, a| {
        let (o, _) = valid(vm, a.this)?;
        Ok(over_array(vm, o, 2))
    }),
    m("every", 1, |vm, a| {
        Ok(Value::bool(search(vm, a, false, false)?.is_none()))
    }),
    m("fill", 1, |vm, a| {
        let (o, n) = valid(vm, a.this)?;
        let (v, x, y) = (vm.arg(a, 0), vm.arg(a, 1), vm.arg(a, 2));
        let kind = view(vm, o).kind;
        let v = number_for(vm, kind, v)?;
        let len = n as f64;
        let (from, to) = (vm.relative(x, len, 0.0)?, vm.relative(y, len, len)?);
        let (_, now) = valid(vm, a.this)?;
        let b = kind.write(vm, v)?;
        vm.tick(n / 16)?;
        for i in from as usize..(to as usize).min(now) {
            put_bytes(vm, o, i, &b);
        }
        Ok(a.this)
    }),
    m("filter", 1, |vm, a| {
        let (o, n) = valid(vm, a.this)?;
        let f = function(vm, a)?;
        let t = vm.arg(a, 1);
        let mut kept = Vec::new();
        for i in 0..n {
            let v = elem(vm, o, i);
            let r = vm.call(f, t, &[v, Value::num(i as f64), a.this])?;
            if vm.to_bool(r) {
                kept.push(vm.hold(v));
            }
            vm.tick(1)?;
        }
        let new = species(vm, o, kept.len())?;
        for (i, v) in kept.into_iter().enumerate() {
            vm.put(new, Key::Index(i as u32), v)?;
        }
        Ok(Value::obj(new))
    }),
    m("find", 1, |vm, a| {
        Ok(search(vm, a, false, true)?.map_or(Value::UNDEFINED, |r| r.1))
    }),
    m("findIndex", 1, |vm, a| {
        search(vm, a, false, true).map(index_result)
    }),
    m("findLast", 1, |vm, a| {
        Ok(search(vm, a, true, true)?.map_or(Value::UNDEFINED, |r| r.1))
    }),
    m("findLastIndex", 1, |vm, a| {
        search(vm, a, true, true).map(index_result)
    }),
    m("forEach", 1, |vm, a| {
        let (o, n) = valid(vm, a.this)?;
        let f = function(vm, a)?;
        let t = vm.arg(a, 1);
        let held = vm.temp.len();
        for i in 0..n {
            vm.temp.truncate(held);
            let v = elem(vm, o, i);
            vm.call(f, t, &[v, Value::num(i as f64), a.this])?;
            vm.tick(1)?;
        }
        Ok(Value::UNDEFINED)
    }),
    m("includes", 1, |vm, a| index_of(vm, a, false, true)),
    m("indexOf", 1, |vm, a| index_of(vm, a, false, false)),
    m("join", 1, |vm, a| {
        let (o, n) = valid(vm, a.this)?;
        let s = vm.arg(a, 0);
        let by = if s.is_undefined() {
            vm.heap.unit(44)
        } else {
            vm.to_string(s)?
        };
        let mut out = Buf::new();
        for i in 0..n {
            if i > 0 {
                string::append(vm, &mut out, by)?;
            }
            let v = elem(vm, o, i);
            if !v.is_undefined() {
                let s = vm.to_string(v)?;
                string::append(vm, &mut out, s)?;
            }
        }
        string::give(vm, out)
    }),
    m("keys", 0, |vm, a| {
        let (o, _) = valid(vm, a.this)?;
        Ok(over_array(vm, o, 0))
    }),
    m("lastIndexOf", 1, |vm, a| index_of(vm, a, true, false)),
    m("map", 1, |vm, a| {
        let (o, n) = valid(vm, a.this)?;
        let f = function(vm, a)?;
        let t = vm.arg(a, 1);
        let new = species(vm, o, n)?;
        let held = vm.temp.len();
        for i in 0..n {
            vm.temp.truncate(held);
            let v = elem(vm, o, i);
            let r = vm.call(f, t, &[v, Value::num(i as f64), a.this])?;
            vm.put(new, Key::Index(i as u32), r)?;
            vm.tick(1)?;
        }
        Ok(Value::obj(new))
    }),
    m("reduce", 1, |vm, a| reduce(vm, a, false)),
    m("reduceRight", 1, |vm, a| reduce(vm, a, true)),
    m("reverse", 0, |vm, a| {
        let (o, n) = valid(vm, a.this)?;
        let mut all: Vec<Value> = (0..n).map(|i| elem(vm, o, i)).collect();
        all.reverse();
        vm.tick(n)?;
        put_all(vm, o, all)?;
        Ok(a.this)
    }),
    m("set", 1, set),
    m("slice", 2, |vm, a| {
        let (o, n) = valid(vm, a.this)?;
        let (x, y) = (vm.arg(a, 0), vm.arg(a, 1));
        let len = n as f64;
        let (from, to) = (vm.relative(x, len, 0.0)?, vm.relative(y, len, len)?);
        let count = (to - from).max(0.0) as usize;
        let new = species(vm, o, count)?;
        if count > 0 {
            let (_, now) = valid(vm, a.this)?;
            let from = from as usize;
            let end = (to as usize).min(now);
            let count = end.saturating_sub(from);
            if count == 0 {
                // The array became smaller meanwhile.
            } else if view(vm, o).kind == view(vm, new).kind {
                copy_bytewise(vm, o, from, new, count);
            } else {
                for i in 0..count {
                    let v = elem(vm, o, from + i);
                    vm.put(new, Key::Index(i as u32), v)?;
                }
            }
        }
        Ok(Value::obj(new))
    }),
    m("some", 1, |vm, a| {
        Ok(Value::bool(search(vm, a, false, true)?.is_some()))
    }),
    m("sort", 1, |vm, a| {
        let f = compare_function(vm, a)?;
        let (o, n) = valid(vm, a.this)?;
        let all = sorted(vm, o, n, f)?;
        put_all(vm, o, all)?;
        Ok(a.this)
    }),
    m("subarray", 2, |vm, a| {
        let Some(o) = is_typed(vm, a.this) else {
            return vm.type_error("this is not a typed array");
        };
        let len = length(vm, o).unwrap_or(0) as f64;
        let (x, y) = (vm.arg(a, 0), vm.arg(a, 1));
        let from = vm.relative(x, len, 0.0)?;
        let follows = view(vm, o).length.is_none() && y.is_undefined();
        let to = vm.relative(y, len, len)?;
        let v = view(vm, o);
        let (kind, b) = (v.kind, v.buffer);
        let start = v.offset + from as usize * kind.size();
        let class = species_of(vm, o)?;
        let mut args = vec![Value::obj(b), Value::num(start as f64)];
        if !follows {
            args.push(Value::num((to - from).max(0.0)));
        }
        let new = vm.construct(class, &args, class)?;
        let (new, _) = valid(vm, new)?;
        check_content(vm, new, kind)?;
        Ok(Value::obj(new))
    }),
    m("toLocaleString", 0, |vm, a| {
        let (o, n) = valid(vm, a.this)?;
        let mut out = Buf::new();
        let comma = vm.heap.unit(44);
        for i in 0..n {
            if i > 0 {
                string::append(vm, &mut out, comma)?;
            }
            let v = elem(vm, o, i);
            if !v.is_undefined() {
                let key = vm.heap.key("toLocaleString");
                let s = vm.invoke_method(v, key, &[])?;
                let s = vm.to_string(s)?;
                string::append(vm, &mut out, s)?;
            }
        }
        string::give(vm, out)
    }),
    m("toReversed", 0, |vm, a| {
        let (o, n) = valid(vm, a.this)?;
        let new = same_type(vm, o, n)?;
        let mut all: Vec<Value> = (0..n).map(|i| elem(vm, o, i)).collect();
        all.reverse();
        put_all(vm, new, all)?;
        Ok(Value::obj(new))
    }),
    m("toSorted", 1, |vm, a| {
        let f = compare_function(vm, a)?;
        let (o, n) = valid(vm, a.this)?;
        let new = same_type(vm, o, n)?;
        let all = sorted(vm, o, n, f)?;
        put_all(vm, new, all)?;
        Ok(Value::obj(new))
    }),
    // The same function as for arrays.
    Item::OfArray("toString"),
    Item::Known(Name::Text("values"), |i| i.typed_values, attr::HIDDEN),
    Item::Known(Name::Sym(|s| s.iterator), |i| i.typed_values, attr::HIDDEN),
    m("with", 2, |vm, a| {
        let (o, n) = valid(vm, a.this)?;
        let (x, v) = (vm.arg(a, 0), vm.arg(a, 1));
        let i = vm.to_integer(x)?;
        let i = if i < 0.0 { n as f64 + i } else { i };
        let kind = view(vm, o).kind;
        let v = number_for(vm, kind, v)?;
        let now = length(vm, o).unwrap_or(0);
        if i < 0.0 || i >= now as f64 {
            return vm.range_error("the index is outside the array");
        }
        let new = same_type(vm, o, n)?;
        for k in 0..n {
            let v = if k == i as usize { v } else { elem(vm, o, k) };
            let b = kind.write(vm, v)?;
            put_bytes(vm, new, k, &b);
        }
        Ok(Value::obj(new))
    }),
];

pub(crate) static VALUES: NativeDef = def("values", 0, |vm, a| {
    let (o, _) = valid(vm, a.this)?;
    Ok(over_array(vm, o, 1))
});

/// Copies byte by byte from the start, as `slice` has to if both use one buffer.
fn copy_bytewise(vm: &mut Vm, from: ObjId, at: usize, to: ObjId, n: usize) {
    let (f, t) = (view(vm, from), view(vm, to));
    let size = f.kind.size();
    let (fb, fo, tb, to_at) = (f.buffer, f.offset + at * size, t.buffer, t.offset);
    let room = buffer(vm, tb).bytes.len().saturating_sub(to_at);
    let n = (n * size).min(room);
    if fb != tb {
        let part = buffer(vm, fb).bytes[fo..fo + n].to_vec();
        buffer_mut(vm, tb).bytes[to_at..to_at + n].copy_from_slice(&part);
        return;
    }
    let b = &mut buffer_mut(vm, tb).bytes;
    for i in 0..n {
        b[to_at + i] = b[fo + i];
    }
}

fn set(vm: &mut Vm, a: &Args) -> Res<Value> {
    let Some(o) = is_typed(vm, a.this) else {
        return vm.type_error("this is not a typed array");
    };
    let (from, x) = (vm.arg(a, 0), vm.arg(a, 1));
    let at = vm.to_integer(x)?;
    if at < 0.0 {
        return vm.range_error("the place is negative");
    }
    let (_, room) = valid(vm, a.this)?;
    if let Some(f) = is_typed(vm, from) {
        let (_, n) = valid(vm, from)?;
        if view(vm, f).kind.is_big() != view(vm, o).kind.is_big() {
            return vm.type_error("BigInt and number arrays cannot be mixed");
        }
        if n as f64 + at > room as f64 {
            return vm.range_error("the values do not fit");
        }
        copy_elems(vm, f, 0, o, at as usize, n)?;
        return Ok(Value::UNDEFINED);
    }
    let f = vm.to_object(from)?;
    let n = vm.length_of(f)?;
    if n + at > room as f64 {
        return vm.range_error("the values do not fit");
    }
    for i in 0..n as usize {
        let v = vm.get(f, Key::Index(i as u32))?;
        let k = Key::Index((at as usize + i) as u32);
        set_elem(vm, o, k, v)?;
        vm.tick(1)?;
    }
    Ok(Value::UNDEFINED)
}

fn from(vm: &mut Vm, a: &Args) -> Res<Value> {
    let (items, f, t) = (vm.arg(a, 0), vm.arg(a, 1), vm.arg(a, 2));
    if !vm.is_constructor(a.this) {
        return vm.type_error("this is not a constructor");
    }
    if !f.is_undefined() && !vm.is_callable(f) {
        return vm.type_error("the second argument is not a function");
    }
    let method = vm.get_method(items, Key::Sym(vm.syms.iterator))?;
    let mut list = None;
    let mut source = ObjId::NONE;
    let n = if method.is_undefined() {
        source = vm.to_object(items)?;
        vm.length_of(source)? as usize
    } else {
        let (iter, next) = vm.iterator_by(items, method)?;
        vm.temp.extend([iter, next]);
        let mut all = Vec::new();
        vm.each_next(iter, next, |vm, v| {
            vm.hold(v);
            all.push(v);
            vm.reserve(all.len() * 16)
        })?;
        let n = all.len();
        list = Some(all);
        n
    };
    let o = create(vm, a.this, n)?;
    for i in 0..n {
        let mut v = match &list {
            Some(l) => l[i],
            None => vm.get(source, Key::Index(i as u32))?,
        };
        if !f.is_undefined() {
            v = vm.call(f, t, &[v, Value::num(i as f64)])?;
        }
        vm.put(o, Key::Index(i as u32), v)?;
        vm.tick(1)?;
    }
    Ok(Value::obj(o))
}
