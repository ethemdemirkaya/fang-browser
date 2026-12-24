//! `Promise` and the queue of jobs that wait until the running script ends.

use super::*;
use crate::generator::Mode;
use crate::vm::{Abrupt, Args, Res};

/// What a job costs apart from the script in it.
const JOB_STEPS: usize = 10;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum State {
    Pending,
    Fulfilled,
    Rejected,
}

/// A promise that will get the result, and how to tell it. Without functions it is one of
/// our own and is told directly.
#[derive(Clone, Copy)]
pub(crate) struct Cap {
    pub promise: Value,
    pub resolve: Value,
    pub reject: Value,
}

impl Cap {
    /// Nobody waits for the result.
    pub const NONE: Cap = Cap {
        promise: Value::UNDEFINED,
        resolve: Value::UNDEFINED,
        reject: Value::UNDEFINED,
    };

    pub fn plain(p: ObjId) -> Cap {
        Cap {
            promise: Value::obj(p),
            ..Cap::NONE
        }
    }

    fn settle(self, vm: &mut Vm, ok: bool, v: Value) -> Res<()> {
        let f = if ok { self.resolve } else { self.reject };
        if !f.is_undefined() {
            vm.call(f, Value::UNDEFINED, &[v])?;
        } else if let Some(p) = self.promise.as_obj() {
            if ok {
                resolve(vm, p, v);
            } else {
                reject(vm, p, v);
            }
        }
        Ok(())
    }

    fn trace(&self, m: &mut Marker) {
        m.values(&[self.promise, self.resolve, self.reject]);
    }
}

/// What happens when a promise is settled.
#[derive(Clone, Copy)]
pub(crate) enum Reaction {
    /// An async function goes on.
    Await(ObjId),
    /// An async generator learns the value it was told to return.
    Returned(ObjId),
    Then {
        ok: Value,
        err: Value,
        cap: Cap,
    },
}

impl Reaction {
    fn trace(&self, m: &mut Marker) {
        match self {
            Reaction::Await(o) | Reaction::Returned(o) => m.obj(*o),
            Reaction::Then { ok, err, cap } => {
                m.values(&[*ok, *err]);
                cap.trace(m);
            }
        }
    }
}

pub(crate) struct PromiseData {
    state: State,
    value: Value,
    reactions: Vec<Reaction>,
    handled: bool,
}

impl PromiseData {
    pub fn trace(&self, m: &mut Marker) {
        m.value(self.value);
        self.reactions.iter().for_each(|r| r.trace(m));
    }
}

/// Work for later.
pub(crate) enum Job {
    React(Reaction, bool, Value),
    /// A promise takes over the state of something that has a `then`.
    Follow {
        promise: ObjId,
        then: Value,
        thenable: Value,
    },
    Call(Value, Vec<Value>),
}

impl Job {
    pub fn trace(&self, m: &mut Marker) {
        match self {
            Job::React(r, _, v) => {
                r.trace(m);
                m.value(*v);
            }
            Job::Follow {
                promise,
                then,
                thenable,
            } => {
                m.obj(*promise);
                m.values(&[*then, *thenable]);
            }
            Job::Call(f, args) => {
                m.value(*f);
                m.values(args);
            }
        }
    }
}

pub(crate) fn new(vm: &mut Vm) -> ObjId {
    new_of(vm, vm.intr.promise_proto)
}

fn new_of(vm: &mut Vm, proto: ObjId) -> ObjId {
    let d = PromiseData {
        state: State::Pending,
        value: Value::UNDEFINED,
        reactions: Vec::new(),
        handled: false,
    };
    vm.object_of(proto, Kind::Promise(Box::new(d)))
}

fn data(vm: &mut Vm, p: ObjId) -> &mut PromiseData {
    match &mut vm.heap.obj_mut(p).kind {
        Kind::Promise(d) => d,
        _ => panic!("not a promise"),
    }
}

pub(crate) fn state(vm: &mut Vm, p: ObjId) -> State {
    data(vm, p).state
}

pub(crate) fn value(vm: &mut Vm, p: ObjId) -> Value {
    data(vm, p).value
}

pub(crate) fn result(vm: &mut Vm, p: ObjId) -> Option<Result<Value, Value>> {
    let d = data(vm, p);
    match d.state {
        State::Pending => None,
        State::Fulfilled => Some(Ok(d.value)),
        State::Rejected => Some(Err(d.value)),
    }
}

pub(crate) fn mark_handled(vm: &mut Vm, p: ObjId) {
    let d = data(vm, p);
    let told = d.state == State::Rejected && !d.handled;
    d.handled = true;
    if told {
        // The host may have been told that nobody listens.
        if let Some(i) = vm.rejected.iter().position(|&r| r == p) {
            vm.rejected.swap_remove(i);
        } else {
            let v = value(vm, p);
            vm.ask_host(|h| h.rejection(Value::obj(p), v, true));
        }
    }
}

fn settle(vm: &mut Vm, p: ObjId, state: State, v: Value) {
    let d = data(vm, p);
    if d.state != State::Pending {
        return;
    }
    d.state = state;
    d.value = v;
    let reactions = std::mem::take(&mut d.reactions);
    if state == State::Rejected && !d.handled {
        vm.rejected.push(p);
    }
    for r in reactions {
        vm.jobs
            .push_back(Job::React(r, state == State::Fulfilled, v));
    }
}

pub(crate) fn fulfill(vm: &mut Vm, p: ObjId, v: Value) {
    settle(vm, p, State::Fulfilled, v);
}

pub(crate) fn reject(vm: &mut Vm, p: ObjId, v: Value) {
    settle(vm, p, State::Rejected, v);
}

/// Gives the promise a value, which may be another promise. If the script is stopped while
/// it looks for `then`, it stops again at the next safe point.
pub(crate) fn resolve(vm: &mut Vm, p: ObjId, v: Value) {
    let Some(o) = v.as_obj() else {
        return fulfill(vm, p, v);
    };
    if o == p {
        let e = vm.make_error(vm.intr.type_error_proto, "a promise cannot wait for itself");
        return reject(vm, p, e);
    }
    vm.temp.push(Value::obj(p));
    vm.temp.push(v);
    match vm.get(o, Key::Str(vm.names.then)) {
        Ok(then) if vm.is_callable(then) => vm.jobs.push_back(Job::Follow {
            promise: p,
            then,
            thenable: v,
        }),
        Ok(_) => fulfill(vm, p, v),
        Err(_) => {
            let e = vm.take_exception();
            reject(vm, p, e);
        }
    }
}

pub(crate) fn react(vm: &mut Vm, p: ObjId, r: Reaction) {
    mark_handled(vm, p);
    let d = data(vm, p);
    match d.state {
        State::Pending => {
            d.reactions.push(r);
            vm.heap.bytes += 48;
        }
        state => {
            let v = d.value;
            vm.jobs
                .push_back(Job::React(r, state == State::Fulfilled, v));
        }
    }
}

/// The two functions that a promise is settled with. Only the first call counts.
fn functions(vm: &mut Vm, p: ObjId) -> (Value, Value) {
    let used = Value::obj(vm.object_of(ObjId::NONE, Kind::Prim(Value::FALSE)));
    let ok = vm.closure(
        "",
        1,
        |vm, a| {
            if let Some(p) = first_use(vm, a) {
                let v = vm.arg(a, 0);
                resolve(vm, p, v);
            }
            Ok(Value::UNDEFINED)
        },
        vec![Value::obj(p), used],
    );
    let err = vm.closure(
        "",
        1,
        |vm, a| {
            if let Some(p) = first_use(vm, a) {
                let v = vm.arg(a, 0);
                reject(vm, p, v);
            }
            Ok(Value::UNDEFINED)
        },
        vec![Value::obj(p), used],
    );
    (Value::obj(ok), Value::obj(err))
}

/// The promise of a settling function, if none of the pair was called before.
fn first_use(vm: &mut Vm, a: &Args) -> Option<ObjId> {
    let o = vm.captured(a, 1).as_obj()?;
    match &mut vm.heap.obj_mut(o).kind {
        Kind::Prim(v) if *v == Value::FALSE => *v = Value::TRUE,
        _ => return None,
    }
    vm.captured(a, 0).as_obj()
}

/// `NewPromiseCapability`
pub(crate) fn capability(vm: &mut Vm, class: Value) -> Res<Cap> {
    if class == Value::obj(vm.intr.promise_ctor) {
        let p = new(vm);
        let (resolve, reject) = functions(vm, p);
        return Ok(Cap {
            promise: Value::obj(p),
            resolve,
            reject,
        });
    }
    if !vm.is_constructor(class) {
        return vm.type_error("a promise can only be made with a constructor");
    }
    let executor = vm.closure(
        "",
        2,
        |vm, a| {
            if !vm.captured(a, 0).is_undefined() || !vm.captured(a, 1).is_undefined() {
                return vm.type_error("the executor was called twice");
            }
            let (x, y) = (vm.arg(a, 0), vm.arg(a, 1));
            vm.set_captured(a, 0, x);
            vm.set_captured(a, 1, y);
            Ok(Value::UNDEFINED)
        },
        vec![Value::UNDEFINED, Value::UNDEFINED],
    );
    let promise = vm.construct(class, &[Value::obj(executor)], class)?;
    let (resolve, reject) = match &vm.heap.obj(executor).kind {
        Kind::Closure(c) => (c.data[0], c.data[1]),
        _ => (Value::UNDEFINED, Value::UNDEFINED),
    };
    if !vm.is_callable(resolve) || !vm.is_callable(reject) {
        return vm.type_error("the promise gave no functions");
    }
    vm.temp.extend([resolve, reject]);
    Ok(Cap {
        promise,
        resolve,
        reject,
    })
}

/// `SpeciesConstructor`
pub(crate) fn species(vm: &mut Vm, o: ObjId, default: ObjId) -> Res<Value> {
    let default = Value::obj(default);
    let c = vm.get(o, Key::Str(vm.names.constructor))?;
    if c.is_undefined() || c == default && vm.heap.obj(vm.intr.promise_ctor).has(flag::LAZY) {
        return Ok(default);
    }
    species_by(vm, c, default)
}

/// The same for a `constructor` that was read already.
pub(crate) fn species_of(vm: &mut Vm, c: Value, default: ObjId) -> Res<Value> {
    let default = Value::obj(default);
    if c.is_undefined() {
        return Ok(default);
    }
    species_by(vm, c, default)
}

fn species_by(vm: &mut Vm, c: Value, default: Value) -> Res<Value> {
    let Some(c) = c.as_obj() else {
        return vm.type_error("constructor is not an object");
    };
    let s = vm.get(c, Key::Sym(vm.syms.species))?;
    if s.is_nullish() {
        return Ok(default);
    }
    if !vm.is_constructor(s) {
        return vm.type_error("the species is not a constructor");
    }
    Ok(s)
}

fn is_promise(vm: &Vm, v: Value) -> Option<ObjId> {
    v.as_obj()
        .filter(|&o| matches!(vm.heap.obj(o).kind, Kind::Promise(_)))
}

/// `PromiseResolve`
fn resolve_with(vm: &mut Vm, class: Value, v: Value) -> Res<Value> {
    if let Some(p) = is_promise(vm, v)
        && vm.get(p, Key::Str(vm.names.constructor))? == class
    {
        return Ok(v);
    }
    if class == Value::obj(vm.intr.promise_ctor) {
        let p = new(vm);
        resolve(vm, p, v);
        return Ok(Value::obj(p));
    }
    let cap = capability(vm, class)?;
    cap.settle(vm, true, v)?;
    Ok(cap.promise)
}

impl Vm {
    /// A promise for a value: the value itself if it is one already.
    pub(crate) fn promise_resolve(&mut self, v: Value) -> Res<ObjId> {
        let class = Value::obj(self.intr.promise_ctor);
        let p = resolve_with(self, class, v)?;
        Ok(p.as_obj().unwrap_or(ObjId::NONE))
    }

    /// Runs one job. Gives false if there is none.
    pub(crate) fn run_job(&mut self) -> Res<bool> {
        let Some(job) = self.jobs.pop_front() else {
            return Ok(false);
        };
        // Jobs that make new jobs must end too, even if no script runs in them.
        if let Err(e) = self.tick(JOB_STEPS) {
            self.jobs.push_front(job);
            return Err(e);
        }
        let temp = self.temp.len();
        match job {
            Job::React(r, ok, v) => {
                self.temp.push(v);
                match r {
                    Reaction::Await(co) => {
                        self.resume_await(co, if ok { Mode::Next } else { Mode::Throw }, v)?
                    }
                    Reaction::Returned(co) => self.async_returned(co, ok, v)?,
                    Reaction::Then { ok: f, err, cap } => {
                        self.temp
                            .extend([f, err, cap.promise, cap.resolve, cap.reject]);
                        let f = if ok { f } else { err };
                        if f.is_undefined() {
                            cap.settle(self, ok, v)?;
                        } else {
                            match self.call(f, Value::UNDEFINED, &[v]) {
                                Ok(v) => cap.settle(self, true, v)?,
                                Err(Abrupt::Throw) => {
                                    let e = self.take_exception();
                                    self.temp.push(e);
                                    cap.settle(self, false, e)?;
                                }
                                Err(stop) => return Err(stop),
                            }
                        }
                    }
                }
            }
            Job::Follow {
                promise,
                then,
                thenable,
            } => {
                self.temp.extend([Value::obj(promise), then, thenable]);
                // One of our own with the usual `then` needs no functions.
                if then == self.intr.promise_then
                    && let Some(p) = is_promise(self, thenable)
                {
                    let cap = Cap::plain(promise);
                    let constructor = self.get(p, Key::Str(self.names.constructor))?;
                    if constructor == Value::obj(self.intr.promise_ctor) {
                        react(
                            self,
                            p,
                            Reaction::Then {
                                ok: Value::UNDEFINED,
                                err: Value::UNDEFINED,
                                cap,
                            },
                        );
                        self.temp.truncate(temp);
                        return Ok(true);
                    }
                }
                let (ok, err) = functions(self, promise);
                if let Err(e) = self.call(then, thenable, &[ok, err]) {
                    if e != Abrupt::Throw {
                        return Err(e);
                    }
                    let e = self.take_exception();
                    self.call(err, Value::UNDEFINED, &[e])?;
                }
            }
            Job::Call(f, args) => {
                self.temp.push(f);
                self.temp.extend(&args);
                self.call(f, Value::UNDEFINED, &args)?;
            }
        }
        self.temp.truncate(temp);
        Ok(true)
    }

    /// Tells the host about rejections that nobody listened to while the jobs ran.
    pub(crate) fn tell_rejections(&mut self) {
        for p in std::mem::take(&mut self.rejected) {
            if !data(self, p).handled {
                let v = value(self, p);
                self.ask_host(|h| h.rejection(Value::obj(p), v, false));
            }
        }
    }
}

pub(crate) const CTOR: NativeDef = ctor("Promise", 1, |vm, a| {
    if a.new_target.is_undefined() {
        return vm.type_error("Promise needs new");
    }
    let f = vm.arg(a, 0);
    if !vm.is_callable(f) {
        return vm.type_error("the executor is not a function");
    }
    let proto = vm.proto_for(a.new_target, |i| i.promise_proto)?;
    let p = new_of(vm, proto);
    let (ok, err) = functions(vm, p);
    if let Err(e) = vm.call(f, Value::UNDEFINED, &[ok, err]) {
        if e != Abrupt::Throw {
            return Err(e);
        }
        let e = vm.take_exception();
        vm.call(err, Value::UNDEFINED, &[e])?;
    }
    Ok(Value::obj(p))
});

pub(crate) const STATICS: &[Item] = &[
    m("all", 1, |vm, a| combine(vm, a, ALL)),
    m("allSettled", 1, |vm, a| combine(vm, a, SETTLED)),
    m("any", 1, |vm, a| combine(vm, a, ANY)),
    m("race", 1, |vm, a| combine(vm, a, RACE)),
    prototype(|i| i.promise_proto),
    m("reject", 1, |vm, a| {
        let cap = capability(vm, a.this)?;
        let v = vm.arg(a, 0);
        cap.settle(vm, false, v)?;
        Ok(cap.promise)
    }),
    m("resolve", 1, |vm, a| {
        if !a.this.is_obj() {
            return vm.type_error("Promise.resolve needs an object as this");
        }
        let v = vm.arg(a, 0);
        resolve_with(vm, a.this, v)
    }),
    m("withResolvers", 0, |vm, a| {
        let cap = capability(vm, a.this)?;
        let o = vm.object();
        let n = vm.names;
        for (k, v) in [
            (n.promise, cap.promise),
            (n.resolve, cap.resolve),
            (n.reject, cap.reject),
        ] {
            vm.create(o, Key::Str(k), v)?;
        }
        Ok(Value::obj(o))
    }),
    m("try", 1, |vm, a| {
        if !a.this.is_obj() {
            return vm.type_error("Promise.try needs an object as this");
        }
        let cap = capability(vm, a.this)?;
        let f = vm.arg(a, 0);
        let args: Vec<Value> = vm.args(a).iter().skip(1).copied().collect();
        match vm.call(f, Value::UNDEFINED, &args) {
            // A promise of the same class is given as it is.
            Ok(v) if is_promise(vm, v).is_some() => return resolve_with(vm, a.this, v),
            Ok(v) => cap.settle(vm, true, v)?,
            Err(Abrupt::Throw) => {
                let e = vm.take_exception();
                cap.settle(vm, false, e)?;
            }
            Err(stop) => return Err(stop),
        }
        Ok(cap.promise)
    }),
    SPECIES,
];

pub(crate) static THEN: NativeDef = def("then", 2, |vm, a| {
    let Some(p) = is_promise(vm, a.this) else {
        return vm.type_error("this is not a promise");
    };
    let class = species(vm, p, vm.intr.promise_ctor)?;
    let cap = if class == Value::obj(vm.intr.promise_ctor) {
        Cap::plain(new(vm))
    } else {
        capability(vm, class)?
    };
    let (ok, err) = (vm.arg(a, 0), vm.arg(a, 1));
    let ok = if vm.is_callable(ok) {
        ok
    } else {
        Value::UNDEFINED
    };
    let err = if vm.is_callable(err) {
        err
    } else {
        Value::UNDEFINED
    };
    react(vm, p, Reaction::Then { ok, err, cap });
    Ok(cap.promise)
});

pub(crate) const PROTO: &[Item] = &[
    constructor(|i| i.promise_ctor),
    m("catch", 1, |vm, a| {
        let (then, f) = (Key::Str(vm.names.then), vm.arg(a, 0));
        vm.invoke_method(a.this, then, &[Value::UNDEFINED, f])
    }),
    m("finally", 1, finally),
    Item::Known(Name::Text("then"), |i| i.promise_then, attr::HIDDEN),
    tag("Promise"),
];

fn finally(vm: &mut Vm, a: &Args) -> Res<Value> {
    let Some(p) = a.this.as_obj() else {
        return vm.type_error("Promise.prototype.finally needs an object");
    };
    let class = species(vm, p, vm.intr.promise_ctor)?;
    let f = vm.arg(a, 0);
    let then = Key::Str(vm.names.then);
    if !vm.is_callable(f) {
        return vm.invoke_method(a.this, then, &[f, f]);
    }
    // Both call `f`, wait for its result and then hand on what came before.
    fn after(vm: &mut Vm, a: &Args, give: crate::vm::NativeFn) -> Res<Value> {
        let (f, class) = (vm.captured(a, 0), vm.captured(a, 1));
        let r = vm.call(f, Value::UNDEFINED, &[])?;
        let p = resolve_with(vm, class, r)?;
        let v = vm.arg(a, 0);
        let g = vm.closure("", 0, give, vec![v]);
        let then = Key::Str(vm.names.then);
        vm.invoke_method(p, then, &[Value::obj(g)])
    }
    let ok = vm.closure(
        "",
        1,
        |vm, a| after(vm, a, |vm, a| Ok(vm.captured(a, 0))),
        vec![f, class],
    );
    let err = vm.closure(
        "",
        1,
        |vm, a| {
            after(vm, a, |vm, a| {
                let e = vm.captured(a, 0);
                vm.throw(e)
            })
        },
        vec![f, class],
    );
    vm.invoke_method(a.this, then, &[Value::obj(ok), Value::obj(err)])
}

const ALL: i32 = 0;
const SETTLED: i32 = 1;
const ANY: i32 = 2;
const RACE: i32 = 3;

/// `all`, `allSettled`, `any` and `race`.
fn combine(vm: &mut Vm, a: &Args, how: i32) -> Res<Value> {
    let cap = capability(vm, a.this)?;
    match combine_all(vm, a, how, cap) {
        Ok(()) => {}
        Err(Abrupt::Throw) => {
            let e = vm.take_exception();
            vm.temp.push(e);
            cap.settle(vm, false, e)?;
        }
        Err(stop) => return Err(stop),
    }
    Ok(cap.promise)
}

fn combine_all(vm: &mut Vm, a: &Args, how: i32, cap: Cap) -> Res<()> {
    let class = a.this;
    let Some(c) = class.as_obj() else {
        return Ok(());
    };
    let resolve = vm.get(c, Key::Str(vm.names.resolve))?;
    if !vm.is_callable(resolve) {
        return vm.type_error("resolve is not a function");
    }
    let list = vm.arg(a, 0);
    let (iter, next) = vm.iterator(list, false)?;
    vm.temp.extend([iter, next]);
    // The results and how many are missing. One more until all promises were asked.
    let results = vm.array(Vec::new());
    let left = vm.object_of(ObjId::NONE, Kind::Prim(Value::int(1)));
    let shared = vec![
        Value::obj(results),
        Value::obj(left),
        cap.resolve,
        cap.reject,
        Value::int(how),
        Value::FALSE,
    ];
    let mut i = 0;
    vm.each_next(iter, next, |vm, v| {
        let p = vm.call(resolve, class, &[v])?;
        let then = Key::Str(vm.names.then);
        if how == RACE {
            vm.invoke_method(p, then, &[cap.resolve, cap.reject])?;
            return Ok(());
        }
        vm.push_elem(Value::obj(results), Value::UNDEFINED);
        count(vm, left, 1);
        let mut data = shared.clone();
        data.push(Value::int(i));
        i += 1;
        // Both functions of `allSettled` share the note that one was called.
        let used = Value::obj(vm.object_of(ObjId::NONE, Kind::Prim(Value::FALSE)));
        data[5] = used;
        let ok = if how == ANY {
            cap.resolve
        } else {
            data.push(Value::TRUE);
            let f = vm.closure("", 1, one_done, data.clone());
            data.pop();
            Value::obj(f)
        };
        let err = if how == ALL {
            cap.reject
        } else {
            data.push(Value::FALSE);
            Value::obj(vm.closure("", 1, one_done, data))
        };
        vm.invoke_method(p, then, &[ok, err])?;
        Ok(())
    })?;
    if how != RACE && count(vm, left, -1) == 0 {
        finish(vm, results, how, cap)?;
    }
    Ok(())
}

fn count(vm: &mut Vm, o: ObjId, step: i32) -> i32 {
    match &mut vm.heap.obj_mut(o).kind {
        Kind::Prim(v) => {
            let n = v.as_int().unwrap_or(0) + step;
            *v = Value::int(n);
            n
        }
        _ => 0,
    }
}

fn one_done(vm: &mut Vm, a: &Args) -> Res<Value> {
    let get = |vm: &mut Vm, i| vm.captured(a, i);
    let Some(used) = get(vm, 5).as_obj() else {
        return Ok(Value::UNDEFINED);
    };
    match &mut vm.heap.obj_mut(used).kind {
        Kind::Prim(v) if *v == Value::FALSE => *v = Value::TRUE,
        _ => return Ok(Value::UNDEFINED),
    }
    let (Some(results), Some(left)) = (get(vm, 0).as_obj(), get(vm, 1).as_obj()) else {
        return Ok(Value::UNDEFINED);
    };
    let how = get(vm, 4).as_int().unwrap_or(0);
    let i = get(vm, 6).as_int().unwrap_or(0);
    let ok = get(vm, 7) == Value::TRUE;
    let mut v = vm.arg(a, 0);
    if how == SETTLED {
        let o = vm.object();
        let n = vm.names;
        vm.heap.add_prop(
            o,
            Key::Str(n.status),
            Value::str(if ok { n.fulfilled } else { n.rejected }),
            attr::ALL,
        );
        vm.heap.add_prop(
            o,
            Key::Str(if ok { n.value } else { n.reason }),
            v,
            attr::ALL,
        );
        v = Value::obj(o);
    }
    vm.create(results, Key::Index(i as u32), v)?;
    if count(vm, left, -1) == 0 {
        let cap = Cap {
            promise: Value::UNDEFINED,
            resolve: get(vm, 2),
            reject: get(vm, 3),
        };
        return finish(vm, results, how, cap);
    }
    Ok(Value::UNDEFINED)
}

fn finish(vm: &mut Vm, results: ObjId, how: i32, cap: Cap) -> Res<Value> {
    if how != ANY {
        return vm.call(cap.resolve, Value::UNDEFINED, &[Value::obj(results)]);
    }
    let e = vm.make_error(vm.intr.aggregate_error_proto, "all promises were rejected");
    if let Some(o) = e.as_obj() {
        vm.heap.add_prop(
            o,
            Key::Str(vm.names.errors),
            Value::obj(results),
            attr::HIDDEN,
        );
    }
    vm.call(cap.reject, Value::UNDEFINED, &[e])
}
