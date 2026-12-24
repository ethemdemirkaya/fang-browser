//! `Iterator` and its methods that work step by step.

use super::iterator::{Iter, make, wrap};
use super::*;
use crate::props::Desc;
use crate::vm::{Abrupt, Args, Res};

/// An iterator that changes what another one gives.
pub(crate) struct Helper {
    how: How,
    iter: Value,
    next: Value,
    /// The function, or the options.
    f: Value,
    /// How many values were given, or are still to be taken or dropped.
    count: f64,
    /// The inner iterator of `flatMap` and `concat`, and its `next`.
    inner: (Value, Value),
    /// What else is needed: the iterables of `concat`, iterators of `zip`.
    more: Vec<Value>,
    state: State,
}

#[derive(Clone, Copy, PartialEq)]
enum How {
    Map,
    Filter,
    Take,
    Drop,
    FlatMap,
    Concat,
    /// 0 is `shortest`, 1 `longest` and 2 `strict`. With names, results are objects.
    Zip(u8, bool),
    Chunks,
    /// Whether one that is not full is given, too.
    Windows(bool),
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Start,
    Waiting,
    Running,
    Done,
}

impl Helper {
    pub fn trace(&self, m: &mut Marker) {
        m.values(&[self.iter, self.next, self.f, self.inner.0, self.inner.1]);
        m.values(&self.more);
    }
}

pub(crate) const CTOR: NativeDef = ctor("Iterator", 0, |vm, a| {
    if a.new_target.is_undefined() || a.new_target == Value::obj(a.callee) {
        return vm.type_error("Iterator can only be used as a parent class");
    }
    let p = vm.proto_for(a.new_target, |i| i.iterator_proto)?;
    Ok(Value::obj(vm.object_of(p, Kind::Ordinary)))
});

pub(crate) const STATICS: &[Item] = &[
    prototype(|i| i.iterator_proto),
    m("from", 1, |vm, a| {
        let v = vm.arg(a, 0);
        let (iter, next) = flattenable(vm, v, true)?;
        let ctor = Value::obj(vm.intr.iterator_ctor);
        if vm.ordinary_instance(ctor, iter)? {
            return Ok(iter);
        }
        Ok(make(vm, vm.intr.wrap_proto, Iter::Wrap { iter, next }))
    }),
    m("concat", 0, concat),
    m("zip", 1, |vm, a| zip(vm, a, false)),
    m("zipKeyed", 1, |vm, a| zip(vm, a, true)),
];

pub(crate) const PROTO: &[Item] = &[
    odd_property(
        "constructor",
        |s| s.iterator,
        "get constructor",
        "set constructor",
    ),
    m("chunks", 1, |vm, a| groups(vm, a, How::Chunks)),
    m("drop", 1, |vm, a| limited(vm, a, How::Drop)),
    m("every", 1, |vm, a| search(vm, a, 0)),
    m("filter", 1, |vm, a| with_function(vm, a, How::Filter)),
    m("find", 1, |vm, a| search(vm, a, 2)),
    m("flatMap", 1, |vm, a| with_function(vm, a, How::FlatMap)),
    m("forEach", 1, |vm, a| {
        let (iter, f) = start_with_function(vm, a)?;
        let next = next_of(vm, iter)?;
        let mut i = 0.0;
        vm.each_next(iter, next, |vm, v| {
            vm.call(f, Value::UNDEFINED, &[v, Value::num(i)])?;
            i += 1.0;
            Ok(())
        })?;
        Ok(Value::UNDEFINED)
    }),
    m("includes", 1, includes),
    m("join", 1, join),
    m("map", 1, |vm, a| with_function(vm, a, How::Map)),
    m("reduce", 1, reduce),
    m("some", 1, |vm, a| search(vm, a, 1)),
    m("take", 1, |vm, a| limited(vm, a, How::Take)),
    m("toArray", 0, |vm, a| {
        let iter = this_iter(vm, a)?;
        let next = next_of(vm, iter)?;
        let out = vm.array(Vec::new());
        vm.each_next(iter, next, |vm, v| {
            vm.push_elem(Value::obj(out), v);
            Ok(())
        })?;
        Ok(Value::obj(out))
    }),
    m("windows", 1, |vm, a| groups(vm, a, How::Windows(false))),
    sym_m(|s| s.iterator, "[Symbol.iterator]", 0, |_, a| Ok(a.this)),
    odd_property(
        "",
        |s| s.to_string_tag,
        "get [Symbol.toStringTag]",
        "set [Symbol.toStringTag]",
    ),
];

/// Two properties of the prototype are accessors for old sites that write to them by
/// mistake.
const fn odd_property(
    name: &'static str,
    sym: SymRef,
    get: &'static str,
    set: &'static str,
) -> Item {
    if name.is_empty() {
        Item::Get(
            Name::Sym(sym),
            def(get, 0, |vm, _| Ok(Value::str(vm.heap.intern("Iterator")))),
            Some(def(set, 1, |vm, a| {
                odd_set(vm, a, Key::Sym(vm.syms.to_string_tag))
            })),
        )
    } else {
        Item::Get(
            Name::Text(name),
            def(get, 0, |vm, _| Ok(Value::obj(vm.intr.iterator_ctor))),
            Some(def(set, 1, |vm, a| {
                odd_set(vm, a, Key::Str(vm.names.constructor))
            })),
        )
    }
}

fn odd_set(vm: &mut Vm, a: &Args, key: Key) -> Res<Value> {
    let o = this_iter(vm, a)?;
    let Some(o) = o.as_obj() else {
        return Ok(Value::UNDEFINED);
    };
    let v = vm.arg(a, 0);
    set_own(vm, o, vm.intr.iterator_proto, key, v)?;
    Ok(Value::UNDEFINED)
}

/// `SetterThatIgnoresPrototypeProperties`
pub(crate) fn set_own(vm: &mut Vm, o: ObjId, home: ObjId, key: Key, v: Value) -> Res<()> {
    if o == home {
        return vm.type_error("cannot assign to read only property");
    }
    if vm.has_own(o, key)? {
        vm.put(o, key, v)
    } else {
        vm.define(o, key, Desc::data(v, attr::ALL))
    }
}

fn this_iter(vm: &mut Vm, a: &Args) -> Res<Value> {
    if a.this.is_obj() {
        Ok(a.this)
    } else {
        vm.type_error("this is not an object")
    }
}

fn next_of(vm: &mut Vm, iter: Value) -> Res<Value> {
    vm.get_v(iter, Key::Str(vm.names.next))
}

/// Runs `f`. If it throws, the iterator is closed.
fn or_close<T>(vm: &mut Vm, iter: Value, f: impl FnOnce(&mut Vm) -> Res<T>) -> Res<T> {
    let r = f(vm);
    if let Err(Abrupt::Throw) = r {
        vm.close_after_error(iter)?;
    }
    r
}

fn start_with_function(vm: &mut Vm, a: &Args) -> Res<(Value, Value)> {
    let iter = this_iter(vm, a)?;
    let f = vm.arg(a, 0);
    if !vm.is_callable(f) {
        return or_close(vm, iter, |vm| {
            vm.type_error("the argument is not a function")
        });
    }
    Ok((iter, f))
}

fn helper(
    vm: &mut Vm,
    how: How,
    iter: Value,
    next: Value,
    f: Value,
    count: f64,
    more: Vec<Value>,
) -> Value {
    let inner = (Value::UNDEFINED, Value::UNDEFINED);
    let h = Helper {
        how,
        iter,
        next,
        f,
        count,
        inner,
        more,
        state: State::Start,
    };
    make(vm, vm.intr.helper_proto, Iter::Helper(h))
}

fn with_function(vm: &mut Vm, a: &Args, how: How) -> Res<Value> {
    let (iter, f) = start_with_function(vm, a)?;
    let next = next_of(vm, iter)?;
    Ok(helper(vm, how, iter, next, f, 0.0, Vec::new()))
}

fn limited(vm: &mut Vm, a: &Args, how: How) -> Res<Value> {
    let iter = this_iter(vm, a)?;
    let v = vm.arg(a, 0);
    let n = or_close(vm, iter, |vm| {
        let n = vm.to_number(v)?;
        if n.is_nan() || n.trunc() < 0.0 || n.is_finite() && n > MAX_SAFE {
            return vm.range_error("the number must be a positive integer");
        }
        Ok(n.trunc())
    })?;
    let next = next_of(vm, iter)?;
    Ok(helper(vm, how, iter, next, Value::UNDEFINED, n, Vec::new()))
}

const MAX_SAFE: f64 = 9007199254740991.0;

/// `chunks` and `windows`
fn groups(vm: &mut Vm, a: &Args, mut how: How) -> Res<Value> {
    let iter = this_iter(vm, a)?;
    let (size, mode) = (vm.arg(a, 0), vm.arg(a, 1));
    let n = or_close(vm, iter, |vm| {
        let n = match size.as_num() {
            Some(n) if n.fract() == 0.0 => n,
            _ => return vm.type_error("the size is not an integer"),
        };
        if !(1.0..=u32::MAX as f64).contains(&n) {
            return vm.range_error("the size must be between 1 and 2 ** 32 - 1");
        }
        if let How::Windows(partial) = &mut how
            && !mode.is_undefined()
        {
            let text = mode.as_str().map(|s| vm.heap.flat(s).to_rust());
            *partial = match text.as_deref() {
                Some("only-full") => false,
                Some("allow-partial") => true,
                _ => return vm.type_error("the mode must be 'only-full' or 'allow-partial'"),
            };
        }
        Ok(n)
    })?;
    let next = next_of(vm, iter)?;
    Ok(helper(vm, how, iter, next, Value::UNDEFINED, n, Vec::new()))
}

fn includes(vm: &mut Vm, a: &Args) -> Res<Value> {
    let iter = this_iter(vm, a)?;
    let (wanted, skip) = (vm.arg(a, 0), vm.arg(a, 1));
    let mut skip = or_close(vm, iter, |vm| {
        let n = match skip.as_num() {
            _ if skip.is_undefined() => 0.0,
            Some(n) if n.is_infinite() || n.fract() == 0.0 => n,
            _ => return vm.type_error("the number of values to skip is not an integer"),
        };
        if n < 0.0 || n.is_finite() && n > MAX_SAFE {
            return vm.range_error("the number of values to skip must not be negative");
        }
        Ok(n)
    })?;
    let next = next_of(vm, iter)?;
    loop {
        let v = vm.iter_next(iter, next)?;
        if v.is_empty() {
            return Ok(Value::FALSE);
        }
        if skip > 0.0 {
            skip -= 1.0;
        } else if vm.same_value_zero(v, wanted) {
            vm.iter_return(iter)?;
            return Ok(Value::TRUE);
        }
        vm.tick(1)?;
    }
}

fn join(vm: &mut Vm, a: &Args) -> Res<Value> {
    let iter = this_iter(vm, a)?;
    let between = vm.arg(a, 0);
    let between = or_close(vm, iter, |vm| {
        if between.is_undefined() {
            Ok(vm.heap.unit(44))
        } else {
            vm.to_string(between)
        }
    })?;
    let next = next_of(vm, iter)?;
    let mut out = crate::string::Buf::new();
    let mut first = true;
    vm.each_next(iter, next, |vm, v| {
        if !first {
            out.push(vm.heap.flat(between));
        }
        first = false;
        if !v.is_nullish() {
            let s = vm.to_string(v)?;
            out.push(vm.heap.flat(s));
        }
        vm.reserve(out.len())
    })?;
    Ok(Value::str(vm.heap.string(out)))
}

/// `every`, `some` and `find`.
fn search(vm: &mut Vm, a: &Args, how: u8) -> Res<Value> {
    let (iter, f) = start_with_function(vm, a)?;
    let next = next_of(vm, iter)?;
    let mut i = 0.0;
    loop {
        let v = vm.iter_next(iter, next)?;
        if v.is_empty() {
            return Ok(if how == 2 {
                Value::UNDEFINED
            } else {
                Value::bool(how == 0)
            });
        }
        vm.hold(v);
        let r = or_close(vm, iter, |vm| {
            vm.call(f, Value::UNDEFINED, &[v, Value::num(i)])
        })?;
        if vm.to_bool(r) != (how == 0) {
            vm.iter_return(iter)?;
            return Ok(if how == 2 { v } else { Value::bool(how == 1) });
        }
        i += 1.0;
    }
}

fn reduce(vm: &mut Vm, a: &Args) -> Res<Value> {
    let (iter, f) = start_with_function(vm, a)?;
    let next = next_of(vm, iter)?;
    let mut i = 0.0;
    let mut acc = vm.arg(a, 1);
    if a.len < 2 {
        acc = vm.iter_next(iter, next)?;
        if acc.is_empty() {
            return vm.type_error("reduce of nothing without a start value");
        }
        i = 1.0;
    }
    vm.hold(acc);
    vm.each_next(iter, next, |vm, v| {
        acc = vm.call(f, Value::UNDEFINED, &[acc, v, Value::num(i)])?;
        i += 1.0;
        Ok(())
    })?;
    Ok(acc)
}

/// `GetIteratorFlattenable`: something to go through, or an iterator itself.
fn flattenable(vm: &mut Vm, v: Value, strings: bool) -> Res<(Value, Value)> {
    if !v.is_obj() && !(strings && v.is_str()) {
        return vm.type_error("the value cannot be gone through");
    }
    let f = vm.get_method(v, Key::Sym(vm.syms.iterator))?;
    let iter = if f.is_undefined() {
        v
    } else {
        vm.call(f, v, &[])?
    };
    if !iter.is_obj() {
        return vm.type_error("the iterator is not an object");
    }
    let next = next_of(vm, iter)?;
    Ok((iter, next))
}

fn concat(vm: &mut Vm, a: &Args) -> Res<Value> {
    let mut more = Vec::new();
    for i in 0..a.len {
        let v = vm.arg(a, i);
        if !v.is_obj() {
            return vm.type_error("Iterator.concat needs objects");
        }
        let f = vm.get_method(v, Key::Sym(vm.syms.iterator))?;
        if f.is_undefined() {
            return vm.type_error("the value is not iterable");
        }
        more.extend([v, f]);
    }
    Ok(helper(
        vm,
        How::Concat,
        Value::UNDEFINED,
        Value::UNDEFINED,
        Value::UNDEFINED,
        0.0,
        more,
    ))
}

/// Closes many iterators, the last one first, after an error or without one.
fn close_all(vm: &mut Vm, iters: &[Value], mut r: Res<()>) -> Res<()> {
    for &i in iters.iter().rev() {
        if i.is_undefined() {
            continue;
        }
        match r {
            Ok(()) => r = vm.iter_return(i),
            Err(Abrupt::Throw) => vm.close_after_error(i)?,
            stop => return stop,
        }
    }
    r
}

fn zip(vm: &mut Vm, a: &Args, keyed: bool) -> Res<Value> {
    let list = vm.arg(a, 0);
    if !list.is_obj() {
        return vm.type_error("Iterator.zip needs an object");
    }
    let options = vm.arg(a, 1);
    let mut mode = 0;
    let mut padding = Value::UNDEFINED;
    if !options.is_undefined() {
        let Some(o) = options.as_obj() else {
            return vm.type_error("the options are not an object");
        };
        let v = vm.get(o, Key::Str(vm.names.mode))?;
        if !v.is_undefined() {
            let text = v.as_str().map(|s| vm.heap.flat(s).to_rust());
            mode = match text.as_deref() {
                Some("shortest") => 0,
                Some("longest") => 1,
                Some("strict") => 2,
                _ => return vm.type_error("the mode must be 'shortest', 'longest' or 'strict'"),
            };
        }
        if mode == 1 {
            padding = vm.get(o, Key::Str(vm.names.padding))?;
            if !padding.is_undefined() && !padding.is_obj() {
                return vm.type_error("the padding is not an object");
            }
        }
    }
    // Groups of iterator, `next`, value to fill with and key.
    let mut iters: Vec<Value> = Vec::new();
    let mut nexts = Vec::new();
    let mut keys = Vec::new();
    if keyed {
        let Some(o) = list.as_obj() else {
            return Ok(Value::UNDEFINED);
        };
        for k in vm.own_keys(o)? {
            let r = (|| {
                if !vm.get_own(o, k)?.is_some_and(|p| p.attrs & attr::E != 0) {
                    return Ok(None);
                }
                let v = vm.get(o, k)?;
                if v.is_undefined() {
                    return Ok(None);
                }
                flattenable(vm, v, false).map(Some)
            })();
            match r {
                Ok(Some((i, n))) => {
                    vm.temp.extend([i, n]);
                    iters.push(i);
                    nexts.push(n);
                    keys.push(vm.key_value(k));
                }
                Ok(None) => {}
                Err(e) => {
                    close_all(vm, &iters, Err(e))?;
                }
            }
        }
    } else {
        let (iter, next) = vm.iterator(list, false)?;
        vm.temp.extend([iter, next]);
        loop {
            let v = match vm.iter_next(iter, next) {
                Ok(v) => v,
                Err(e) => {
                    close_all(vm, &iters, Err(e))?;
                    Value::EMPTY
                }
            };
            if v.is_empty() {
                break;
            }
            match flattenable(vm, v, false) {
                Ok((i, n)) => {
                    vm.temp.extend([i, n]);
                    iters.push(i);
                    nexts.push(n);
                }
                Err(e) => {
                    let mut all = vec![iter];
                    all.extend(&iters);
                    close_all(vm, &all, Err(e))?;
                }
            }
        }
    }
    let mut fill = vec![Value::UNDEFINED; iters.len()];
    if let Some(p) = padding.as_obj() {
        let r = if keyed {
            (|| {
                for (i, &k) in keys.iter().enumerate() {
                    let k = vm.to_key(k)?;
                    fill[i] = vm.get(p, k)?;
                }
                Ok(())
            })()
        } else {
            (|| {
                let (iter, next) = vm.iterator(padding, false)?;
                vm.temp.extend([iter, next]);
                for f in fill.iter_mut() {
                    let v = vm.iter_next(iter, next)?;
                    if v.is_empty() {
                        return Ok(());
                    }
                    *f = vm.hold(v);
                }
                vm.iter_return(iter)
            })()
        };
        if r.is_err() {
            close_all(vm, &iters, r)?;
        }
    }
    let mut more = Vec::new();
    for i in 0..iters.len() {
        more.extend([
            iters[i],
            nexts[i],
            fill[i],
            keys.get(i).copied().unwrap_or(Value::UNDEFINED),
        ]);
    }
    Ok(helper(
        vm,
        How::Zip(mode, keyed),
        Value::UNDEFINED,
        Value::UNDEFINED,
        Value::UNDEFINED,
        0.0,
        more,
    ))
}

fn this_helper(vm: &mut Vm, a: &Args) -> Res<ObjId> {
    if let Some(o) = a.this.as_obj()
        && let Kind::Iter(i) = &vm.heap.obj(o).kind
        && let Iter::Helper(_) = **i
    {
        return Ok(o);
    }
    vm.type_error("this is not an iterator helper")
}

fn get(vm: &mut Vm, o: ObjId) -> &mut Helper {
    match &mut vm.heap.obj_mut(o).kind {
        Kind::Iter(i) => match &mut **i {
            Iter::Helper(h) => h,
            _ => panic!("not a helper"),
        },
        _ => panic!("not a helper"),
    }
}

pub(crate) const HELPER_PROTO: &[Item] = &[
    m("next", 0, |vm, a| {
        let o = this_helper(vm, a)?;
        match get(vm, o).state {
            State::Running => return vm.type_error("the iterator is already running"),
            State::Done => return Ok(wrap(vm, Value::EMPTY)),
            _ => {}
        }
        get(vm, o).state = State::Running;
        let r = step(vm, o);
        get(vm, o).state = if matches!(r, Ok(v) if !v.is_empty()) {
            State::Waiting
        } else {
            State::Done
        };
        let v = r?;
        Ok(wrap(vm, v))
    }),
    m("return", 0, |vm, a| {
        let o = this_helper(vm, a)?;
        let h = get(vm, o);
        match h.state {
            State::Running => return vm.type_error("the iterator is already running"),
            State::Done => return Ok(wrap(vm, Value::EMPTY)),
            _ => {}
        }
        let started = h.state != State::Start;
        h.state = if started { State::Running } else { State::Done };
        let (how, iter, inner) = (h.how, h.iter, h.inner.0);
        let r = match how {
            How::Zip(..) => {
                let iters: Vec<Value> = get(vm, o).more.chunks(4).map(|c| c[0]).collect();
                close_all(vm, &iters, Ok(()))
            }
            How::Concat if !started || inner.is_undefined() => Ok(()),
            _ if !inner.is_undefined() => {
                let r = vm.iter_return(inner);
                if how == How::Concat {
                    r
                } else {
                    close_all(vm, &[iter], r)
                }
            }
            _ => vm.iter_return(iter),
        };
        get(vm, o).state = State::Done;
        r?;
        Ok(wrap(vm, Value::EMPTY))
    }),
    tag("Iterator Helper"),
];

/// The next value of a helper, or `EMPTY`.
fn step(vm: &mut Vm, o: ObjId) -> Res<Value> {
    let h = get(vm, o);
    let (how, iter, next, f) = (h.how, h.iter, h.next, h.f);
    let count = |vm: &mut Vm| {
        let h = get(vm, o);
        h.count += 1.0;
        Value::num(h.count - 1.0)
    };
    match how {
        How::Map => {
            let v = vm.iter_next(iter, next)?;
            if v.is_empty() {
                return Ok(v);
            }
            let i = count(vm);
            or_close(vm, iter, |vm| vm.call(f, Value::UNDEFINED, &[v, i]))
        }
        How::Filter => loop {
            let v = vm.iter_next(iter, next)?;
            if v.is_empty() {
                return Ok(v);
            }
            vm.hold(v);
            let i = count(vm);
            let r = or_close(vm, iter, |vm| vm.call(f, Value::UNDEFINED, &[v, i]))?;
            if vm.to_bool(r) {
                return Ok(v);
            }
            vm.tick(1)?;
        },
        How::Take => {
            let h = get(vm, o);
            if h.count == 0.0 {
                vm.iter_return(iter)?;
                return Ok(Value::EMPTY);
            }
            h.count -= 1.0;
            vm.iter_next(iter, next)
        }
        How::Drop => {
            while get(vm, o).count > 0.0 {
                get(vm, o).count -= 1.0;
                if !vm.iter_skip(iter, next)? {
                    return Ok(Value::EMPTY);
                }
                vm.tick(1)?;
            }
            vm.iter_next(iter, next)
        }
        How::FlatMap => loop {
            let (inner, inner_next) = get(vm, o).inner;
            if !inner.is_undefined() {
                let v = or_close(vm, iter, |vm| vm.iter_next(inner, inner_next))?;
                if !v.is_empty() {
                    return Ok(v);
                }
                get(vm, o).inner.0 = Value::UNDEFINED;
            }
            let v = vm.iter_next(iter, next)?;
            if v.is_empty() {
                return Ok(v);
            }
            let i = count(vm);
            let pair = or_close(vm, iter, |vm| {
                let r = vm.call(f, Value::UNDEFINED, &[v, i])?;
                flattenable(vm, r, false)
            })?;
            get(vm, o).inner = pair;
            vm.tick(1)?;
        },
        How::Concat => loop {
            let (inner, inner_next) = get(vm, o).inner;
            if !inner.is_undefined() {
                let v = vm.iter_next(inner, inner_next)?;
                if !v.is_empty() {
                    return Ok(v);
                }
                get(vm, o).inner.0 = Value::UNDEFINED;
            }
            let h = get(vm, o);
            let i = h.count as usize;
            let (Some(&v), Some(&f)) = (h.more.get(i), h.more.get(i + 1)) else {
                return Ok(Value::EMPTY);
            };
            h.count += 2.0;
            let pair = vm.iterator_by(v, f)?;
            get(vm, o).inner = pair;
            vm.tick(1)?;
        },
        How::Zip(mode, keyed) => zip_step(vm, o, mode, keyed),
        // No size means that the last group was given.
        How::Chunks | How::Windows(_) if get(vm, o).count == 0.0 => Ok(Value::EMPTY),
        How::Chunks | How::Windows(_) => loop {
            let v = vm.iter_next(iter, next)?;
            let h = get(vm, o);
            let size = h.count as usize;
            let windows = how != How::Chunks;
            if v.is_empty() {
                if h.more.is_empty()
                    || windows && h.more.len() == size
                    || how == How::Windows(false)
                {
                    return Ok(v);
                }
                h.count = 0.0;
                let rest = std::mem::take(&mut h.more);
                return Ok(Value::obj(vm.array(rest)));
            }
            if windows && h.more.len() == size {
                h.more.remove(0);
            }
            h.more.push(v);
            let full = h.more.len() == size;
            let more = h.more.len();
            if full {
                let items = if windows {
                    h.more.clone()
                } else {
                    std::mem::take(&mut h.more)
                };
                return Ok(Value::obj(vm.array(items)));
            }
            vm.tick(1)?;
            vm.reserve(more * 16)?;
        },
    }
}

fn zip_step(vm: &mut Vm, o: ObjId, mode: u8, keyed: bool) -> Res<Value> {
    let n = get(vm, o).more.len() / 4;
    if n == 0 {
        return Ok(Value::EMPTY);
    }
    // Iterators that ended are marked with undefined.
    let open = |vm: &mut Vm| -> Vec<Value> { get(vm, o).more.chunks(4).map(|c| c[0]).collect() };
    let mut values = Vec::new();
    for i in 0..n {
        let g = &get(vm, o).more[i * 4..i * 4 + 4];
        let (iter, next, fill) = (g[0], g[1], g[2]);
        if iter.is_undefined() {
            values.push(fill);
            continue;
        }
        let v = match vm.iter_next(iter, next) {
            Ok(v) => v,
            Err(e) => {
                get(vm, o).more[i * 4] = Value::UNDEFINED;
                let rest = open(vm);
                close_all(vm, &rest, Err(e))?;
                return Ok(Value::EMPTY);
            }
        };
        if !v.is_empty() {
            values.push(vm.hold(v));
            continue;
        }
        get(vm, o).more[i * 4] = Value::UNDEFINED;
        match mode {
            0 => {
                let rest = open(vm);
                close_all(vm, &rest, Ok(()))?;
                return Ok(Value::EMPTY);
            }
            1 => {
                if open(vm).iter().all(|v| v.is_undefined()) {
                    return Ok(Value::EMPTY);
                }
                values.push(fill);
            }
            _ => {
                if i > 0 {
                    let rest = open(vm);
                    let e = vm.type_error("the iterators do not have the same length");
                    close_all(vm, &rest, e)?;
                }
                // The first one ended, so all others must end now, too.
                for k in 1..n {
                    let g = &get(vm, o).more[k * 4..k * 4 + 2];
                    let (iter, next) = (g[0], g[1]);
                    let r = match vm.iter_next(iter, next) {
                        Ok(v) if v.is_empty() => {
                            get(vm, o).more[k * 4] = Value::UNDEFINED;
                            continue;
                        }
                        Ok(_) => vm.type_error("the iterators do not have the same length"),
                        Err(e) => {
                            get(vm, o).more[k * 4] = Value::UNDEFINED;
                            Err(e)
                        }
                    };
                    let rest = open(vm);
                    close_all(vm, &rest, r)?;
                }
                return Ok(Value::EMPTY);
            }
        }
    }
    if !keyed {
        return Ok(Value::obj(vm.array(values)));
    }
    let r = vm.object_of(ObjId::NONE, Kind::Ordinary);
    for (i, v) in values.into_iter().enumerate() {
        let k = get(vm, o).more[i * 4 + 3];
        let k = vm.to_key(k)?;
        vm.create(r, k, v)?;
    }
    Ok(Value::obj(r))
}

fn this_wrap(vm: &mut Vm, a: &Args) -> Res<(Value, Value)> {
    if let Some(o) = a.this.as_obj()
        && let Kind::Iter(i) = &vm.heap.obj(o).kind
        && let Iter::Wrap { iter, next } = **i
    {
        return Ok((iter, next));
    }
    vm.type_error("this is not a wrapped iterator")
}

pub(crate) const WRAP_PROTO: &[Item] = &[
    m("next", 0, |vm, a| {
        let (iter, next) = this_wrap(vm, a)?;
        vm.call(next, iter, &[])
    }),
    m("return", 0, |vm, a| {
        let (iter, _) = this_wrap(vm, a)?;
        let f = vm.get_method(iter, Key::Str(vm.names.kw_return))?;
        if f.is_undefined() {
            return Ok(wrap(vm, Value::EMPTY));
        }
        vm.call(f, iter, &[])
    }),
];
