//! What a program that uses the engine sees.

use std::any::Any;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crate::bind::{Interface, Keeper};
use crate::builtins::Intrinsics;
use crate::generator::Outcome;
use crate::heap::Heap;
use crate::host::{Host, ImportId};
use crate::limits::{Limits, Stack};
use crate::names::Names;
use crate::object::*;
use crate::string::Text;
use crate::symbols::Symbols;
use crate::value::*;
use crate::vm::{Abrupt, Args, NativeFn, Res, StopReason, Vm};

/// A world of objects. It belongs to one thread.
pub struct Runtime {
    vm: Vm,
}

/// Keeps a value of a script alive. Give it back with `Runtime::release`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Handle(pub(crate) u32);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ModuleId(u32);

/// Stops the script from another thread.
#[derive(Clone)]
pub struct Interrupter(Arc<AtomicBool>);

impl Interrupter {
    /// The script stops soon, and all later ones until `Runtime::clear_interrupt`.
    pub fn interrupt(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Where a function was when an error was made.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TraceLine {
    pub function: String,
    pub file: String,
    pub line: u32,
    pub column: u32,
}

/// Why a script failed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ScriptError {
    /// It threw something that nobody caught.
    Thrown {
        /// The name of the error, such as `TypeError`. Empty if something else was thrown.
        name: String,
        message: String,
        /// The innermost call first. Empty if something else than an error was thrown.
        trace: Vec<TraceLine>,
    },
    Stopped(StopReason),
}

impl std::fmt::Display for ScriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            ScriptError::Thrown {
                name,
                message,
                trace,
            } => {
                match (name.is_empty(), message.is_empty()) {
                    (true, _) => write!(f, "{message}")?,
                    (_, true) => write!(f, "{name}")?,
                    _ => write!(f, "{name}: {message}")?,
                }
                if let Some(t) = trace.first() {
                    write!(f, " ({}:{}:{})", t.file, t.line, t.column)?;
                }
                Ok(())
            }
            ScriptError::Stopped(StopReason::Budget) => write!(f, "the script took too long"),
            ScriptError::Stopped(StopReason::Interrupt) => write!(f, "the script was stopped"),
            ScriptError::Stopped(StopReason::Memory) => {
                write!(f, "the script used too much memory")
            }
        }
    }
}

impl std::error::Error for ScriptError {}

impl Runtime {
    pub fn new(limits: Limits, mut host: Box<dyn Host>) -> Runtime {
        let mut heap = Heap::new();
        let names = Names::new(&mut heap);
        let syms = Symbols::new(&mut heap);
        let intr = Intrinsics::create(&mut heap);
        let shape = heap.root_shape(ObjId::NONE);
        let mut lexical = Object::new(shape, Kind::Ordinary);
        // Both can change their layout after a place in them was remembered.
        lexical.flags = flag::IS_PROTO;
        let lexical = heap.add_obj(lexical);
        let global = intr.global;
        let random = host.seed() | 1;
        let vm = Vm {
            heap,
            names,
            syms,
            intr,
            global,
            lexical,
            stack: Vec::new(),
            frames: Vec::new(),
            temp: Vec::new(),
            exception: Value::UNDEFINED,
            limits,
            native_stack: Stack::from_here(limits.native_stack),
            depth: 0,
            fuel: 0,
            budget: None,
            deadline: None,
            interrupt: Arc::default(),
            pc: 0,
            outcome: Outcome::Return,
            jobs: VecDeque::new(),
            modules: Vec::new(),
            module_order: 0,
            host,
            data: Box::new(()),
            handles: Vec::new(),
            free_handles: Vec::new(),
            random,
            over_limit: false,
            stress: false,
            last_match: None,
            regexp_input: Value::UNDEFINED,
            rejected: Vec::new(),
            joining: Vec::new(),
            internal: Vec::new(),
            patterns: Default::default(),
            classes: Default::default(),
            keeper: None,
        };
        Runtime { vm }
    }

    /// How many steps scripts may still make. `None` means no end.
    pub fn set_budget(&mut self, steps: Option<u64>) {
        self.vm.budget = steps;
        self.vm.fuel = 0;
    }

    pub fn budget(&self) -> Option<u64> {
        self.vm.budget
    }

    /// Scripts are stopped at this time, as if their budget was used up.
    pub fn set_deadline(&mut self, end: Option<Instant>) {
        self.vm.deadline = end;
        self.vm.fuel = 0;
    }

    /// Adds the classes of the host. Must come before everything else. `global` is the place
    /// of the class for the global object.
    pub fn add_classes(&mut self, table: &'static [Interface], global: u16) {
        self.vm.add_classes(table, global);
    }

    /// Lets the host tell which of its objects belong together.
    pub fn set_keeper(&mut self, keeper: Keeper) {
        self.vm.keeper = Some(keeper);
    }

    pub fn interrupter(&self) -> Interrupter {
        Interrupter(self.vm.interrupt.clone())
    }

    pub fn clear_interrupt(&mut self) {
        self.vm.interrupt.store(false, Ordering::Relaxed);
    }

    /// Runs a script. The value of its last expression is good until the next call.
    pub fn eval(&mut self, name: &str, source: &str) -> Result<Value, ScriptError> {
        self.enter(|vm| vm.run_script(name, source.as_bytes()))
    }

    /// Lets native code work with the engine.
    pub fn enter<T>(&mut self, f: impl FnOnce(&mut Vm) -> Res<T>) -> Result<T, ScriptError> {
        let r = self.vm.outermost(f);
        r.map_err(|e| self.error(e))
    }

    /// Calls a function of a script.
    pub fn call(&mut self, f: Value, this: Value, args: &[Value]) -> Result<Value, ScriptError> {
        self.enter(|vm| vm.call(f, this, args))
    }

    /// Runs waiting jobs, such as the functions given to `then`. If one throws, its error is
    /// given back; call again for the rest.
    pub fn run_jobs(&mut self) -> Result<(), ScriptError> {
        while self.enter(|vm| vm.run_job())? {}
        self.vm.tell_rejections();
        Ok(())
    }

    pub fn has_jobs(&self) -> bool {
        !self.vm.jobs.is_empty()
    }

    // Modules

    /// Reads a module and the ones it needs, connects them and starts them. The value is a
    /// promise for the end.
    pub fn run_module(&mut self, name: &str, source: &str) -> Result<Value, ScriptError> {
        self.enter(|vm| {
            let m = match vm.find_module(name, StrId::NONE) {
                Some(m) => m,
                None => vm.add_module(name, source, StrId::NONE)?,
            };
            vm.run_module(m).map(Value::obj)
        })
    }

    /// Reads a module without running it.
    pub fn parse_module(&mut self, name: &str, source: &str) -> Result<ModuleId, ScriptError> {
        self.enter(|vm| match vm.find_module(name, StrId::NONE) {
            Some(m) => Ok(ModuleId(m)),
            None => vm.add_module(name, source, StrId::NONE).map(ModuleId),
        })
    }

    /// What a module asks for, as it is written there.
    pub fn module_requests(&self, m: ModuleId) -> Vec<String> {
        self.vm.module_requests(m.0)
    }

    /// Ends an `import()` for which the host answered `Loaded::Later`.
    pub fn finish_import(
        &mut self,
        id: ImportId,
        name: &str,
        source: Result<&str, &str>,
    ) -> Result<(), ScriptError> {
        self.enter(|vm| vm.finish_import(id, name, source))
    }

    // Values

    pub fn global(&self) -> ObjId {
        self.vm.global
    }

    /// Adds a native function to the global object.
    pub fn define_function(&mut self, name: &str, len: u8, f: NativeFn) -> Result<(), ScriptError> {
        self.enter(|vm| {
            let f = vm.closure(name, len, f, Vec::new());
            vm.define_hidden(vm.global, name, Value::obj(f))
        })
    }

    pub fn keep(&mut self, v: Value) -> Handle {
        Handle(self.vm.keep(v))
    }

    pub fn kept(&self, h: Handle) -> Value {
        self.vm.handles[h.0 as usize]
    }

    pub fn release(&mut self, h: Handle) {
        self.vm.drop_kept(h.0);
    }

    /// Data that native functions find in `Vm::data`.
    pub fn set_data(&mut self, data: Box<dyn Any>) {
        self.vm.data = data;
    }

    pub fn data(&mut self) -> &mut dyn Any {
        &mut *self.vm.data
    }

    // Memory

    /// Bytes on the heap, roughly.
    pub fn memory(&self) -> usize {
        self.vm.heap.bytes
    }

    /// Frees everything that scripts cannot reach.
    pub fn collect_garbage(&mut self) {
        self.vm.gc();
    }

    /// Collects at every step. Finds values that nobody holds.
    #[doc(hidden)]
    pub fn set_stress(&mut self, on: bool) {
        self.vm.stress = on;
    }

    fn error(&mut self, e: Abrupt) -> ScriptError {
        match e {
            Abrupt::Stop(r) => {
                // Nothing of the stopped script can go on.
                self.vm.stack.clear();
                self.vm.frames.clear();
                self.vm.joining.clear();
                ScriptError::Stopped(r)
            }
            Abrupt::Throw => {
                let v = self.vm.take_exception();
                self.vm.describe_error(v)
            }
        }
    }

    /// What is known about a thrown value, for example the reason of a rejected promise.
    pub fn describe_error(&mut self, v: Value) -> ScriptError {
        self.vm.describe_error(v)
    }
}

impl Vm {
    /// Keeps a value alive until `drop_kept`.
    pub fn keep(&mut self, v: Value) -> u32 {
        match self.free_handles.pop() {
            Some(i) => {
                self.handles[i as usize] = v;
                i
            }
            None => {
                self.handles.push(v);
                self.handles.len() as u32 - 1
            }
        }
    }

    pub fn drop_kept(&mut self, i: u32) {
        self.handles[i as usize] = Value::UNDEFINED;
        self.free_handles.push(i);
    }

    /// The value of `keep`.
    pub fn kept(&self, i: u32) -> Value {
        self.handles[i as usize]
    }

    /// The key for a property name. `"3"` gives the same key as the number 3.
    pub fn key(&mut self, name: &str) -> Key {
        let key = self.heap.key(name);
        self.hold_key(key)
    }

    /// The text of a string without a copy, for those that are not a chain of parts.
    pub fn text(&mut self, s: StrId) -> Text<'_> {
        self.heap.flat(s)
    }

    /// A new object with a certain prototype, or with none.
    pub fn object_with(&mut self, proto: Option<ObjId>) -> ObjId {
        self.object_of(proto.unwrap_or(ObjId::NONE), Kind::Ordinary)
    }

    /// A native function that works with `new` and has this prototype. `f` makes the object
    /// itself, with the prototype from `Vm::new_proto`, so that scripts can extend the class.
    pub fn class(&mut self, name: &str, len: u8, f: NativeFn, proto: ObjId) -> Res<ObjId> {
        let c = self.closure(name, len, f, vec![Value::obj(proto)]);
        if let Kind::Closure(c) = &mut self.heap.obj_mut(c).kind {
            c.def.ctor = true;
        }
        let key = Key::Str(self.names.prototype);
        self.define(c, key, crate::props::Desc::data(Value::obj(proto), 0))?;
        self.define_hidden(proto, "constructor", Value::obj(c))?;
        Ok(c)
    }

    /// In a function made with `Vm::class`: the prototype for the new object. Throws if the
    /// function was called without `new`.
    pub fn new_proto(&mut self, a: &Args) -> Res<ObjId> {
        let Some(target) = a.new_target.as_obj() else {
            return self.type_error("this class needs new");
        };
        let own = self.captured(a, 0).as_obj().unwrap_or(ObjId::NONE);
        if target == a.callee {
            return Ok(own);
        }
        let v = self.get(target, Key::Str(self.names.prototype))?;
        Ok(v.as_obj().unwrap_or(own))
    }

    /// Adds a property that `for in` does not show, as built-in functions have.
    pub fn define_hidden(&mut self, o: ObjId, name: &str, v: Value) -> Res<()> {
        let key = self.key(name);
        self.define(o, key, crate::props::Desc::data(v, attr::HIDDEN))
    }

    /// Adds an accessor property.
    pub fn define_accessor(&mut self, o: ObjId, name: &str, get: Value, set: Value) -> Res<()> {
        let key = self.key(name);
        let attrs = attr::E | attr::C;
        self.define(
            o,
            key,
            crate::props::Desc {
                get: Some(get),
                set: Some(set),
                mask: attrs,
                attrs,
                ..Default::default()
            },
        )
    }

    /// An object that stands for something of the host.
    pub fn host_object(&mut self, class: &'static HostClass, id: u64, proto: ObjId) -> ObjId {
        self.object_of(proto, Kind::Host(Box::new(HostData { class, id })))
    }

    /// The class and id of a host object.
    pub fn host_data(&self, v: Value) -> Option<(&'static HostClass, u64)> {
        match &self.heap.obj(v.as_obj()?).kind {
            Kind::Host(h) => Some((h.class, h.id)),
            _ => None,
        }
    }

    /// Runs a function after the current script, before anything else.
    pub fn queue_job(&mut self, f: Value, args: Vec<Value>) {
        self.jobs
            .push_back(crate::builtins::promise::Job::Call(f, args));
    }

    /// A new promise. Settle it with `settle`.
    pub fn new_promise(&mut self) -> ObjId {
        crate::builtins::promise::new(self)
    }

    /// Ends a promise with a value, or with an error.
    pub fn settle(&mut self, p: ObjId, r: Result<Value, Value>) {
        if !matches!(self.heap.obj(p).kind, Kind::Promise(_)) {
            return;
        }
        match r {
            Ok(v) => crate::builtins::promise::resolve(self, p, v),
            Err(e) => crate::builtins::promise::reject(self, p, e),
        }
    }

    /// What a promise ended with. `None` if it still waits or is no promise.
    pub fn promise_result(&mut self, p: ObjId) -> Option<Result<Value, Value>> {
        if !matches!(self.heap.obj(p).kind, Kind::Promise(_)) {
            return None;
        }
        crate::builtins::promise::result(self, p)
    }

    /// Takes the bytes out of an `ArrayBuffer`, for example to give them to a worker. The
    /// script keeps an empty one. `None` if it is something else.
    pub fn detach_buffer(&mut self, o: ObjId) -> Option<Vec<u8>> {
        if !matches!(self.heap.obj(o).kind, Kind::Buffer(_)) {
            return None;
        }
        Some(crate::builtins::typed::detach(self, o))
    }

    /// A new `ArrayBuffer` with these bytes.
    pub fn new_buffer(&mut self, bytes: Vec<u8>) -> Res<ObjId> {
        crate::builtins::typed::with_bytes(self, bytes)
    }

    /// What is in an `ArrayBuffer`, or in the part of it that a view shows.
    pub fn bytes(&self, v: Value) -> Option<&[u8]> {
        crate::builtins::typed::bytes(self, v.as_obj()?)
    }

    /// A string as UTF-8, where lone halves of signs are allowed in the same form.
    pub fn string_bytes(&mut self, s: StrId) -> Vec<u8> {
        crate::string::to_wtf8(self.heap.flat(s))
    }

    /// The string for the bytes of `string_bytes`. Others give a strange one.
    pub fn string_from(&mut self, bytes: &[u8]) -> Value {
        let s = self.heap.string(crate::string::from_wtf8(bytes));
        self.hold(Value::str(s))
    }

    /// Makes an object look like `undefined` to `typeof`, `==` and conditions. The web needs
    /// this for `document.all`.
    pub fn look_undefined(&mut self, o: ObjId) {
        self.heap.obj_mut(o).flags |= flag::HTMLDDA;
    }

    /// The name of the function that made an object, if it can be found without running
    /// a script.
    fn class_name(&mut self, o: ObjId) -> String {
        let mut cur = o;
        while !cur.is_none() && !matches!(self.heap.obj(cur).kind, Kind::Proxy(_) | Kind::Host(_)) {
            if let Ok(Some(own)) = self.own_plain(cur, Key::Str(self.names.constructor)) {
                if let Some(c) = own.value.as_obj()
                    && let Kind::Function { info, .. } = &self.heap.obj(c).kind
                    && !info.name.get().is_none()
                {
                    return self.heap.text(info.name.get()).to_rust();
                }
                break;
            }
            cur = self.heap.proto(cur);
        }
        String::new()
    }

    pub(crate) fn describe_error(&mut self, v: Value) -> ScriptError {
        let mut trace = Vec::new();
        let (mut name, mut message) = (String::new(), String::new());
        if let Some(o) = v.as_obj() {
            if let Kind::Error(t) = &self.heap.obj(o).kind {
                for t in t.clone().iter() {
                    let (line, column) = t.info.script.line_column(t.pos);
                    let n = t.info.name.get();
                    let function = if n.is_none() {
                        String::new()
                    } else {
                        self.heap.text(n).to_rust()
                    };
                    trace.push(TraceLine {
                        function,
                        file: t.info.script.name.clone(),
                        line,
                        column,
                    });
                }
            }
            // Only stored texts are read, so that no script runs here.
            for (key, to) in [
                (self.names.name, &mut name),
                (self.names.message, &mut message),
            ] {
                let mut cur = o;
                while !cur.is_none()
                    && !matches!(self.heap.obj(cur).kind, Kind::Proxy(_) | Kind::Host(_))
                {
                    if let Ok(Some(own)) = self.own_plain(cur, Key::Str(key)) {
                        if let Some(s) = own.value.as_str() {
                            *to = self.heap.flat(s).to_rust();
                        }
                        break;
                    }
                    cur = self.heap.proto(cur);
                }
            }
            // Some sites throw objects of their own. Their class says what they are.
            if name.is_empty() {
                name = self.class_name(o);
            }
            if name.is_empty() && message.is_empty() {
                message = self.describe(v);
            }
        } else {
            message = self.describe(v);
        }
        ScriptError::Thrown {
            name,
            message,
            trace,
        }
    }
}
