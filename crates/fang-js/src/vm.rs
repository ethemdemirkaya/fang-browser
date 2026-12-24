//! The state of one runtime, calls, errors and the points where the engine looks up.

use std::any::Any;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crate::bind::{Classes, Keeper};
use crate::builtins::Intrinsics;
use crate::builtins::promise::Job;
use crate::code::*;
use crate::generator::Outcome;
use crate::heap::{Heap, Marker};
use crate::host::Host;
use crate::limits::{Limits, Stack};
use crate::module::Module;
use crate::names::Names;
use crate::object::*;
use crate::parser;
use crate::symbols::Symbols;
use crate::value::*;

/// Why a script did not finish.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Abrupt {
    /// It threw. The value is in the runtime and can be caught.
    Throw,
    /// It was stopped and cannot go on.
    Stop(StopReason),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StopReason {
    /// The execution budget is used up, or its time is over.
    Budget,
    /// The host asked for it.
    Interrupt,
    /// The heap stayed over its limit even after the script was told.
    Memory,
}

/// The text and the places of the groups.
pub(crate) type LastMatch = (StrId, Vec<Option<(u32, u32)>>);

pub type Res<T> = Result<T, Abrupt>;

pub type NativeFn = fn(&mut Vm, &Args) -> Res<Value>;

/// A built-in function.
#[derive(Clone, Copy)]
pub struct NativeDef {
    pub name: &'static str,
    /// The `length` of the function.
    pub len: u8,
    /// Can be used with `new`.
    pub ctor: bool,
    pub f: NativeFn,
    /// A text that the function can read, see `Vm::extra`.
    pub extra: &'static str,
}

/// What a native function was called with. The values stay on the stack of the runtime, so
/// the collector sees them.
#[derive(Clone, Copy)]
pub struct Args {
    pub this: Value,
    pub(crate) base: usize,
    pub len: usize,
    /// Undefined if the function was not called with `new`.
    pub new_target: Value,
    pub callee: ObjId,
}

pub(crate) struct Handler {
    pub pc: u32,
    /// Height of the stack, counted from the first argument.
    pub stack: u32,
    pub env: EnvId,
}

/// A call of a script function. On the stack are the function, `this`, the arguments, the
/// variables and the values in between.
pub(crate) struct Frame {
    pub code: Rc<Code>,
    pub func: ObjId,
    pub pc: u32,
    /// Where the arguments start.
    pub base: u32,
    pub env: EnvId,
    pub new_target: Value,
    pub handlers: Vec<Handler>,
    /// Native code waits for the result.
    pub entry: bool,
    /// The generator or async function this belongs to.
    pub co: ObjId,
}

/// What `invoke` did.
pub(crate) enum Invoked {
    Done(Value),
    /// A frame was pushed and has to run.
    Frame,
}

/// How often the engine looks at the clock of the host.
const SLICE: i64 = 20_000;

pub struct Vm {
    pub heap: Heap,
    pub(crate) names: Names,
    pub(crate) syms: Symbols,
    pub(crate) intr: Intrinsics,
    /// The global object.
    pub global: ObjId,
    /// Holds global `let`, `const` and `class`.
    pub(crate) lexical: ObjId,
    pub(crate) stack: Vec<Value>,
    pub(crate) frames: Vec<Frame>,
    /// Values that native code holds, see `heap`.
    pub(crate) temp: Vec<Value>,
    pub(crate) exception: Value,
    pub(crate) limits: Limits,
    pub(crate) native_stack: Stack,
    /// Nested uses of native code. The stack limit is set at the outermost one.
    pub(crate) depth: usize,
    /// Steps until the next look at the limits.
    pub(crate) fuel: i64,
    /// Steps left in the budget.
    pub(crate) budget: Option<u64>,
    /// Scripts are stopped after this time.
    pub(crate) deadline: Option<Instant>,
    pub(crate) interrupt: Arc<AtomicBool>,
    /// The instruction after the one that runs now.
    pub(crate) pc: usize,
    pub(crate) outcome: Outcome,
    pub(crate) jobs: VecDeque<Job>,
    pub(crate) modules: Vec<Module>,
    /// Counts modules that had to wait.
    pub(crate) module_order: u32,
    pub(crate) host: Box<dyn Host>,
    /// Anything the host wants to reach from native functions.
    pub data: Box<dyn Any>,
    /// Values the host keeps, see `Handle`.
    pub(crate) handles: Vec<Value>,
    pub(crate) free_handles: Vec<u32>,
    pub(crate) random: u64,
    /// The heap was over its limit at the last look.
    pub(crate) over_limit: bool,
    /// Collect at every safe point. For tests.
    pub(crate) stress: bool,
    /// The last match, for `RegExp.$1` of old scripts.
    pub(crate) last_match: Option<Box<LastMatch>>,
    /// What `RegExp.input` gives.
    pub(crate) regexp_input: Value,
    /// Unhandled rejections are told to the host only after the jobs ran.
    pub(crate) rejected: Vec<ObjId>,
    /// Arrays that are being joined, so that cycles end.
    pub(crate) joining: Vec<ObjId>,
    /// Functions of the engine that are written in the language itself.
    pub(crate) internal: Vec<(&'static str, Value)>,
    pub(crate) patterns: crate::builtins::regexp::Cache,
    pub(crate) classes: Classes,
    pub(crate) keeper: Option<Keeper>,
}

impl Vm {
    pub(crate) fn roots(&self, m: &mut Marker) {
        for s in self.names.all() {
            m.str(s);
        }
        self.syms.trace(m);
        self.intr.trace(m);
        self.classes.trace(m);
        m.obj(self.global);
        m.obj(self.lexical);
        m.values(&self.stack);
        m.values(&self.temp);
        m.values(&self.handles);
        m.value(self.exception);
        for f in &self.frames {
            m.code(&f.code);
            m.info(&f.code.info);
            m.obj(f.func);
            m.env(f.env);
            m.value(f.new_target);
            f.handlers.iter().for_each(|h| m.env(h.env));
            m.obj(f.co);
        }
        self.jobs.iter().for_each(|j| j.trace(m));
        self.modules.iter().for_each(|x| x.trace(m));
        self.rejected.iter().for_each(|&p| m.obj(p));
        self.joining.iter().for_each(|&p| m.obj(p));
        self.internal.iter().for_each(|e| m.value(e.1));
        m.value(self.regexp_input);
        if let Some(l) = &self.last_match {
            m.str(l.0);
        }
    }

    /// Frees everything the scripts cannot reach. Only for moments when no native function
    /// holds values.
    pub(crate) fn gc(&mut self) {
        let mut heap = std::mem::replace(&mut self.heap, Heap::empty());
        let keeper = self.keeper;
        let groups = keeper.map_or(Vec::new(), |k| (k.groups)(&mut *self.data));
        let alive = heap.collect(|m| self.roots(m), &groups);
        self.heap = heap;
        for (class, id) in std::mem::take(&mut self.heap.dropped) {
            if let Some(f) = class.drop {
                f(&mut *self.data, id);
            }
        }
        if let Some(keeper) = keeper {
            (keeper.done)(&mut *self.data, &alive);
        }
    }

    /// Called between instructions. `temp_base` tells which held values belong to native
    /// functions that still run.
    #[inline]
    pub(crate) fn safe_point(&mut self, temp_base: usize) -> Res<()> {
        self.fuel -= 1;
        if self.fuel > 0
            && self.heap.bytes < self.heap.next_gc
            && self.temp.len() < temp_base + 256
            && !self.stress
        {
            return Ok(());
        }
        self.look_up(temp_base)
    }

    #[inline(never)]
    fn look_up(&mut self, temp_base: usize) -> Res<()> {
        self.temp.truncate(temp_base);
        if self.fuel <= 0 {
            self.refuel(0)?;
        }
        let limit = self.limits.memory;
        if self.heap.bytes >= self.heap.next_gc || self.stress {
            self.gc();
            // Close to the limit there would be a collection after every few objects.
            if self.heap.bytes > limit - limit / 32 {
                // Room for the error itself and for code that cleans up.
                self.heap.next_gc = limit + limit / 8;
                if !self.over_limit {
                    self.over_limit = true;
                    return self.range_error("out of memory");
                }
                // It was told once. Now it may go on until that room is used up.
                if self.heap.bytes > limit + limit / 16 {
                    return Err(Abrupt::Stop(StopReason::Memory));
                }
                return Ok(());
            }
            self.over_limit = false;
            self.heap.next_gc = self.heap.next_gc.min(limit);
        }
        Ok(())
    }

    fn refuel(&mut self, used: u64) -> Res<()> {
        self.fuel = SLICE;
        if self.interrupt.load(Ordering::Relaxed) {
            return Err(Abrupt::Stop(StopReason::Interrupt));
        }
        if self.deadline.is_some_and(|end| Instant::now() >= end) {
            return Err(Abrupt::Stop(StopReason::Budget));
        }
        if let Some(b) = &mut self.budget {
            let step = SLICE as u64 + used;
            if *b < step {
                *b = 0;
                return Err(Abrupt::Stop(StopReason::Budget));
            }
            *b -= step;
        }
        // Native loops have no safe points, so what they add is only checked here.
        if self.heap.bytes > self.limits.memory + self.limits.memory / 4 {
            self.heap.next_gc = 0;
            return self.range_error("out of memory");
        }
        Ok(())
    }

    /// Counts work of a native function, so that long loops there can be stopped too.
    #[inline]
    pub fn tick(&mut self, steps: usize) -> Res<()> {
        self.fuel -= steps as i64;
        if self.fuel <= 0 {
            let more = (-self.fuel) as u64;
            return self.refuel(more);
        }
        Ok(())
    }

    /// Makes sure that this many more bytes fit under the limit.
    pub fn reserve(&mut self, bytes: usize) -> Res<()> {
        if self.heap.bytes.saturating_add(bytes)
            > self.limits.memory.saturating_add(self.limits.memory / 16)
        {
            return self.range_error("out of memory");
        }
        Ok(())
    }

    // Errors

    pub fn throw<T>(&mut self, v: Value) -> Res<T> {
        self.exception = v;
        Err(Abrupt::Throw)
    }

    pub fn type_error<T>(&mut self, message: &str) -> Res<T> {
        let e = self.make_error(self.intr.type_error_proto, message);
        self.throw(e)
    }

    pub fn range_error<T>(&mut self, message: &str) -> Res<T> {
        let e = self.make_error(self.intr.range_error_proto, message);
        self.throw(e)
    }

    pub fn reference_error<T>(&mut self, message: &str) -> Res<T> {
        let e = self.make_error(self.intr.reference_error_proto, message);
        self.throw(e)
    }

    pub fn syntax_error<T>(&mut self, message: &str) -> Res<T> {
        let e = self.make_error(self.intr.syntax_error_proto, message);
        self.throw(e)
    }

    pub(crate) fn make_error(&mut self, proto: ObjId, message: &str) -> Value {
        let trace = self.trace();
        let o = self.object_of(proto, Kind::Error(trace));
        let text = self.heap.str(message);
        self.heap.add_prop(
            o,
            Key::Str(self.names.message),
            Value::str(text),
            attr::HIDDEN,
        );
        Value::obj(o)
    }

    /// An error of the parser, with the place added to the trace.
    pub(crate) fn throw_syntax<T>(
        &mut self,
        script: &Rc<Script>,
        e: &crate::lexer::SyntaxError,
    ) -> Res<T> {
        let proto = if e.too_big {
            self.intr.range_error_proto
        } else {
            self.intr.syntax_error_proto
        };
        let err = self.make_error(proto, &e.message);
        let pre = PreFunc::for_script(FnKind::Script, script.source.len() as u32);
        let entry = TraceEntry {
            info: FuncInfo::new(script.clone(), Rc::new(pre)),
            pos: e.pos,
        };
        if let Some(o) = err.as_obj()
            && let Kind::Error(t) = &mut self.heap.obj_mut(o).kind
        {
            let mut all = vec![entry];
            all.extend(t.iter().cloned());
            *t = all.into();
        }
        self.throw(err)
    }

    /// The calls that are running now, the innermost first.
    pub(crate) fn trace(&self) -> Box<[TraceEntry]> {
        let last = self.frames.len();
        self.frames
            .iter()
            .enumerate()
            .rev()
            .take(10)
            .map(|(i, f)| {
                let pc = if i + 1 == last {
                    self.pc
                } else {
                    f.pc as usize
                };
                TraceEntry {
                    info: f.code.info.clone(),
                    pos: f.code.pos_at(pc.saturating_sub(1)),
                }
            })
            .collect()
    }

    /// The value that was thrown last. The runtime forgets it.
    pub fn take_exception(&mut self) -> Value {
        std::mem::replace(&mut self.exception, Value::UNDEFINED)
    }

    /// Keeps a value alive until the native function that runs now returns.
    pub fn hold(&mut self, v: Value) -> Value {
        self.temp.push(v);
        v
    }

    // Objects

    /// A new object with this prototype.
    pub(crate) fn object_of(&mut self, proto: ObjId, kind: Kind) -> ObjId {
        let shape = self.heap.root_shape(proto);
        let o = self.heap.add_obj(Object::new(shape, kind));
        self.temp.push(Value::obj(o));
        o
    }

    pub fn object(&mut self) -> ObjId {
        self.object_of(self.intr.object_proto, Kind::Ordinary)
    }

    pub fn array(&mut self, items: Vec<Value>) -> ObjId {
        let o = self.object_of(self.intr.array_proto, Kind::Array);
        self.heap.bytes += items.capacity() * 8 + 40;
        let obj = self.heap.obj_mut(o);
        obj.length = items.len() as u32;
        if !items.is_empty() {
            obj.elems = Some(Box::new(Elems::Dense(items)));
        }
        o
    }

    pub fn string(&mut self, text: &str) -> Value {
        let s = self.heap.str(text);
        self.hold(Value::str(s))
    }

    /// A function that carries values. `f` finds them with `Vm::captured`.
    pub fn closure(&mut self, name: &str, len: u8, f: NativeFn, data: Vec<Value>) -> ObjId {
        let name = self.heap.str(name);
        let def = NativeDef {
            name: "",
            len,
            ctor: false,
            f,
            extra: "",
        };
        let c = Kind::Closure(Box::new(NativeClosure { def, name, data }));
        let o = self.object_of(self.intr.function_proto, c);
        self.heap.obj_mut(o).flags |= flag::LAZY;
        o
    }

    pub(crate) fn native(&mut self, def: &'static NativeDef) -> ObjId {
        let o = self.object_of(self.intr.function_proto, Kind::Native(def));
        self.heap.obj_mut(o).flags |= flag::LAZY;
        o
    }

    /// The nth value of the native function that runs now.
    pub fn captured(&self, a: &Args, n: usize) -> Value {
        match &self.heap.obj(a.callee).kind {
            Kind::Closure(c) => c.data.get(n).copied().unwrap_or(Value::UNDEFINED),
            _ => Value::UNDEFINED,
        }
    }

    pub fn set_captured(&mut self, a: &Args, n: usize, v: Value) {
        if let Kind::Closure(c) = &mut self.heap.obj_mut(a.callee).kind
            && let Some(slot) = c.data.get_mut(n)
        {
            *slot = v;
        }
    }

    /// The nth argument, or undefined.
    #[inline]
    pub fn arg(&self, a: &Args, n: usize) -> Value {
        if n < a.len {
            self.stack[a.base + n]
        } else {
            Value::UNDEFINED
        }
    }

    pub fn args(&self, a: &Args) -> &[Value] {
        &self.stack[a.base..a.base + a.len]
    }

    // Calls

    pub fn is_callable(&self, v: Value) -> bool {
        let Some(o) = v.as_obj() else { return false };
        match &self.heap.obj(o).kind {
            Kind::Function { .. } | Kind::Native(_) | Kind::Closure(_) | Kind::Bound(_) => true,
            Kind::Proxy(p) => p.callable,
            _ => false,
        }
    }

    pub fn is_constructor(&self, v: Value) -> bool {
        let Some(o) = v.as_obj() else { return false };
        match &self.heap.obj(o).kind {
            Kind::Function { info, .. } => info.is_ctor(),
            Kind::Native(d) => d.ctor,
            Kind::Closure(c) => c.def.ctor,
            Kind::Bound(b) => self.is_constructor(Value::obj(b.target)),
            Kind::Proxy(p) => p.constructor,
            _ => false,
        }
    }

    /// Calls a function.
    pub fn call(&mut self, f: Value, this: Value, args: &[Value]) -> Res<Value> {
        self.stack.push(f);
        self.stack.push(this);
        self.stack.extend_from_slice(args);
        self.finish_call(args.len(), Value::UNDEFINED)
    }

    /// Like `new f(...args)`.
    pub fn construct(&mut self, f: Value, args: &[Value], new_target: Value) -> Res<Value> {
        self.stack.push(f);
        self.stack.push(Value::EMPTY);
        self.stack.extend_from_slice(args);
        self.finish_call(args.len(), new_target)
    }

    fn finish_call(&mut self, argc: usize, new_target: Value) -> Res<Value> {
        let height = self.stack.len() - argc - 2;
        let pc = self.pc;
        if !self.native_stack.ok() {
            self.stack.truncate(height);
            return self.range_error("too much recursion");
        }
        let before = self.temp.len();
        // Without this, `array.map(f)` would leave its garbage until the end. What native
        // functions hold is below `before`.
        if let Some(o) = self.stack[height].as_obj()
            && matches!(self.heap.obj(o).kind, Kind::Function { .. })
            && let Err(e) = self.safe_point(before)
        {
            self.stack.truncate(height);
            return Err(e);
        }
        let result = match self.invoke(argc, new_target) {
            Ok(Invoked::Done(v)) => Ok(v),
            Ok(Invoked::Frame) => {
                if let Some(f) = self.frames.last_mut() {
                    f.entry = true;
                }
                self.run()
            }
            Err(e) => Err(e),
        };
        self.stack.truncate(height);
        self.pc = pc;
        let v = result?;
        // Whatever the call held is not needed any more, only the result.
        self.temp.truncate(before);
        self.temp.push(v);
        Ok(v)
    }

    /// Starts a call of the function under the last `argc` values of the stack. Native
    /// functions run at once and take everything off the stack.
    pub(crate) fn invoke(&mut self, argc: usize, new_target: Value) -> Res<Invoked> {
        let base = self.stack.len() - argc;
        let Some(callee) = self.stack[base - 2].as_obj() else {
            return self.not_callable(base - 2, new_target);
        };
        let is_new = !new_target.is_undefined();
        let def = match &self.heap.obj(callee).kind {
            Kind::Function { env, info } => {
                let (env, info) = (*env, info.clone());
                return self.push_frame(callee, env, &info, base, argc, new_target);
            }
            Kind::Native(d) => **d,
            Kind::Closure(c) => c.def,
            Kind::Bound(b) => {
                let (target, this) = (b.target, b.this);
                let args = b.args.clone();
                self.tick(1)?;
                self.stack[base - 2] = Value::obj(target);
                if !is_new {
                    self.stack[base - 1] = this;
                }
                let more = args.len();
                self.stack.splice(base..base, args);
                let nt = if new_target == Value::obj(callee) {
                    Value::obj(target)
                } else {
                    new_target
                };
                return self.invoke(argc + more, nt);
            }
            Kind::Proxy(_) => {
                if is_new && !self.is_constructor(Value::obj(callee)) {
                    return self.not_callable(base - 2, new_target);
                }
                let r = crate::builtins::proxy::call(self, callee, base, argc, new_target)?;
                self.stack.truncate(base - 2);
                return Ok(Invoked::Done(r));
            }
            _ => return self.not_callable(base - 2, new_target),
        };
        if is_new && !def.ctor {
            return self.not_callable(base - 2, new_target);
        }
        if !self.native_stack.ok() {
            return self.range_error("too much recursion");
        }
        let args = Args {
            this: self.stack[base - 1],
            base,
            len: argc,
            new_target,
            callee,
        };
        let r = (def.f)(self, &args)?;
        self.stack.truncate(base - 2);
        Ok(Invoked::Done(r))
    }

    #[inline(never)]
    fn not_callable(&mut self, at: usize, new_target: Value) -> Res<Invoked> {
        let v = self.stack[at];
        let what = self.describe(v);
        let kind = if new_target.is_undefined() {
            "a function"
        } else {
            "a constructor"
        };
        self.type_error(&format!("{what} is not {kind}"))
    }

    /// A short text about a value for error messages.
    pub(crate) fn describe(&mut self, v: Value) -> String {
        match v.unpack() {
            Unpacked::Obj(o) => match &self.heap.obj(o).kind {
                Kind::Function { info, .. } if !info.name.get().is_none() => {
                    let name = info.name.get();
                    format!("function {}", self.heap.text(name).to_rust())
                }
                Kind::Array => "array".into(),
                _ if self.is_callable(v) => "function".into(),
                _ => "object".into(),
            },
            Unpacked::Str(s) => {
                let t = self.heap.flat(s);
                let short: String = t.slice(0, t.len().min(40)).to_rust();
                format!("\"{short}\"")
            }
            Unpacked::Sym(_) => "symbol".into(),
            Unpacked::Empty => "undefined".into(),
            _ => match self.to_string(v) {
                Ok(s) => self.heap.flat(s).to_rust(),
                Err(_) => String::new(),
            },
        }
    }

    pub(crate) fn code_of(&mut self, info: &Rc<FuncInfo>) -> Res<Rc<Code>> {
        if let Some(c) = info.code.borrow().as_ref() {
            return Ok(c.clone());
        }
        let result = if info.pre.synthetic {
            let ast = crate::ast::FuncAst::empty();
            crate::emit::compile(&mut self.heap, self.names, self.native_stack, &ast, info)
        } else {
            let env = self.parser_env();
            parser::parse_function(env, info).and_then(|ast| {
                crate::emit::compile(&mut self.heap, self.names, self.native_stack, &ast, info)
            })
        };
        match result {
            Ok(out) => {
                *info.code.borrow_mut() = Some(out.code.clone());
                Ok(out.code)
            }
            Err(e) => self.throw_syntax(&info.script, &e),
        }
    }

    pub(crate) fn parser_env(&mut self) -> parser::Env<'_> {
        let memory = self
            .limits
            .memory
            .saturating_sub(self.heap.bytes)
            .max(1 << 20);
        parser::Env {
            heap: &mut self.heap,
            names: self.names,
            stack: self.native_stack,
            memory,
        }
    }

    fn push_frame(
        &mut self,
        callee: ObjId,
        env: EnvId,
        info: &Rc<FuncInfo>,
        base: usize,
        argc: usize,
        new_target: Value,
    ) -> Res<Invoked> {
        let is_new = !new_target.is_undefined();
        if info.is_class() && !is_new {
            let name = self.describe(Value::obj(callee));
            return self.type_error(&format!("class constructor {name} needs new"));
        }
        if is_new && !info.is_ctor() {
            return self.not_callable(base - 2, new_target);
        }
        if self.frames.len() >= self.limits.call_depth {
            return self.range_error("too much recursion");
        }
        let code = self.code_of(info)?;
        if is_new && info.pre.kind != FnKind::DerivedCtor {
            let proto = self.proto_for(new_target, |i| i.object_proto)?;
            let this = self.object_of(proto, Kind::Ordinary);
            self.stack[base - 1] = Value::obj(this);
        }
        let params = code.params as usize;
        let mut extra = [Value::UNDEFINED; 2];
        let mut extras = 0;
        if code.flags & (code_flag::ARGUMENTS | code_flag::REST) != 0 {
            if code.has(code_flag::ARGUMENTS) {
                extra[0] =
                    self.make_arguments(base, argc, callee, !code.has(code_flag::HAS_CALLEE));
                extras = 1;
            }
            if code.has(code_flag::REST) {
                let rest = if argc > params {
                    self.stack[base + params..].to_vec()
                } else {
                    Vec::new()
                };
                extra[extras] = Value::obj(self.array(rest));
                extras += 1;
            }
        }
        self.stack.resize(base + params, Value::UNDEFINED);
        self.stack.extend_from_slice(&extra[..extras]);
        self.stack
            .resize(base + params + code.locals as usize, Value::UNDEFINED);
        if code.has(code_flag::THIS) && !code.has(code_flag::STRICT) {
            let this = self.stack[base - 1];
            if !this.is_obj() {
                self.stack[base - 1] = if this.is_nullish() {
                    Value::obj(self.global)
                } else {
                    Value::obj(self.to_object(this)?)
                };
            }
        }
        if let Some(f) = self.frames.last_mut() {
            f.pc = self.pc as u32;
        }
        let co = if code.has(code_flag::COROUTINE) {
            self.new_coroutine(info)
        } else {
            ObjId::NONE
        };
        self.frames.push(Frame {
            code,
            func: callee,
            pc: 0,
            base: base as u32,
            env,
            new_target,
            handlers: Vec::new(),
            entry: false,
            co,
        });
        Ok(Invoked::Frame)
    }

    fn make_arguments(&mut self, base: usize, argc: usize, callee: ObjId, strict: bool) -> Value {
        let items = self.stack[base..base + argc].to_vec();
        let o = self.object_of(self.intr.object_proto, Kind::Arguments);
        self.heap.bytes += items.len() * 8;
        self.heap.obj_mut(o).elems = Some(Box::new(Elems::Dense(items)));
        self.heap.add_prop(
            o,
            Key::Str(self.names.length),
            Value::int(argc as i32),
            attr::HIDDEN,
        );
        if strict {
            let thrower = self.intr.thrower;
            self.heap
                .add_prop(o, Key::Str(self.names.callee), thrower, attr::ACCESSOR);
        } else {
            self.heap.add_prop(
                o,
                Key::Str(self.names.callee),
                Value::obj(callee),
                attr::HIDDEN,
            );
        }
        self.heap.add_prop(
            o,
            Key::Sym(self.syms.iterator),
            self.intr.array_values,
            attr::HIDDEN,
        );
        Value::obj(o)
    }

    /// The prototype for an object that `new_target` makes.
    pub(crate) fn proto_for(
        &mut self,
        new_target: Value,
        default: fn(&Intrinsics) -> ObjId,
    ) -> Res<ObjId> {
        let Some(nt) = new_target.as_obj() else {
            return Ok(default(&self.intr));
        };
        let key = Key::Str(self.names.prototype);
        if let Some(p) = self.get(nt, key)?.as_obj() {
            return Ok(p);
        }
        // Looking for the realm of the function fails for a proxy that was revoked.
        let mut f = nt;
        loop {
            f = match &self.heap.obj(f).kind {
                Kind::Proxy(p) if p.handler.is_none() => {
                    return self.type_error("the proxy was revoked");
                }
                Kind::Proxy(p) => p.target,
                Kind::Bound(b) => b.target,
                _ => return Ok(default(&self.intr)),
            };
        }
    }

    /// Runs the frame on top until it returns.
    pub(crate) fn run(&mut self) -> Res<Value> {
        let temp_base = self.temp.len();
        let first = self.frames.len();
        loop {
            match self.exec(temp_base) {
                Ok(v) => return Ok(v),
                Err(e) => {
                    debug_assert!(self.frames.len() >= first);
                    if let Some(end) = self.unwind(e) {
                        return end;
                    }
                }
            }
        }
    }

    /// Finds the handler of an error. Gives the result if the outermost frame ended.
    pub(crate) fn unwind(&mut self, e: Abrupt) -> Option<Res<Value>> {
        loop {
            let f = self.frames.last_mut()?;
            let base = f.base as usize;
            if e == Abrupt::Throw
                && let Some(h) = f.handlers.pop()
            {
                f.pc = h.pc;
                f.env = h.env;
                self.stack.truncate(base + h.stack as usize);
                self.stack.push(self.exception);
                self.exception = Value::UNDEFINED;
                return None;
            }
            let (entry, co) = (f.entry, f.co);
            self.frames.pop();
            self.stack.truncate(base - 2);
            if !co.is_none() {
                match self.coroutine_failed(co, e) {
                    // An async function gives a promise even if it fails.
                    Ok(v) if entry => return Some(Ok(v)),
                    Ok(v) => {
                        self.stack.push(v);
                        return None;
                    }
                    Err(e) if entry => return Some(Err(e)),
                    Err(_) => continue,
                }
            }
            if entry {
                return Some(Err(e));
            }
        }
    }

    /// Runs `f` as the outermost use of the runtime, or inside another one.
    pub(crate) fn outermost<T>(&mut self, f: impl FnOnce(&mut Vm) -> Res<T>) -> Res<T> {
        if self.depth == 0 {
            self.native_stack = Stack::from_here(self.limits.native_stack);
            self.fuel = self.fuel.min(SLICE);
            self.over_limit = false;
        }
        self.depth += 1;
        let temp = self.temp.len();
        let r = f(self);
        self.depth -= 1;
        if self.depth == 0 {
            self.temp.truncate(temp);
        }
        r
    }
}
