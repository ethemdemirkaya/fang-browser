//! `Array`

use super::iterator::over_array;
use super::object::is_array;
use super::*;
use crate::string::Buf;
use crate::vm::{Args, Res};
use std::cmp::Ordering;

pub(crate) const CTOR: NativeDef = ctor("Array", 1, |vm, a| {
    let nt = if a.new_target.is_undefined() {
        Value::obj(a.callee)
    } else {
        a.new_target
    };
    let proto = vm.proto_for(nt, |i| i.array_proto)?;
    let items = if a.len == 1 && vm.arg(a, 0).is_number() {
        Vec::new()
    } else {
        vm.args(a).to_vec()
    };
    let o = vm.array(items);
    if proto != vm.intr.array_proto {
        vm.set_proto_of(o, proto)?;
    }
    if a.len == 1
        && let Some(n) = vm.arg(a, 0).as_num()
    {
        if n != n as u32 as f64 {
            return vm.range_error("invalid array length");
        }
        vm.heap.obj_mut(o).length = n as u32;
    }
    Ok(Value::obj(o))
});

pub(crate) const STATICS: &[Item] = &[
    m("from", 1, from),
    m("fromAsync", 1, from_async),
    m("isArray", 1, |vm, a| {
        let v = vm.arg(a, 0);
        is_array(vm, v).map(Value::bool)
    }),
    m("of", 0, |vm, a| {
        let o = make_by(vm, a.this, Some(a.len as f64))?;
        for i in 0..a.len {
            let v = vm.arg(a, i);
            vm.create(o, Key::Index(i as u32), v)?;
        }
        set_len(vm, o, a.len as f64)?;
        Ok(Value::obj(o))
    }),
    prototype(|i| i.array_proto),
    SPECIES,
];

pub(crate) static VALUES: NativeDef = def("values", 0, |vm, a| {
    let o = vm.to_object(a.this)?;
    Ok(over_array(vm, o, 1))
});

pub(crate) const PROTO: &[Item] = &[
    constructor(|i| i.array_ctor),
    m("at", 1, |vm, a| {
        let (o, n) = this(vm, a)?;
        let v = vm.arg(a, 0);
        let i = vm.to_integer(v)?;
        let i = if i < 0.0 { n + i } else { i };
        if i < 0.0 || i >= n {
            return Ok(Value::UNDEFINED);
        }
        get(vm, o, i)
    }),
    m("concat", 1, concat),
    m("copyWithin", 2, copy_within),
    m("entries", 0, |vm, a| {
        let o = vm.to_object(a.this)?;
        Ok(over_array(vm, o, 2))
    }),
    m("every", 1, |vm, a| Ok(Value::bool(!any(vm, a, false)?))),
    m("fill", 1, |vm, a| {
        let (o, n) = this(vm, a)?;
        let (v, x, y) = (vm.arg(a, 0), vm.arg(a, 1), vm.arg(a, 2));
        let (mut i, end) = (vm.relative(x, n, 0.0)?, vm.relative(y, n, n)?);
        while i < end {
            let k = vm.index_key(i);
            vm.put(o, k, v)?;
            vm.tick(1)?;
            i += 1.0;
        }
        Ok(Value::obj(o))
    }),
    m("filter", 1, filter),
    m("find", 1, |vm, a| find(vm, a, false, false)),
    m("findIndex", 1, |vm, a| find(vm, a, false, true)),
    m("findLast", 1, |vm, a| find(vm, a, true, false)),
    m("findLastIndex", 1, |vm, a| find(vm, a, true, true)),
    m("flat", 0, |vm, a| {
        let (o, n) = this(vm, a)?;
        let d = vm.arg(a, 0);
        let depth = if d.is_undefined() {
            1.0
        } else {
            vm.to_integer(d)?
        };
        let out = species(vm, o, 0.0)?;
        flatten(vm, out, o, n, 0.0, depth, None)?;
        Ok(Value::obj(out))
    }),
    m("flatMap", 1, |vm, a| {
        let (o, n) = this(vm, a)?;
        let f = function(vm, a)?;
        let this = vm.arg(a, 1);
        let out = species(vm, o, 0.0)?;
        flatten(vm, out, o, n, 0.0, 1.0, Some((f, this)))?;
        Ok(Value::obj(out))
    }),
    m("forEach", 1, |vm, a| {
        let (o, n) = this(vm, a)?;
        let f = function(vm, a)?;
        let t = vm.arg(a, 1);
        walk(vm, o, n, |vm, i, v| {
            vm.call(f, t, &[v, Value::num(i), Value::obj(o)])?;
            Ok(true)
        })?;
        Ok(Value::UNDEFINED)
    }),
    m("includes", 1, |vm, a| {
        let (o, n) = this(vm, a)?;
        if n == 0.0 {
            return Ok(Value::FALSE);
        }
        let (v, x) = (vm.arg(a, 0), vm.arg(a, 1));
        let mut i = vm.relative(x, n, 0.0)?;
        while i < n {
            let e = get(vm, o, i)?;
            if vm.same_value_zero(e, v) {
                return Ok(Value::TRUE);
            }
            vm.tick(1)?;
            i += 1.0;
        }
        Ok(Value::FALSE)
    }),
    m("indexOf", 1, |vm, a| {
        let (o, n) = this(vm, a)?;
        if n == 0.0 {
            return Ok(Value::int(-1));
        }
        let (v, x) = (vm.arg(a, 0), vm.arg(a, 1));
        let mut i = vm.relative(x, n, 0.0)?;
        while i < n {
            if let Some(e) = get_if(vm, o, i)?
                && vm.strict_eq(e, v)
            {
                return Ok(Value::num(i));
            }
            vm.tick(1)?;
            i += 1.0;
        }
        Ok(Value::int(-1))
    }),
    m("join", 1, |vm, a| {
        let (o, n) = this(vm, a)?;
        let s = vm.arg(a, 0);
        let s = if s.is_undefined() {
            vm.heap.unit(44)
        } else {
            vm.to_string(s)?
        };
        join(vm, o, n, s, false)
    }),
    m("keys", 0, |vm, a| {
        let o = vm.to_object(a.this)?;
        Ok(over_array(vm, o, 0))
    }),
    m("lastIndexOf", 1, |vm, a| {
        let (o, n) = this(vm, a)?;
        if n == 0.0 {
            return Ok(Value::int(-1));
        }
        let v = vm.arg(a, 0);
        let mut i = n - 1.0;
        if a.len > 1 {
            let x = vm.arg(a, 1);
            let x = vm.to_integer(x)?;
            i = if x < 0.0 { n + x } else { x.min(n - 1.0) };
        }
        while i >= 0.0 {
            if let Some(e) = get_if(vm, o, i)?
                && vm.strict_eq(e, v)
            {
                return Ok(Value::num(i));
            }
            vm.tick(1)?;
            i -= 1.0;
        }
        Ok(Value::int(-1))
    }),
    m("map", 1, |vm, a| {
        let (o, n) = this(vm, a)?;
        let f = function(vm, a)?;
        let t = vm.arg(a, 1);
        let out = species(vm, o, n)?;
        walk(vm, o, n, |vm, i, v| {
            let r = vm.call(f, t, &[v, Value::num(i), Value::obj(o)])?;
            let k = vm.index_key(i);
            vm.create(out, k, r)?;
            Ok(true)
        })?;
        Ok(Value::obj(out))
    }),
    m("pop", 0, |vm, a| {
        let (o, n) = this(vm, a)?;
        if n == 0.0 {
            set_len(vm, o, 0.0)?;
            return Ok(Value::UNDEFINED);
        }
        let k = vm.index_key(n - 1.0);
        let v = vm.get(o, k)?;
        remove(vm, o, k)?;
        set_len(vm, o, n - 1.0)?;
        Ok(v)
    }),
    m("push", 1, |vm, a| {
        if let Some(o) = a.this.as_obj()
            && open_ended(vm, o)
        {
            for i in 0..a.len {
                let v = vm.arg(a, i);
                vm.push_elem(a.this, v);
            }
            return Ok(Value::num(vm.heap.obj(o).length as f64));
        }
        let (o, n) = this(vm, a)?;
        if n + a.len as f64 > MAX_LENGTH {
            return vm.type_error("the array is too long");
        }
        for i in 0..a.len {
            let v = vm.arg(a, i);
            let k = vm.index_key(n + i as f64);
            vm.put(o, k, v)?;
        }
        set_len(vm, o, n + a.len as f64)?;
        Ok(Value::num(n + a.len as f64))
    }),
    m("reduce", 1, |vm, a| reduce(vm, a, false)),
    m("reduceRight", 1, |vm, a| reduce(vm, a, true)),
    m("reverse", 0, |vm, a| {
        let (o, n) = this(vm, a)?;
        if plain(vm, o)
            && let Some(Elems::Dense(v)) = vm.heap.obj_mut(o).elems.as_deref_mut()
        {
            v.reverse();
            return Ok(Value::obj(o));
        }
        let mut i = 0.0;
        while i < (n / 2.0).floor() {
            let j = n - 1.0 - i;
            let x = get_if(vm, o, i)?;
            let y = get_if(vm, o, j)?;
            let (ki, kj) = (vm.index_key(i), vm.index_key(j));
            match y {
                Some(y) => vm.put(o, ki, y)?,
                None if x.is_some() => remove(vm, o, ki)?,
                None => {}
            }
            match x {
                Some(x) => vm.put(o, kj, x)?,
                None if y.is_some() => remove(vm, o, kj)?,
                None => {}
            }
            vm.tick(1)?;
            i += 1.0;
        }
        Ok(Value::obj(o))
    }),
    m("shift", 0, |vm, a| {
        let (o, n) = this(vm, a)?;
        if n == 0.0 {
            set_len(vm, o, 0.0)?;
            return Ok(Value::UNDEFINED);
        }
        // Holes move along, as they should.
        if open_ended(vm, o)
            && let Some(Elems::Dense(v)) = vm.heap.obj_mut(o).elems.as_deref_mut()
        {
            let r = match v.remove(0) {
                Value::EMPTY => Value::UNDEFINED,
                v => v,
            };
            vm.heap.obj_mut(o).length -= 1;
            vm.tick(n as usize / 64)?;
            return Ok(r);
        }
        let first = get(vm, o, 0.0)?;
        shift(vm, o, 1.0, n, -1.0)?;
        let k = vm.index_key(n - 1.0);
        remove(vm, o, k)?;
        set_len(vm, o, n - 1.0)?;
        Ok(first)
    }),
    m("slice", 2, |vm, a| {
        let (o, n) = this(vm, a)?;
        let (x, y) = (vm.arg(a, 0), vm.arg(a, 1));
        let (mut i, end) = (vm.relative(x, n, 0.0)?, vm.relative(y, n, n)?);
        let count = (end - i).max(0.0);
        let out = species(vm, o, count)?;
        let mut to = 0.0;
        while i < end {
            if let Some(v) = get_if(vm, o, i)? {
                let k = vm.index_key(to);
                vm.create(out, k, v)?;
            }
            vm.tick(1)?;
            i += 1.0;
            to += 1.0;
        }
        set_len(vm, out, to)?;
        Ok(Value::obj(out))
    }),
    m("some", 1, |vm, a| any(vm, a, true).map(Value::bool)),
    m("sort", 1, |vm, a| {
        let f = compare_function(vm, a)?;
        let (o, n) = this(vm, a)?;
        if n < 2.0 {
            return Ok(Value::obj(o));
        }
        let mut all = Vec::new();
        let held = vm.array(Vec::new());
        walk(vm, o, n, |vm, _, v| {
            all.push(v);
            // Kept here until the end, because `walk` lets go what it holds.
            vm.push_elem(Value::obj(held), v);
            Ok(true)
        })?;
        let count = all.len();
        let all = sort(vm, all, f)?;
        for (i, v) in all.into_iter().enumerate() {
            vm.put(o, Key::Index(i as u32), v)?;
        }
        let mut i = count as f64;
        let is_proxy = matches!(vm.heap.obj(o).kind, Kind::Proxy(_));
        while i < n {
            let k = vm.index_key(i);
            // Only a proxy can see whether something that is not there gets deleted.
            if is_proxy || vm.has_own(o, k)? {
                remove(vm, o, k)?;
            }
            vm.tick(1)?;
            i += 1.0;
        }
        Ok(Value::obj(o))
    }),
    m("splice", 2, splice),
    m("toLocaleString", 0, |vm, a| {
        let (o, n) = this(vm, a)?;
        let comma = vm.heap.unit(44);
        join(vm, o, n, comma, true)
    }),
    m("toReversed", 0, |vm, a| {
        let (o, n) = this(vm, a)?;
        check_size(vm, n)?;
        let mut all = Vec::with_capacity(n as usize);
        for i in (0..n as u32).rev() {
            all.push(get(vm, o, i as f64)?);
            vm.tick(1)?;
        }
        Ok(Value::obj(vm.array(all)))
    }),
    m("toSorted", 1, |vm, a| {
        let f = compare_function(vm, a)?;
        let (o, n) = this(vm, a)?;
        let all = copy(vm, o, n)?;
        let all = sort(vm, all, f)?;
        Ok(Value::obj(vm.array(all)))
    }),
    m("toSpliced", 2, |vm, a| {
        let (o, n) = this(vm, a)?;
        let (x, c) = (vm.arg(a, 0), vm.arg(a, 1));
        let start = vm.relative(x, n, 0.0)?;
        let skip = match a.len {
            0 => 0.0,
            1 => n - start,
            _ => vm.to_integer(c)?.clamp(0.0, n - start),
        };
        let more = a.len.saturating_sub(2) as f64;
        if n + more - skip > MAX_LENGTH {
            return vm.type_error("the array is too long");
        }
        check_size(vm, n + more - skip)?;
        let mut all = Vec::new();
        for i in 0..start as usize {
            all.push(get(vm, o, i as f64)?);
        }
        all.extend(vm.args(a).iter().skip(2));
        let mut i = start + skip;
        while i < n {
            all.push(get(vm, o, i)?);
            i += 1.0;
        }
        Ok(Value::obj(vm.array(all)))
    }),
    m("toString", 0, |vm, a| {
        let o = vm.to_object(a.this)?;
        let f = vm.get(o, Key::Str(vm.names.join))?;
        if vm.is_callable(f) {
            return vm.call(f, Value::obj(o), &[]);
        }
        let a = Args {
            this: Value::obj(o),
            ..*a
        };
        object::to_string(vm, &a)
    }),
    m("unshift", 1, |vm, a| {
        let (o, n) = this(vm, a)?;
        let more = a.len as f64;
        if a.len > 0 {
            if n + more > MAX_LENGTH {
                return vm.type_error("the array is too long");
            }
            let new = vm.args(a).to_vec();
            if plain(vm, o)
                && let Some(Elems::Dense(v)) = vm.heap.obj_mut(o).elems.as_deref_mut()
            {
                v.splice(0..0, new);
                vm.heap.obj_mut(o).length += a.len as u32;
                vm.heap.bytes += a.len * 8;
                vm.tick(n as usize / 64)?;
                return Ok(Value::num(n + more));
            }
            shift(vm, o, 0.0, n, more)?;
            for (i, v) in new.into_iter().enumerate() {
                vm.put(o, Key::Index(i as u32), v)?;
            }
        }
        set_len(vm, o, n + more)?;
        Ok(Value::num(n + more))
    }),
    Item::Known(Name::Text("values"), |i| i.array_values, attr::HIDDEN),
    m("with", 2, |vm, a| {
        let (o, n) = this(vm, a)?;
        let (x, v) = (vm.arg(a, 0), vm.arg(a, 1));
        let i = vm.to_integer(x)?;
        let i = if i < 0.0 { n + i } else { i };
        if i < 0.0 || i >= n {
            return vm.range_error("the index is outside the array");
        }
        check_size(vm, n)?;
        let mut all = Vec::with_capacity(n as usize);
        for k in 0..n as u32 {
            all.push(if k as f64 == i {
                v
            } else {
                get(vm, o, k as f64)?
            });
            vm.tick(1)?;
        }
        Ok(Value::obj(vm.array(all)))
    }),
    Item::Known(Name::Sym(|s| s.iterator), |i| i.array_values, attr::HIDDEN),
    Item::Unscopables,
];

/// Names that `with` does not look for in arrays.
pub(crate) const UNSCOPABLES: &[&str] = &[
    "at",
    "copyWithin",
    "entries",
    "fill",
    "find",
    "findIndex",
    "findLast",
    "findLastIndex",
    "flat",
    "flatMap",
    "includes",
    "keys",
    "toReversed",
    "toSorted",
    "toSpliced",
    "values",
];

const MAX_LENGTH: f64 = 9007199254740991.0;

/// The object a method was called on and its length.
fn this(vm: &mut Vm, a: &Args) -> Res<(ObjId, f64)> {
    let o = vm.to_object(a.this)?;
    let n = vm.length_of(o)?;
    Ok((o, n))
}

fn function(vm: &mut Vm, a: &Args) -> Res<Value> {
    let f = vm.arg(a, 0);
    if !vm.is_callable(f) {
        let what = vm.describe(f);
        return vm.type_error(&format!("{what} is not a function"));
    }
    Ok(f)
}

/// An array that can be changed directly: no holes and nothing forbidden. This looks at all
/// elements.
fn plain(vm: &Vm, o: ObjId) -> bool {
    open_ended(vm, o)
        && match vm.heap.obj(o).elems.as_deref() {
            Some(Elems::Dense(v)) => !v.iter().any(|v| v.is_empty()),
            _ => true,
        }
}

/// An array that can take more elements at its end.
fn open_ended(vm: &Vm, o: ObjId) -> bool {
    let x = vm.heap.obj(o);
    let free = x.flags & (flag::NO_NEW | flag::FIXED_LENGTH | flag::FROZEN | flag::SEALED) == 0;
    matches!(x.kind, Kind::Array)
        && free
        && !vm.heap.proto_elems
        && match x.elems.as_deref() {
            None => x.length == 0,
            Some(Elems::Dense(v)) => v.len() == x.length as usize,
            _ => false,
        }
}

fn get(vm: &mut Vm, o: ObjId, i: f64) -> Res<Value> {
    if let Some(d) = vm.dense(o)
        && let Some(&v) = d.get(i as usize)
        && !v.is_empty()
    {
        // The script may take it out of the array before it is used.
        return Ok(vm.hold(v));
    }
    let k = vm.index_key(i);
    vm.get(o, k)
}

/// The value at a place, or nothing for a hole.
fn get_if(vm: &mut Vm, o: ObjId, i: f64) -> Res<Option<Value>> {
    if let Some(d) = vm.dense(o)
        && let Some(&v) = d.get(i as usize)
        && !v.is_empty()
    {
        return Ok(Some(vm.hold(v)));
    }
    let k = vm.index_key(i);
    if vm.has(o, k)? {
        vm.get(o, k).map(Some)
    } else {
        Ok(None)
    }
}

fn set_len(vm: &mut Vm, o: ObjId, n: f64) -> Res<()> {
    vm.put(o, Key::Str(vm.names.length), Value::num(n))
}

fn remove(vm: &mut Vm, o: ObjId, k: Key) -> Res<()> {
    if !vm.delete(o, k)? {
        let name = vm.key_text(k);
        return vm.type_error(&format!("cannot delete property '{name}'"));
    }
    Ok(())
}

/// Calls `f` for each place that is not a hole, until it gives false.
fn walk(
    vm: &mut Vm,
    o: ObjId,
    n: f64,
    mut f: impl FnMut(&mut Vm, f64, Value) -> Res<bool>,
) -> Res<()> {
    let held = vm.temp.len();
    let mut i = 0.0;
    while i < n {
        if let Some(v) = get_if(vm, o, i)?
            && !f(vm, i, v)?
        {
            return Ok(());
        }
        // Nothing of one step is needed in the next.
        vm.temp.truncate(held);
        vm.tick(1)?;
        i += 1.0;
    }
    Ok(())
}

fn check_size(vm: &mut Vm, n: f64) -> Res<()> {
    if n > u32::MAX as f64 {
        return vm.range_error("invalid array length");
    }
    vm.reserve(n as usize * 8)
}

/// All values as a new list, with undefined for holes.
fn copy(vm: &mut Vm, o: ObjId, n: f64) -> Res<Vec<Value>> {
    check_size(vm, n)?;
    let mut all = Vec::with_capacity(n as usize);
    for i in 0..n as u32 {
        let v = get(vm, o, i as f64)?;
        all.push(vm.hold(v));
        vm.tick(1)?;
    }
    Ok(all)
}

/// A new array-like object made by `class`, or a normal array.
fn make_by(vm: &mut Vm, class: Value, n: Option<f64>) -> Res<ObjId> {
    if class == Value::obj(vm.intr.array_ctor) || !vm.is_constructor(class) {
        return Ok(vm.array(Vec::new()));
    }
    let arg = n.map(Value::num);
    let v = vm.construct(class, arg.as_slice(), class)?;
    vm.to_object(v)
}

/// `ArraySpeciesCreate`
pub(crate) fn species(vm: &mut Vm, o: ObjId, n: f64) -> Res<ObjId> {
    let mut class = Value::UNDEFINED;
    if is_array(vm, Value::obj(o))? {
        class = vm.get(o, Key::Str(vm.names.constructor))?;
        if let Some(c) = class.as_obj() {
            if class == Value::obj(vm.intr.array_ctor) && vm.heap.obj(c).has(flag::LAZY) {
                class = Value::UNDEFINED;
            } else {
                class = vm.get(c, Key::Sym(vm.syms.species))?;
                if class.is_null() {
                    class = Value::UNDEFINED;
                }
            }
        }
    }
    if class.is_undefined() || class == Value::obj(vm.intr.array_ctor) {
        if n > u32::MAX as f64 {
            return vm.range_error("invalid array length");
        }
        let a = vm.array(Vec::new());
        vm.heap.obj_mut(a).length = n as u32;
        return Ok(a);
    }
    if !vm.is_constructor(class) {
        return vm.type_error("the species is not a constructor");
    }
    let v = vm.construct(class, &[Value::num(n)], class)?;
    vm.this_obj(v)
}

fn concat(vm: &mut Vm, a: &Args) -> Res<Value> {
    let o = vm.to_object(a.this)?;
    let out = species(vm, o, 0.0)?;
    let mut n = 0.0;
    for i in 0..=a.len {
        let v = if i == 0 {
            Value::obj(o)
        } else {
            vm.arg(a, i - 1)
        };
        match v.as_obj() {
            Some(from) if can_spread(vm, v)? => {
                let len = vm.length_of(from)?;
                if n + len > MAX_LENGTH {
                    return vm.type_error("the array is too long");
                }
                walk(vm, from, len, |vm, i, v| {
                    let k = vm.index_key(n + i);
                    vm.create(out, k, v)?;
                    Ok(true)
                })?;
                n += len;
            }
            _ => {
                if n >= MAX_LENGTH {
                    return vm.type_error("the array is too long");
                }
                let k = vm.index_key(n);
                vm.create(out, k, v)?;
                n += 1.0;
            }
        }
    }
    set_len(vm, out, n)?;
    Ok(Value::obj(out))
}

/// Does `concat` add the elements or the object itself?
fn can_spread(vm: &mut Vm, v: Value) -> Res<bool> {
    let Some(o) = v.as_obj() else {
        return Ok(false);
    };
    let s = vm.get(o, Key::Sym(vm.syms.is_concat_spreadable))?;
    if !s.is_undefined() {
        return Ok(vm.to_bool(s));
    }
    is_array(vm, v)
}

/// Moves the elements `from..end` by some places and leaves holes where they were.
fn shift(vm: &mut Vm, o: ObjId, from: f64, end: f64, by: f64) -> Res<()> {
    let n = end - from;
    let mut i = 0.0;
    while i < n {
        // Go in the direction that does not overwrite what is still needed.
        let at = if by < 0.0 { from + i } else { end - 1.0 - i };
        let k = vm.index_key(at + by);
        match get_if(vm, o, at)? {
            Some(v) => vm.put(o, k, v)?,
            None => remove(vm, o, k)?,
        }
        vm.tick(1)?;
        i += 1.0;
    }
    Ok(())
}

fn copy_within(vm: &mut Vm, a: &Args) -> Res<Value> {
    let (o, n) = this(vm, a)?;
    let (t, x, y) = (vm.arg(a, 0), vm.arg(a, 1), vm.arg(a, 2));
    let (to, from, end) = (
        vm.relative(t, n, 0.0)?,
        vm.relative(x, n, 0.0)?,
        vm.relative(y, n, n)?,
    );
    let count = (end - from).min(n - to);
    if count > 0.0 {
        shift(vm, o, from, from + count, to - from)?;
    }
    Ok(Value::obj(o))
}

/// Does the function give `wanted` for some value?
fn any(vm: &mut Vm, a: &Args, wanted: bool) -> Res<bool> {
    let (o, n) = this(vm, a)?;
    let f = function(vm, a)?;
    let t = vm.arg(a, 1);
    let mut found = false;
    walk(vm, o, n, |vm, i, v| {
        let r = vm.call(f, t, &[v, Value::num(i), Value::obj(o)])?;
        found = vm.to_bool(r) == wanted;
        Ok(!found)
    })?;
    Ok(found)
}

fn find(vm: &mut Vm, a: &Args, back: bool, want_index: bool) -> Res<Value> {
    let (o, n) = this(vm, a)?;
    let f = function(vm, a)?;
    let t = vm.arg(a, 1);
    let held = vm.temp.len();
    let mut i = 0.0;
    while i < n {
        vm.temp.truncate(held);
        let at = if back { n - 1.0 - i } else { i };
        let v = get(vm, o, at)?;
        vm.hold(v);
        let r = vm.call(f, t, &[v, Value::num(at), Value::obj(o)])?;
        if vm.to_bool(r) {
            return Ok(if want_index { Value::num(at) } else { v });
        }
        vm.tick(1)?;
        i += 1.0;
    }
    Ok(if want_index {
        Value::int(-1)
    } else {
        Value::UNDEFINED
    })
}

fn filter(vm: &mut Vm, a: &Args) -> Res<Value> {
    let (o, n) = this(vm, a)?;
    let f = function(vm, a)?;
    let t = vm.arg(a, 1);
    let out = species(vm, o, 0.0)?;
    let mut to = 0;
    walk(vm, o, n, |vm, i, v| {
        vm.hold(v);
        let r = vm.call(f, t, &[v, Value::num(i), Value::obj(o)])?;
        if vm.to_bool(r) {
            vm.create(out, Key::Index(to), v)?;
            to += 1;
        }
        Ok(true)
    })?;
    Ok(Value::obj(out))
}

/// `FlattenIntoArray`. Gives the next free place.
fn flatten(
    vm: &mut Vm,
    out: ObjId,
    o: ObjId,
    n: f64,
    mut to: f64,
    depth: f64,
    f: Option<(Value, Value)>,
) -> Res<f64> {
    if !vm.native_stack.ok() {
        return vm.range_error("too deeply nested");
    }
    let held = vm.temp.len();
    let mut i = 0.0;
    while i < n {
        vm.temp.truncate(held);
        if let Some(mut v) = get_if(vm, o, i)? {
            if let Some((f, t)) = f {
                v = vm.call(f, t, &[v, Value::num(i), Value::obj(o)])?;
            }
            match v.as_obj() {
                Some(inner) if depth > 0.0 && is_array(vm, v)? => {
                    let len = vm.length_of(inner)?;
                    to = flatten(vm, out, inner, len, to, depth - 1.0, None)?;
                }
                _ => {
                    let k = vm.index_key(to);
                    vm.create(out, k, v)?;
                    to += 1.0;
                }
            }
        }
        vm.tick(1)?;
        i += 1.0;
    }
    Ok(to)
}

fn join(vm: &mut Vm, o: ObjId, n: f64, by: StrId, local: bool) -> Res<Value> {
    // An array inside itself gives nothing instead of going on forever.
    if vm.joining.contains(&o) {
        return Ok(Value::str(vm.heap.empty));
    }
    vm.joining.push(o);
    vm.temp.push(Value::str(by));
    let r = join_all(vm, o, n, by, local);
    vm.joining.pop();
    string::give(vm, r?)
}

fn join_all(vm: &mut Vm, o: ObjId, n: f64, by: StrId, local: bool) -> Res<Buf> {
    let held = vm.temp.len();
    let mut out = Buf::new();
    let mut i = 0.0;
    while i < n {
        vm.temp.truncate(held);
        if i > 0.0 {
            string::append(vm, &mut out, by)?;
        }
        let v = get(vm, o, i)?;
        if !v.is_nullish() {
            let v = if local {
                let key = vm.heap.key("toLocaleString");
                vm.invoke_method(v, key, &[])?
            } else {
                v
            };
            let s = vm.to_string(v)?;
            string::append(vm, &mut out, s)?;
        }
        vm.tick(1)?;
        i += 1.0;
    }
    Ok(out)
}

fn reduce(vm: &mut Vm, a: &Args, right: bool) -> Res<Value> {
    let (o, n) = this(vm, a)?;
    let f = function(vm, a)?;
    let mut acc = if a.len > 1 { Some(vm.arg(a, 1)) } else { None };
    let held = vm.temp.len();
    let mut i = 0.0;
    while i < n {
        let at = if right { n - 1.0 - i } else { i };
        if let Some(v) = get_if(vm, o, at)? {
            let new = match acc {
                None => v,
                Some(x) => vm.call(f, Value::UNDEFINED, &[x, v, Value::num(at), Value::obj(o)])?,
            };
            vm.temp.truncate(held);
            acc = Some(vm.hold(new));
        }
        vm.tick(1)?;
        i += 1.0;
    }
    match acc {
        Some(v) => Ok(v),
        None => vm.type_error("reduce of an empty array without a start value"),
    }
}

fn splice(vm: &mut Vm, a: &Args) -> Res<Value> {
    let (o, n) = this(vm, a)?;
    let (x, c) = (vm.arg(a, 0), vm.arg(a, 1));
    let start = vm.relative(x, n, 0.0)?;
    let count = match a.len {
        0 => 0.0,
        1 => n - start,
        _ => vm.to_integer(c)?.clamp(0.0, n - start),
    };
    let new: Vec<Value> = vm.args(a).iter().skip(2).copied().collect();
    let more = new.len() as f64;
    if n + more - count > MAX_LENGTH {
        return vm.type_error("the array is too long");
    }
    let out = species(vm, o, count)?;
    // The usual case is done with one move.
    if plain(vm, o)
        && plain_target(vm, out)
        && vm.heap.obj(o).length as f64 == n
        && let Some(Elems::Dense(v)) = vm.heap.obj_mut(o).elems.as_deref_mut()
    {
        let gone: Vec<Value> = v
            .splice(start as usize..(start + count) as usize, new)
            .collect();
        vm.heap.obj_mut(o).length = (n + more - count) as u32;
        vm.heap.bytes += more as usize * 8;
        for (i, v) in gone.into_iter().enumerate() {
            vm.create(out, Key::Index(i as u32), v)?;
        }
        vm.tick(n as usize / 64)?;
        return Ok(Value::obj(out));
    }
    let mut i = 0.0;
    while i < count {
        if let Some(v) = get_if(vm, o, start + i)? {
            let k = vm.index_key(i);
            vm.create(out, k, v)?;
        }
        vm.tick(1)?;
        i += 1.0;
    }
    set_len(vm, out, count)?;
    if more != count {
        shift(vm, o, start + count, n, more - count)?;
        let mut i = n;
        while i > n - count + more {
            let k = vm.index_key(i - 1.0);
            remove(vm, o, k)?;
            vm.tick(1)?;
            i -= 1.0;
        }
    }
    for (i, v) in new.into_iter().enumerate() {
        let k = vm.index_key(start + i as f64);
        vm.put(o, k, v)?;
    }
    set_len(vm, o, n - count + more)?;
    Ok(Value::obj(out))
}

fn plain_target(vm: &Vm, o: ObjId) -> bool {
    let x = vm.heap.obj(o);
    matches!(x.kind, Kind::Array)
        && x.elems.is_none()
        && x.flags & (flag::NO_NEW | flag::FIXED_LENGTH) == 0
}

pub(crate) fn compare_function(vm: &mut Vm, a: &Args) -> Res<Value> {
    let f = vm.arg(a, 0);
    if !f.is_undefined() && !vm.is_callable(f) {
        return vm.type_error("the function to compare with is not a function");
    }
    Ok(f)
}

/// Sorts values the way `sort` does: by text, or by a function; undefined goes last.
fn sort(vm: &mut Vm, all: Vec<Value>, f: Value) -> Res<Vec<Value>> {
    let total = all.len();
    let all: Vec<Value> = all.into_iter().filter(|v| !v.is_undefined()).collect();
    let mut out = if f.is_undefined() {
        // Each value is made to a text once.
        let mut pairs = Vec::with_capacity(all.len());
        for v in all {
            let s = vm.to_string(v)?;
            vm.hold(Value::str(s));
            vm.heap.flat(s);
            pairs.push((s, v));
        }
        vm.tick(pairs.len() * 4)?;
        pairs.sort_by(|a, b| vm.heap.text(a.0).compare(vm.heap.text(b.0)));
        pairs.into_iter().map(|p| p.1).collect()
    } else {
        merge_sort(vm, all, |vm, x, y| {
            let held = vm.temp.len();
            let r = vm.call(f, Value::UNDEFINED, &[x, y])?;
            let n = vm.to_number(r)?;
            vm.temp.truncate(held);
            Ok(n.partial_cmp(&0.0).unwrap_or(Ordering::Equal))
        })?
    };
    out.resize(total, Value::UNDEFINED);
    Ok(out)
}

/// The sort of the standard library must not be stopped by an error in the middle, and it
/// may panic if a function gives answers that do not fit together. This one can do both.
pub(crate) fn merge_sort(
    vm: &mut Vm,
    mut all: Vec<Value>,
    mut cmp: impl FnMut(&mut Vm, Value, Value) -> Res<Ordering>,
) -> Res<Vec<Value>> {
    // Short runs are sorted by insertion first.
    const RUN: usize = 8;
    vm.temp.extend(&all);
    let n = all.len();
    for start in (0..n).step_by(RUN) {
        for i in start + 1..(start + RUN).min(n) {
            let mut j = i;
            while j > start && cmp(vm, all[j - 1], all[j])? == Ordering::Greater {
                all.swap(j - 1, j);
                j -= 1;
            }
        }
    }
    let mut width = RUN;
    let mut other = all.clone();
    while width < n {
        for start in (0..n).step_by(width * 2) {
            let (mid, end) = ((start + width).min(n), (start + width * 2).min(n));
            let (mut i, mut j) = (start, mid);
            for slot in &mut other[start..end] {
                if i < mid && (j >= end || cmp(vm, all[i], all[j])? != Ordering::Greater) {
                    *slot = all[i];
                    i += 1;
                } else {
                    *slot = all[j];
                    j += 1;
                }
            }
        }
        std::mem::swap(&mut all, &mut other);
        width *= 2;
    }
    Ok(all)
}

fn from(vm: &mut Vm, a: &Args) -> Res<Value> {
    let (items, f, t) = (vm.arg(a, 0), vm.arg(a, 1), vm.arg(a, 2));
    if !f.is_undefined() && !vm.is_callable(f) {
        return vm.type_error("the second argument of Array.from is not a function");
    }
    let method = vm.get_method(items, Key::Sym(vm.syms.iterator))?;
    if !method.is_undefined() {
        let out = make_by(vm, a.this, None)?;
        let (iter, next) = vm.iterator_by(items, method)?;
        vm.temp.extend([iter, next]);
        let mut i = 0.0;
        let held = vm.temp.len();
        vm.each_next(iter, next, |vm, v| {
            let v = if f.is_undefined() {
                v
            } else {
                vm.call(f, t, &[v, Value::num(i)])?
            };
            let k = vm.index_key(i);
            vm.create(out, k, v)?;
            vm.temp.truncate(held);
            i += 1.0;
            Ok(())
        })?;
        set_len(vm, out, i)?;
        return Ok(Value::obj(out));
    }
    let o = vm.to_object(items)?;
    let n = vm.length_of(o)?;
    let out = make_by(vm, a.this, Some(n))?;
    let held = vm.temp.len();
    let mut i = 0.0;
    while i < n {
        vm.temp.truncate(held);
        let mut v = get(vm, o, i)?;
        if !f.is_undefined() {
            v = vm.call(f, t, &[v, Value::num(i)])?;
        }
        let k = vm.index_key(i);
        vm.create(out, k, v)?;
        vm.tick(1)?;
        i += 1.0;
    }
    set_len(vm, out, n)?;
    Ok(Value::obj(out))
}

/// `Array.fromAsync` is written in the language itself, because it waits in many places.
const FROM_ASYNC: &str = "(isCtor, create, asyncIter, syncIter, wrap, finish) => async function (C, items, f, t) {
    const mapping = f !== undefined;
    if (mapping && typeof f !== 'function') throw new TypeError('the second argument is not a function');
    let m = items[asyncIter];
    let sync;
    if (m === undefined || m === null) { sync = items[syncIter]; m = undefined; }
    if (m !== undefined || sync !== undefined && sync !== null) {
        const list = isCtor(C) ? new C() : [];
        let k = 0;
        for await (const v of wrap(items, m, sync)) {
            let x = v;
            if (mapping) x = await f.call(t, v, k);
            create(list, k, x);
            k++;
        }
        finish(list, k);
        return list;
    }
    const n = finish(items);
    const list = isCtor(C) ? new C(n) : Array(n);
    for (let k = 0; k < n; k++) {
        let v = await items[k];
        if (mapping) v = await f.call(t, v, k);
        create(list, k, v);
    }
    finish(list, n);
    return list;
}";

fn from_async(vm: &mut Vm, a: &Args) -> Res<Value> {
    let maker = vm.internal_script("Array.fromAsync", FROM_ASYNC)?;
    let is_ctor = vm.closure(
        "",
        1,
        |vm, a| Ok(Value::bool(vm.is_constructor(vm.arg(a, 0)))),
        Vec::new(),
    );
    let create = vm.closure(
        "",
        3,
        |vm, a| {
            let (o, k, v) = (vm.arg(a, 0), vm.arg(a, 1), vm.arg(a, 2));
            if let Some(o) = o.as_obj() {
                let k = vm.to_key(k)?;
                vm.create(o, k, v)?;
            }
            Ok(Value::UNDEFINED)
        },
        Vec::new(),
    );
    // Goes through `items` with a method that was read before.
    let wrap = vm.closure(
        "",
        3,
        |vm, a| {
            let (items, m, sync) = (vm.arg(a, 0), vm.arg(a, 1), vm.arg(a, 2));
            let is_async = !m.is_undefined();
            let f = if is_async { m } else { sync };
            if !vm.is_callable(f) {
                return vm.type_error("the value is not iterable");
            }
            let o = vm.object();
            let start = vm.closure(
                "",
                0,
                |vm, a| {
                    let (f, items) = (vm.captured(a, 0), vm.captured(a, 1));
                    vm.call(f, items, &[])
                },
                vec![f, items],
            );
            let key = if is_async {
                vm.syms.async_iterator
            } else {
                vm.syms.iterator
            };
            vm.create(o, Key::Sym(key), Value::obj(start))?;
            Ok(Value::obj(o))
        },
        Vec::new(),
    );
    // Sets the length, or gives it.
    let finish = vm.closure(
        "",
        2,
        |vm, a| {
            let v = vm.arg(a, 0);
            let o = vm.to_object(v)?;
            if a.len == 1 {
                return vm.length_of(o).map(Value::num);
            }
            let n = vm.arg(a, 1).as_num().unwrap_or(0.0);
            set_len(vm, o, n)?;
            Ok(Value::UNDEFINED)
        },
        Vec::new(),
    );
    let syms = (
        Value::sym(vm.syms.async_iterator),
        Value::sym(vm.syms.iterator),
    );
    let parts = [
        Value::obj(is_ctor),
        Value::obj(create),
        syms.0,
        syms.1,
        Value::obj(wrap),
        Value::obj(finish),
    ];
    let f = vm.call(maker, Value::UNDEFINED, &parts)?;
    let args = [a.this, vm.arg(a, 0), vm.arg(a, 1), vm.arg(a, 2)];
    vm.call(f, Value::UNDEFINED, &args)
}
