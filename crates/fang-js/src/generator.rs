//! Functions that can stop in the middle: generators and async functions.
//!
//! A stopped call is taken off the stack and kept in an object until it goes on.

use std::collections::VecDeque;
use std::rc::Rc;

use crate::builtins::promise::{self, Reaction};
use crate::code::FuncInfo;
use crate::heap::Marker;
use crate::object::*;
use crate::value::*;
use crate::vm::{Abrupt, Frame, Res, Vm};

/// Why `run` came back.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Outcome {
    Return,
    Yield,
    /// The value is a finished result object and must not be wrapped.
    YieldRaw,
    Await,
}

/// How a stopped function goes on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    Next,
    Throw,
    Return,
}

impl Mode {
    pub fn from_value(v: Value) -> Mode {
        match v.as_int() {
            Some(1) => Mode::Throw,
            Some(2) => Mode::Return,
            _ => Mode::Next,
        }
    }

    fn value(self) -> Value {
        Value::int(self as i32)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CoKind {
    Generator,
    Async,
    AsyncGenerator,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CoState {
    /// The body has not started.
    Start,
    /// Stopped at a `yield`.
    Yielded,
    /// Running, or stopped at an `await`.
    Running,
    Done,
}

/// Where it stopped, which decides how it goes on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum At {
    Start,
    Yield,
    Delegate,
    Await,
}

struct Saved {
    frame: Frame,
    stack: Vec<Value>,
    at: At,
}

/// A call of `next`, `throw` or `return` of an async generator that waits for its turn.
struct Request {
    mode: Mode,
    value: Value,
    promise: ObjId,
}

pub(crate) struct Coroutine {
    pub kind: CoKind,
    pub state: CoState,
    saved: Option<Box<Saved>>,
    /// What an async function gave to its caller.
    pub promise: ObjId,
    queue: VecDeque<Request>,
}

impl Coroutine {
    pub fn trace(&self, m: &mut Marker) {
        m.obj(self.promise);
        for r in &self.queue {
            m.value(r.value);
            m.obj(r.promise);
        }
        if let Some(s) = &self.saved {
            m.values(&s.stack);
            m.code(&s.frame.code);
            m.info(&s.frame.code.info);
            m.obj(s.frame.func);
            m.env(s.frame.env);
            m.value(s.frame.new_target);
            s.frame.handlers.iter().for_each(|h| m.env(h.env));
        }
    }

    pub fn bytes(&self) -> usize {
        80 + self
            .saved
            .as_ref()
            .map_or(0, |s| 150 + s.stack.capacity() * 8)
    }
}

impl Vm {
    fn co(&mut self, id: ObjId) -> &mut Coroutine {
        match &mut self.heap.obj_mut(id).kind {
            Kind::Generator(c) => c,
            _ => panic!("not a coroutine"),
        }
    }

    pub(crate) fn new_coroutine(&mut self, info: &Rc<FuncInfo>) -> ObjId {
        let kind = match (info.pre.is_async, info.pre.is_gen) {
            (true, true) => CoKind::AsyncGenerator,
            (true, false) => CoKind::Async,
            _ => CoKind::Generator,
        };
        let mut promise = ObjId::NONE;
        if kind == CoKind::Async {
            promise = promise::new(self);
        }
        // Generators get theirs in `generator_proto`.
        let proto = ObjId::NONE;
        let c = Coroutine {
            kind,
            state: CoState::Running,
            saved: None,
            promise,
            queue: VecDeque::new(),
        };
        self.object_of(proto, Kind::Generator(Box::new(c)))
    }

    /// Takes the running frame off the stack. Gives its object and whether native code
    /// waits for it.
    fn save(&mut self, at: At) -> (ObjId, bool) {
        let Some(mut frame) = self.frames.pop() else {
            return (ObjId::NONE, true);
        };
        frame.pc = self.pc as u32;
        let start = frame.base as usize - 2;
        let stack = self.stack.split_off(start);
        let (co, entry) = (frame.co, frame.entry);
        self.co(co).saved = Some(Box::new(Saved { frame, stack, at }));
        let more = self.co(co).bytes();
        self.heap.bytes += more;
        (co, entry)
    }

    /// Gives a generator its prototype. This comes after the default values of parameters,
    /// which may change it.
    pub(crate) fn generator_proto(&mut self) -> Res<()> {
        let Some(f) = self.frames.last() else {
            return Ok(());
        };
        let (co, func) = (f.co, f.func);
        let kind = self.co(co).kind;
        if kind == CoKind::Async {
            return Ok(());
        }
        let key = Key::Str(self.names.prototype);
        let p = self.get(func, key)?;
        let i = &self.intr;
        let p = p.as_obj().unwrap_or(if kind == CoKind::Generator {
            i.generator_proto
        } else {
            i.async_generator_proto
        });
        self.set_proto_of(co, p)?;
        Ok(())
    }

    pub(crate) fn suspend_start(&mut self) -> (bool, Value) {
        let (co, entry) = self.save(At::Start);
        self.co(co).state = CoState::Start;
        (entry, Value::obj(co))
    }

    /// Stops at a `yield`. `raw` is for `yield*`, which hands on the results of another
    /// iterator.
    pub(crate) fn suspend(&mut self, raw: bool) {
        let (co, _) = self.save(if raw { At::Delegate } else { At::Yield });
        self.co(co).state = CoState::Yielded;
        self.outcome = if raw {
            Outcome::YieldRaw
        } else {
            Outcome::Yield
        };
    }

    /// Stops until a promise is settled. Gives the promise of the async function.
    pub(crate) fn suspend_await(&mut self, p: ObjId) -> (bool, Value) {
        let (co, entry) = self.save(At::Await);
        promise::react(self, p, Reaction::Await(co));
        self.outcome = Outcome::Await;
        (entry, Value::obj(self.co(co).promise))
    }

    /// The function returned.
    pub(crate) fn coroutine_done(&mut self, co: ObjId, v: Value) -> Value {
        self.outcome = Outcome::Return;
        let c = self.co(co);
        c.state = CoState::Done;
        if c.kind == CoKind::Async {
            let p = c.promise;
            promise::resolve(self, p, v);
            // Resolving may have run a script.
            self.outcome = Outcome::Return;
            return Value::obj(p);
        }
        v
    }

    /// The function ended with an error. An async function turns it into a promise.
    pub(crate) fn coroutine_failed(&mut self, co: ObjId, e: Abrupt) -> Res<Value> {
        self.outcome = Outcome::Return;
        let c = self.co(co);
        c.state = CoState::Done;
        if c.kind == CoKind::Async && e == Abrupt::Throw {
            let p = c.promise;
            let v = self.take_exception();
            promise::reject(self, p, v);
            return Ok(Value::obj(p));
        }
        Err(e)
    }

    /// Lets a stopped function go on until it stops again or ends. `outcome` tells which.
    fn resume(&mut self, co: ObjId, mode: Mode, v: Value) -> Res<Value> {
        self.temp.push(Value::obj(co));
        self.temp.push(v);
        if !self.native_stack.ok() || self.frames.len() >= self.limits.call_depth {
            return self.range_error("too much recursion");
        }
        let Some(saved) = self.co(co).saved.take() else {
            return Ok(Value::UNDEFINED);
        };
        self.co(co).state = CoState::Running;
        let Saved {
            mut frame,
            stack,
            at,
        } = *saved;
        if let Some(f) = self.frames.last_mut() {
            f.pc = self.pc as u32;
        }
        let outer_pc = self.pc;
        frame.base = self.stack.len() as u32 + 2;
        frame.entry = true;
        self.stack.extend(stack);
        let mut throw = mode == Mode::Throw;
        match at {
            At::Start => {}
            At::Await => {
                if !throw {
                    self.stack.push(v);
                }
            }
            At::Yield => {
                let pc = frame.pc as usize;
                let b = &frame.code.code;
                if mode == Mode::Return {
                    frame.pc = u32::from_le_bytes([b[pc], b[pc + 1], b[pc + 2], b[pc + 3]]);
                } else {
                    frame.pc += 4;
                }
                if !throw {
                    self.stack.push(v);
                }
            }
            At::Delegate => {
                // `yield*` decides itself what to do with an error.
                self.stack.push(v);
                self.stack.push(mode.value());
                throw = false;
            }
        }
        self.pc = frame.pc as usize;
        self.frames.push(frame);
        let r = if throw {
            self.exception = v;
            match self.unwind(Abrupt::Throw) {
                Some(end) => end,
                None => self.run(),
            }
        } else {
            self.run()
        };
        self.pc = outer_pc;
        r
    }

    /// Goes on after an `await`.
    pub(crate) fn resume_await(&mut self, co: ObjId, mode: Mode, v: Value) -> Res<()> {
        if self.co(co).kind != CoKind::AsyncGenerator {
            return self.resume(co, mode, v).map(|_| ());
        }
        let r = self.resume(co, mode, v);
        self.after_step(co, r)?;
        self.run_queue(co)
    }

    pub(crate) fn iter_result(&mut self, v: Value, done: bool) -> Value {
        let o = self.object();
        self.heap
            .add_prop(o, Key::Str(self.names.value), v, attr::ALL);
        self.heap
            .add_prop(o, Key::Str(self.names.done), Value::bool(done), attr::ALL);
        Value::obj(o)
    }

    // Generators

    /// `next`, `throw` or `return` of a generator. Gives the value and whether it ended.
    /// With `YieldRaw` as the outcome the value is a result object.
    pub(crate) fn step_generator(
        &mut self,
        this: Value,
        mode: Mode,
        v: Value,
    ) -> Res<(Value, bool)> {
        let id = match this.as_obj() {
            Some(o) if matches!(&self.heap.obj(o).kind, Kind::Generator(c) if c.kind == CoKind::Generator) => {
                o
            }
            _ => return self.type_error("this is not a generator"),
        };
        let c = self.co(id);
        if c.state == CoState::Running {
            return self.type_error("the generator is already running");
        }
        if c.state == CoState::Start && mode != Mode::Next {
            c.state = CoState::Done;
            c.saved = None;
        }
        if c.state == CoState::Done {
            self.outcome = Outcome::Return;
            return match mode {
                Mode::Next => Ok((Value::UNDEFINED, true)),
                Mode::Return => Ok((v, true)),
                Mode::Throw => self.throw(v),
            };
        }
        let r = self.resume(id, mode, v)?;
        self.temp.push(r);
        Ok((r, self.outcome == Outcome::Return))
    }

    // Async generators

    /// `next`, `throw` or `return` of an async generator. Always gives a promise.
    pub(crate) fn ask_async_generator(
        &mut self,
        this: Value,
        mode: Mode,
        value: Value,
    ) -> Res<Value> {
        let promise = promise::new(self);
        let id = match this.as_obj() {
            Some(o) if matches!(&self.heap.obj(o).kind, Kind::Generator(c) if c.kind == CoKind::AsyncGenerator) => {
                o
            }
            _ => {
                let e =
                    self.make_error(self.intr.type_error_proto, "this is not an async generator");
                promise::reject(self, promise, e);
                return Ok(Value::obj(promise));
            }
        };
        self.co(id).queue.push_back(Request {
            mode,
            value,
            promise,
        });
        self.run_queue(id)?;
        Ok(Value::obj(promise))
    }

    /// Answers the first request.
    fn answer(&mut self, co: ObjId, r: Result<(Value, bool), Value>) {
        let Some(req) = self.co(co).queue.pop_front() else {
            return;
        };
        self.temp.push(Value::obj(req.promise));
        match r {
            Ok((v, done)) => {
                let o = self.iter_result(v, done);
                promise::resolve(self, req.promise, o);
            }
            Err(e) => promise::reject(self, req.promise, e),
        }
    }

    fn after_step(&mut self, co: ObjId, r: Res<Value>) -> Res<()> {
        match r {
            Ok(v) => match self.outcome {
                Outcome::Await => {}
                Outcome::Return => self.answer(co, Ok((v, true))),
                _ => self.answer(co, Ok((v, false))),
            },
            Err(Abrupt::Throw) => {
                let e = self.take_exception();
                self.temp.push(e);
                self.answer(co, Err(e));
            }
            Err(stop) => return Err(stop),
        }
        Ok(())
    }

    /// Works on requests as long as the generator can take them.
    fn run_queue(&mut self, co: ObjId) -> Res<()> {
        self.temp.push(Value::obj(co));
        loop {
            let c = self.co(co);
            if c.state == CoState::Running {
                return Ok(());
            }
            let Some(req) = c.queue.front() else {
                return Ok(());
            };
            let (mode, value) = (req.mode, req.value);
            if c.state == CoState::Start && mode != Mode::Next {
                c.state = CoState::Done;
                c.saved = None;
            }
            if c.state == CoState::Done {
                match mode {
                    Mode::Next => self.answer(co, Ok((Value::UNDEFINED, true))),
                    Mode::Throw => self.answer(co, Err(value)),
                    Mode::Return => {
                        // The value may be a promise, which has to be waited for.
                        self.co(co).state = CoState::Running;
                        match self.promise_resolve(value) {
                            Ok(p) => {
                                promise::react(self, p, Reaction::Returned(co));
                                return Ok(());
                            }
                            Err(Abrupt::Throw) => {
                                let e = self.take_exception();
                                self.co(co).state = CoState::Done;
                                self.answer(co, Err(e));
                            }
                            Err(stop) => return Err(stop),
                        }
                    }
                }
                continue;
            }
            let r = self.resume(co, mode, value);
            self.after_step(co, r)?;
        }
    }

    /// The value that a finished async generator was told to return is there.
    pub(crate) fn async_returned(&mut self, co: ObjId, ok: bool, v: Value) -> Res<()> {
        self.co(co).state = CoState::Done;
        self.answer(co, if ok { Ok((v, true)) } else { Err(v) });
        self.run_queue(co)
    }

    // yield*

    /// Asks the inner iterator for the next step. Mode 3 means that there is nothing more
    /// to ask and the generator has to return the value.
    pub(crate) fn delegate_call(
        &mut self,
        iter: Value,
        next: Value,
        v: Value,
        mode: Mode,
    ) -> Res<(Value, Value)> {
        let r = match mode {
            Mode::Next => self.call(next, iter, &[v])?,
            Mode::Throw => {
                let f = self.get_method(iter, Key::Str(self.names.kw_throw))?;
                if f.is_undefined() {
                    // Give it a chance to clean up. An error there is more important.
                    let ret = self.get_method(iter, Key::Str(self.names.kw_return))?;
                    if !ret.is_undefined() {
                        self.call(ret, iter, &[])?;
                    }
                    return self.type_error("the iterator has no throw method");
                }
                self.call(f, iter, &[v])?
            }
            Mode::Return => {
                let f = self.get_method(iter, Key::Str(self.names.kw_return))?;
                if f.is_undefined() {
                    return Ok((Value::int(3), v));
                }
                self.call(f, iter, &[v])?
            }
        };
        Ok((mode.value(), r))
    }

    /// Looks at an answer of the inner iterator: is it the end, and what to hand on?
    pub(crate) fn delegate_check(
        &mut self,
        mode: Value,
        r: Value,
        is_async: bool,
    ) -> Res<(bool, Value)> {
        if mode == Value::int(3) {
            return Ok((true, r));
        }
        let Some(o) = r.as_obj() else {
            return self.type_error("the result of an iterator is not an object");
        };
        let done = self.get(o, Key::Str(self.names.done))?;
        let done = self.to_bool(done);
        if done || is_async {
            return Ok((done, self.get(o, Key::Str(self.names.value))?));
        }
        Ok((false, r))
    }
}

impl Vm {
    /// The variables of a function that stopped before its body.
    pub(crate) fn coroutine_env(&mut self, co: ObjId) -> EnvId {
        self.co(co)
            .saved
            .as_ref()
            .map_or(EnvId::NONE, |s| s.frame.env)
    }

    /// Runs a module that stopped before its body. Gives its promise.
    pub(crate) fn start_coroutine(&mut self, co: ObjId) -> Res<ObjId> {
        self.resume(co, Mode::Next, Value::UNDEFINED)?;
        Ok(self.co(co).promise)
    }
}
