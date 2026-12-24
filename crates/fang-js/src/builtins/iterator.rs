//! Going through things: the iterators of arrays, maps, sets and strings, and generators.

use super::helpers::Helper;
use super::*;
use crate::generator::Mode;
use crate::vm::{Args, Res};

/// The state of a built-in iterator.
pub(crate) enum Iter {
    /// Index and what to give: keys, values or both.
    Array {
        target: ObjId,
        at: f64,
        what: u8,
    },
    Table {
        target: ObjId,
        what: u8,
        set: bool,
    },
    Text {
        text: StrId,
        at: usize,
    },
    /// Makes an async iterator of a normal one.
    FromSync {
        iter: Value,
        next: Value,
    },
    /// `matchAll`: pattern, text, and whether to go on after a match.
    Match {
        regexp: Value,
        text: StrId,
        global: bool,
        unicode: bool,
    },
    Helper(Helper),
    /// `Iterator.from` for things that are not iterators of this engine.
    Wrap {
        iter: Value,
        next: Value,
    },
    Done,
}

impl Iter {
    pub fn trace(&self, m: &mut Marker) {
        match self {
            Iter::Array { target, .. } | Iter::Table { target, .. } => m.obj(*target),
            Iter::Text { text, .. } => m.str(*text),
            Iter::FromSync { iter, next } | Iter::Wrap { iter, next } => m.values(&[*iter, *next]),
            Iter::Match { regexp, text, .. } => {
                m.value(*regexp);
                m.str(*text);
            }
            Iter::Helper(h) => h.trace(m),
            Iter::Done => {}
        }
    }
}

pub(crate) fn make(vm: &mut Vm, proto: ObjId, i: Iter) -> Value {
    Value::obj(vm.object_of(proto, Kind::Iter(Box::new(i))))
}

pub(crate) fn over_array(vm: &mut Vm, target: ObjId, what: u8) -> Value {
    make(
        vm,
        vm.intr.array_iter_proto,
        Iter::Array {
            target,
            at: 0.0,
            what,
        },
    )
}

/// `what` is 0 for keys, 1 for values and 2 for both.
pub(crate) fn over_table(vm: &mut Vm, target: ObjId, what: u8) -> Value {
    let set = matches!(vm.heap.obj(target).kind, Kind::Set(_));
    let proto = if set {
        vm.intr.set_iter_proto
    } else {
        vm.intr.map_iter_proto
    };
    let v = make(vm, proto, Iter::Table { target, what, set });
    if let Some(o) = v.as_obj() {
        collections::add_cursor(vm, target, o);
    }
    v
}

fn iter_mut(vm: &mut Vm, o: ObjId) -> Option<&mut Iter> {
    match &mut vm.heap.obj_mut(o).kind {
        Kind::Iter(i) => Some(i),
        _ => None,
    }
}

/// The next value of an array iterator, or `EMPTY`.
fn array_step(vm: &mut Vm, this: Value) -> Res<Value> {
    let found = match this.as_obj() {
        Some(o) => iter_mut(vm, o).and_then(|i| match i {
            Iter::Array { target, at, what } => Some((o, *target, *at, *what)),
            // One that ended lost its kind, but its prototype still tells.
            Iter::Done => Some((o, ObjId::NONE, 0.0, 0)),
            _ => None,
        }),
        None => None,
    };
    let Some((o, target, at, what)) = found else {
        return vm.type_error("this is not an array iterator");
    };
    if target.is_none() {
        return Ok(Value::EMPTY);
    }
    // The usual case: the values of a plain array.
    if what == 1
        && let Some(items) = vm.dense(target)
        && let Some(&v) = items.get(at as usize)
        && !v.is_empty()
    {
        if let Some(Iter::Array { at, .. }) = iter_mut(vm, o) {
            *at += 1.0;
        }
        return Ok(v);
    }
    let len = if let Kind::Typed(_) = vm.heap.obj(target).kind {
        match typed::length(vm, target) {
            Some(n) => n as f64,
            None => return vm.type_error("the buffer is detached or too small"),
        }
    } else {
        vm.length_of(target)?
    };
    if at >= len {
        if let Some(i) = iter_mut(vm, o) {
            *i = Iter::Done;
        }
        return Ok(Value::EMPTY);
    }
    // Asking for the length may have used the iterator meanwhile.
    if let Some(Iter::Array { at: place, .. }) = iter_mut(vm, o) {
        *place = at + 1.0;
    }
    if what == 0 {
        return Ok(Value::num(at));
    }
    let key = vm.index_key(at);
    let v = vm.get(target, key)?;
    if what == 1 {
        return Ok(v);
    }
    Ok(Value::obj(vm.array(vec![Value::num(at), v])))
}

/// The next value of an iterator over a map or set, or `EMPTY`.
fn table_step(vm: &mut Vm, this: Value, wants_set: bool) -> Res<Value> {
    let found = match this.as_obj() {
        Some(o) => iter_mut(vm, o).and_then(|i| match i {
            Iter::Table { target, what, set } if *set == wants_set => Some((o, *target, *what)),
            _ => None,
        }),
        None => None,
    };
    let Some((o, target, what)) = found else {
        return vm.type_error("this is not an iterator of the right kind");
    };
    let Some((k, v)) = collections::step(vm, target, o) else {
        return Ok(Value::EMPTY);
    };
    Ok(match what {
        0 => k,
        1 => v,
        _ => Value::obj(vm.array(vec![k, v])),
    })
}

/// Turns a value or `EMPTY` into a result object.
pub(crate) fn wrap(vm: &mut Vm, v: Value) -> Value {
    if v.is_empty() {
        vm.iter_result(Value::UNDEFINED, true)
    } else {
        vm.iter_result(v, false)
    }
}

pub(crate) static ARRAY_NEXT: NativeDef = def("next", 0, |vm, a| {
    let v = array_step(vm, a.this)?;
    Ok(wrap(vm, v))
});
pub(crate) static MAP_NEXT: NativeDef = def("next", 0, |vm, a| {
    let v = table_step(vm, a.this, false)?;
    Ok(wrap(vm, v))
});
pub(crate) static SET_NEXT: NativeDef = def("next", 0, |vm, a| {
    let v = table_step(vm, a.this, true)?;
    Ok(wrap(vm, v))
});
pub(crate) static GENERATOR_NEXT: NativeDef = def("next", 1, |vm, a| generator(vm, a, Mode::Next));

fn generator(vm: &mut Vm, a: &Args, mode: Mode) -> Res<Value> {
    let v = vm.arg(a, 0);
    let (v, done) = vm.step_generator(a.this, mode, v)?;
    if vm.outcome == crate::generator::Outcome::YieldRaw {
        return Ok(v);
    }
    Ok(vm.iter_result(v, done))
}

pub(crate) const ARRAY_ITER: &[Item] = &[
    Item::Known(Name::Text("next"), |i| i.array_iter_next, attr::HIDDEN),
    tag("Array Iterator"),
];
pub(crate) const MAP_ITER: &[Item] = &[
    Item::Known(Name::Text("next"), |i| i.map_iter_next, attr::HIDDEN),
    tag("Map Iterator"),
];
pub(crate) const SET_ITER: &[Item] = &[
    Item::Known(Name::Text("next"), |i| i.set_iter_next, attr::HIDDEN),
    tag("Set Iterator"),
];

pub(crate) const STRING_ITER: &[Item] = &[
    m("next", 0, |vm, a| {
        let found = a.this.as_obj().and_then(|o| match iter_mut(vm, o) {
            Some(Iter::Text { text, at }) => Some((o, *text, *at)),
            _ => None,
        });
        let Some((o, text, from)) = found else {
            return vm.type_error("this is not a string iterator");
        };
        let t = vm.heap.flat(text);
        if from >= t.len() {
            return Ok(wrap(vm, Value::EMPTY));
        }
        let (_, n) = t.code_point(from);
        let mut b = crate::string::Buf::new();
        b.push(t.slice(from, from + n));
        if let Some(Iter::Text { at, .. }) = iter_mut(vm, o) {
            *at += n;
        }
        let v = Value::str(vm.heap.string(b));
        Ok(wrap(vm, v))
    }),
    tag("String Iterator"),
];

pub(crate) const ASYNC_PROTO: &[Item] = &[sym_m(
    |s| s.async_iterator,
    "[Symbol.asyncIterator]",
    0,
    |_, a| Ok(a.this),
)];

pub(crate) const GENERATOR_FUNCTION_PROTO: &[Item] = &[
    Item::Obj("constructor", |i| i.generator_function, attr::C),
    Item::Obj("prototype", |i| i.generator_proto, attr::C),
    tag("GeneratorFunction"),
];
pub(crate) const ASYNC_FUNCTION_PROTO: &[Item] = &[
    Item::Obj("constructor", |i| i.async_function, attr::C),
    tag("AsyncFunction"),
];
pub(crate) const ASYNC_GENERATOR_FUNCTION_PROTO: &[Item] = &[
    Item::Obj("constructor", |i| i.async_generator_function, attr::C),
    Item::Obj("prototype", |i| i.async_generator_proto, attr::C),
    tag("AsyncGeneratorFunction"),
];

pub(crate) const GENERATOR_PROTO: &[Item] = &[
    Item::Obj("constructor", |i| i.generator_function_proto, attr::C),
    Item::Known(Name::Text("next"), |i| i.generator_next, attr::HIDDEN),
    m("return", 1, |vm, a| generator(vm, a, Mode::Return)),
    m("throw", 1, |vm, a| generator(vm, a, Mode::Throw)),
    tag("Generator"),
];

fn async_generator(vm: &mut Vm, a: &Args, mode: Mode) -> Res<Value> {
    let v = vm.arg(a, 0);
    vm.ask_async_generator(a.this, mode, v)
}

pub(crate) const ASYNC_GENERATOR_PROTO: &[Item] = &[
    Item::Obj("constructor", |i| i.async_generator_function_proto, attr::C),
    m("next", 1, |vm, a| async_generator(vm, a, Mode::Next)),
    m("return", 1, |vm, a| async_generator(vm, a, Mode::Return)),
    m("throw", 1, |vm, a| async_generator(vm, a, Mode::Throw)),
    tag("AsyncGenerator"),
];

// Async iterators made of normal ones

pub(crate) const FROM_SYNC: &[Item] = &[
    m("next", 1, |vm, a| from_sync(vm, a, Mode::Next)),
    m("return", 1, |vm, a| from_sync(vm, a, Mode::Return)),
    m("throw", 1, |vm, a| from_sync(vm, a, Mode::Throw)),
];

fn from_sync(vm: &mut Vm, a: &Args, mode: Mode) -> Res<Value> {
    let p = promise::new(vm);
    if let Err(e) = from_sync_step(vm, a, mode, p) {
        if e != crate::Abrupt::Throw {
            return Err(e);
        }
        let e = vm.take_exception();
        promise::reject(vm, p, e);
    }
    Ok(Value::obj(p))
}

fn from_sync_step(vm: &mut Vm, a: &Args, mode: Mode, p: ObjId) -> Res<()> {
    let found = a.this.as_obj().and_then(|o| match iter_mut(vm, o) {
        Some(Iter::FromSync { iter, next }) => Some((*iter, *next)),
        _ => None,
    });
    let Some((iter, next)) = found else {
        return vm.type_error("this is not an async iterator");
    };
    let args: Vec<Value> = vm.args(a).iter().take(1).copied().collect();
    let r = match mode {
        Mode::Next => vm.call(next, iter, &args)?,
        Mode::Return => {
            let f = vm.get_method(iter, Key::Str(vm.names.kw_return))?;
            if f.is_undefined() {
                let v = vm.arg(a, 0);
                let r = vm.iter_result(v, true);
                promise::resolve(vm, p, r);
                return Ok(());
            }
            vm.call(f, iter, &args)?
        }
        Mode::Throw => {
            let f = vm.get_method(iter, Key::Str(vm.names.kw_throw))?;
            if f.is_undefined() {
                vm.iter_return(iter)?;
                return vm.type_error("the iterator has no throw method");
            }
            vm.call(f, iter, &args)?
        }
    };
    let Some(o) = r.as_obj() else {
        return vm.type_error("the result of an iterator is not an object");
    };
    let done = vm.get(o, Key::Str(vm.names.done))?;
    let done = vm.to_bool(done);
    let value = vm.get(o, Key::Str(vm.names.value))?;
    let inner = match vm.promise_resolve(value) {
        Ok(i) => i,
        Err(e) => {
            if !done && mode != Mode::Return && e == crate::Abrupt::Throw {
                vm.close_after_error(iter)?;
            }
            return Err(e);
        }
    };
    let ok = vm.closure(
        "",
        1,
        |vm, a| {
            let v = vm.arg(a, 0);
            let done = vm.captured(a, 0) == Value::TRUE;
            Ok(vm.iter_result(v, done))
        },
        vec![Value::bool(done)],
    );
    let err = if done || mode == Mode::Return {
        Value::UNDEFINED
    } else {
        // The value was rejected, so the iterator will not be asked again.
        let f = vm.closure(
            "",
            1,
            |vm, a| {
                let (e, iter) = (vm.arg(a, 0), vm.captured(a, 0));
                vm.exception = e;
                vm.close_after_error(iter)?;
                Err(crate::Abrupt::Throw)
            },
            vec![iter],
        );
        Value::obj(f)
    };
    let cap = promise::Cap::plain(p);
    promise::react(
        vm,
        inner,
        promise::Reaction::Then {
            ok: Value::obj(ok),
            err,
            cap,
        },
    );
    Ok(())
}

// What the interpreter and native functions use

impl Vm {
    /// Starts to go through a value. Gives the iterator and its `next`.
    pub(crate) fn iterator(&mut self, v: Value, is_async: bool) -> Res<(Value, Value)> {
        if is_async {
            let f = self.get_method(v, Key::Sym(self.syms.async_iterator))?;
            if !f.is_undefined() {
                return self.iterator_by(v, f);
            }
            let (iter, next) = self.iterator(v, false)?;
            let w = make(
                self,
                self.intr.from_sync_proto,
                Iter::FromSync { iter, next },
            );
            let Some(o) = w.as_obj() else {
                return Ok((w, next));
            };
            let next = self.get(o, Key::Str(self.names.next))?;
            return Ok((w, next));
        }
        let f = self.get_v(v, Key::Sym(self.syms.iterator))?;
        if !self.is_callable(f) {
            let what = self.describe(v);
            return self.type_error(&format!("{what} is not iterable"));
        }
        self.iterator_by(v, f)
    }

    pub(crate) fn iterator_by(&mut self, v: Value, method: Value) -> Res<(Value, Value)> {
        let iter = self.call(method, v, &[])?;
        let Some(o) = iter.as_obj() else {
            return self.type_error("the iterator is not an object");
        };
        let next = self.get(o, Key::Str(self.names.next))?;
        Ok((iter, next))
    }

    /// Goes one step without asking for the value. False at the end.
    pub(crate) fn iter_skip(&mut self, iter: Value, next: Value) -> Res<bool> {
        if next == self.intr.array_iter_next {
            return Ok(!array_step(self, iter)?.is_empty());
        }
        let r = self.call(next, iter, &[])?;
        let Some(o) = r.as_obj() else {
            return self.type_error("the result of an iterator is not an object");
        };
        let done = self.get(o, Key::Str(self.names.done))?;
        Ok(!self.to_bool(done))
    }

    /// The next value, or `EMPTY` at the end.
    pub(crate) fn iter_next(&mut self, iter: Value, next: Value) -> Res<Value> {
        // Built-in iterators can be asked without making result objects.
        let i = &self.intr;
        if next == i.array_iter_next {
            return array_step(self, iter);
        }
        if next == i.generator_next {
            let (v, done) = self.step_generator(iter, Mode::Next, Value::UNDEFINED)?;
            if self.outcome != crate::generator::Outcome::YieldRaw {
                return Ok(if done { Value::EMPTY } else { v });
            }
            return self.unwrap_result(v);
        }
        if next == i.map_iter_next || next == i.set_iter_next {
            return table_step(self, iter, next == i.set_iter_next);
        }
        let r = self.call(next, iter, &[])?;
        self.unwrap_result(r)
    }

    fn unwrap_result(&mut self, r: Value) -> Res<Value> {
        let Some(o) = r.as_obj() else {
            return self.type_error("the result of an iterator is not an object");
        };
        let done = self.get(o, Key::Str(self.names.done))?;
        if self.to_bool(done) {
            return Ok(Value::EMPTY);
        }
        self.get(o, Key::Str(self.names.value))
    }

    /// Tells an iterator that no more values are wanted.
    pub(crate) fn iter_return(&mut self, iter: Value) -> Res<()> {
        let f = self.get_method(iter, Key::Str(self.names.kw_return))?;
        if f.is_undefined() {
            return Ok(());
        }
        if !self.call(f, iter, &[])?.is_obj() {
            return self.type_error("the result of return is not an object");
        }
        Ok(())
    }

    /// The same after an error, which stays the one that counts.
    pub(crate) fn close_after_error(&mut self, iter: Value) -> Res<()> {
        let e = self.take_exception();
        self.temp.push(e);
        let r = self.iter_return(iter);
        self.exception = e;
        match r {
            Err(stop @ crate::Abrupt::Stop(_)) => Err(stop),
            _ => Ok(()),
        }
    }

    /// Calls `f` for each value. Closes the iterator if `f` fails.
    pub(crate) fn for_each_of(
        &mut self,
        v: Value,
        mut f: impl FnMut(&mut Vm, Value) -> Res<()>,
    ) -> Res<()> {
        if let Some(o) = self.plain_array(v) {
            // The script can change the array meanwhile, so look at the real one each time.
            let mut i = 0;
            while i < self.heap.obj(o).length {
                let v = match self.dense(o).and_then(|d| d.get(i as usize)) {
                    Some(&v) if !v.is_empty() => v,
                    _ => self.get(o, Key::Index(i))?,
                };
                f(self, v)?;
                self.tick(1)?;
                i += 1;
            }
            return Ok(());
        }
        let (iter, next) = self.iterator(v, false)?;
        self.temp.push(iter);
        self.temp.push(next);
        self.each_next(iter, next, f)
    }

    /// Goes through the rest of an iterator.
    pub(crate) fn each_next(
        &mut self,
        iter: Value,
        next: Value,
        mut f: impl FnMut(&mut Vm, Value) -> Res<()>,
    ) -> Res<()> {
        loop {
            let v = self.iter_next(iter, next)?;
            if v.is_empty() {
                return Ok(());
            }
            self.tick(1)?;
            if let Err(e) = f(self, v) {
                if e == crate::Abrupt::Throw {
                    self.close_after_error(iter)?;
                }
                return Err(e);
            }
        }
    }

    /// All values of something that can be gone through.
    pub(crate) fn collect(&mut self, v: Value) -> Res<Vec<Value>> {
        if let Some(items) = self.plain_items(v) {
            return Ok(items);
        }
        let mut out = Vec::new();
        self.for_each_of(v, |vm, v| {
            vm.hold(v);
            out.push(v);
            vm.reserve(out.len() * 16)
        })?;
        Ok(out)
    }

    /// The values of a normal array, if nobody changed how arrays are gone through.
    pub(crate) fn plain_items(&mut self, v: Value) -> Option<Vec<Value>> {
        let o = self.plain_array(v)?;
        let items: Vec<Value> = self
            .dense(o)?
            .iter()
            .map(|&v| if v.is_empty() { Value::UNDEFINED } else { v })
            .collect();
        // The script may change the array while they are used.
        self.temp.extend(&items);
        Some(items)
    }

    fn plain_array(&mut self, v: Value) -> Option<ObjId> {
        let o = v.as_obj()?;
        self.dense(o)?;
        if self.heap.proto_elems {
            // A hole could show something of the prototype.
            return None;
        }
        let proto = self.intr.array_proto;
        if self.heap.proto(o) != proto {
            return None;
        }
        let iterator = Key::Sym(self.syms.iterator);
        if self.own_stored(o, iterator).is_some() {
            return None;
        }
        let same = |vm: &mut Vm, o: ObjId, key: Key, v: Value| {
            vm.heap.obj(o).has(flag::LAZY) || vm.own_stored(o, key).is_some_and(|p| p.value == v)
        };
        let next = Key::Str(self.names.next);
        let ok = same(self, proto, iterator, self.intr.array_values)
            && same(
                self,
                self.intr.array_iter_proto,
                next,
                self.intr.array_iter_next,
            );
        if !ok {
            return None;
        }
        Some(o)
    }
}
