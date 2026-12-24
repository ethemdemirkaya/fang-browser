//! Modules: loading, connecting names and running them in the right order.

use std::rc::Rc;

use crate::ast::{ModuleAst, Reexport};
use crate::builtins::promise::{self, Cap, Reaction};
use crate::code::*;
use crate::heap::Marker;
use crate::host::{ImportId, Loaded};
use crate::object::*;
use crate::props::Own;
use crate::value::*;
use crate::vm::{Abrupt, Res, Vm};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    New,
    Linked,
    /// It runs, or one that it needs.
    Running,
    /// Started, but waits for something.
    Waiting,
    Done,
}

/// Where the value of an export is.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Target {
    Var(EnvId, u32),
    /// All exports of a module, by its number.
    Namespace(u32),
}

pub(crate) struct Module {
    /// The full name, and the kind for things like JSON.
    name: String,
    kind: StrId,
    state: State,
    ast: ModuleAst,
    /// Numbers of the modules it asks for, in the order of `ast.requests`.
    deps: Vec<u32>,
    scope: Option<Rc<StaticScope>>,
    env: EnvId,
    co: ObjId,
    /// For the end, if somebody asked for it.
    promise: ObjId,
    error: Option<Value>,
    /// The module of its cycle that was started first.
    root: u32,
    /// The first module on the way here that it needs in turn.
    first: u32,
    /// Its turn among the modules that wait.
    order: Option<u32>,
    /// How many modules it waits for.
    pending: u32,
    /// The modules that wait for it.
    parents: Vec<u32>,
    namespace: ObjId,
    meta: ObjId,
    /// Sorted by name, made when first needed.
    exports: Option<Vec<(StrId, Target)>>,
}

impl Module {
    pub fn trace(&self, m: &mut Marker) {
        m.str(self.kind);
        m.env(self.env);
        for o in [self.co, self.promise, self.namespace, self.meta] {
            m.obj(o);
        }
        if let Some(e) = self.error {
            m.value(e);
        }
        if let Some(s) = &self.scope {
            m.scope(s);
        }
        let a = &self.ast;
        a.requests
            .iter()
            .chain(&a.attributes)
            .for_each(|&s| m.str(s));
        for i in &a.imports {
            m.str(i.local);
            m.str(i.name.unwrap_or(StrId::NONE));
        }
        a.exports.iter().for_each(|e| {
            m.str(e.0);
            m.str(e.1);
        });
        for r in &a.reexports {
            match r {
                Reexport::Name(_, x, y) => {
                    m.str(*x);
                    m.str(*y);
                }
                Reexport::Namespace(_, x) => m.str(*x),
                Reexport::All(_) => {}
            }
        }
        for (n, t) in self.exports.iter().flatten() {
            m.str(*n);
            if let Target::Var(env, _) = t {
                m.env(*env);
            }
        }
    }
}

enum Found {
    Target(Target),
    Missing,
    /// Two `export *` give different things.
    Ambiguous,
}

impl Vm {
    fn module(&self, m: u32) -> &Module {
        &self.modules[m as usize]
    }

    /// Reads a module and runs it only up to its variables.
    pub(crate) fn add_module(&mut self, name: &str, source: &str, kind: StrId) -> Res<u32> {
        let id = self.modules.len() as u32;
        let mut module = Module {
            name: name.into(),
            kind,
            state: State::New,
            ast: ModuleAst::default(),
            deps: Vec::new(),
            scope: None,
            env: EnvId::NONE,
            co: ObjId::NONE,
            promise: ObjId::NONE,
            error: None,
            root: id,
            first: 0,
            order: None,
            pending: 0,
            parents: Vec::new(),
            namespace: ObjId::NONE,
            meta: ObjId::NONE,
            exports: None,
        };
        if !kind.is_none() {
            let text = self.string(source);
            let v = if self.heap.text(kind).is("json") {
                crate::builtins::json::parse_value(self, text)?
            } else if self.heap.text(kind).is("text") {
                text
            } else {
                let kind = self.heap.text(kind).to_rust();
                return self.type_error(&format!("unknown module type '{kind}'"));
            };
            let var = StaticVar {
                name: self.names.default,
                kind: crate::ast::DeclKind::Var,
            };
            module.scope = Some(Rc::new(StaticScope {
                parent: None,
                kind: StaticKind::Plain,
                vars: vec![var],
                mark: Default::default(),
            }));
            module.env = self.heap.env(EnvId::NONE, Box::new([v]));
            module
                .ast
                .exports
                .push((self.names.default, self.names.default));
            module.state = State::Done;
            self.modules.push(module);
            return Ok(id);
        }
        let script = self.new_script(name, source.as_bytes(), true);
        script.module.set(Some(id));
        let (info, out, ast) = self.compile_script(&script, FnKind::Module, false, 0, None)?;
        let f = self.function(info, EnvId::NONE);
        module.scope = out.scope;
        module.ast = ast.map(|a| *a).unwrap_or_default();
        // It must be in the list before anything runs, so that the collector sees its names.
        self.modules.push(module);
        let co = match self.call(Value::obj(f), Value::UNDEFINED, &[]) {
            Ok(v) => v.as_obj().unwrap_or(ObjId::NONE),
            Err(e) => {
                self.modules.pop();
                return Err(e);
            }
        };
        let env = self.coroutine_env(co);
        let module = &mut self.modules[id as usize];
        module.co = co;
        module.env = env;
        Ok(id)
    }

    pub(crate) fn find_module(&self, name: &str, kind: StrId) -> Option<u32> {
        self.modules
            .iter()
            .position(|m| m.name == name && m.kind == kind)
            .map(|i| i as u32)
    }

    /// Loads everything a module needs, also indirectly.
    fn load_deps(&mut self, m: u32) -> Res<()> {
        let mut todo = vec![m];
        while let Some(m) = todo.pop() {
            let done = self.module(m).deps.len();
            let count = self.module(m).ast.requests.len();
            let from = self.module(m).name.clone();
            for i in done..count {
                let (request, kind) = (
                    self.module(m).ast.requests[i],
                    self.module(m).ast.attributes[i],
                );
                let request = self.heap.text(request).to_rust();
                let d = self.load(&request, &from, kind, None)?;
                let Some(d) = d else {
                    return self.type_error("the module is not ready");
                };
                self.modules[m as usize].deps.push(d);
                todo.push(d);
            }
        }
        Ok(())
    }

    /// The number of a module, or nothing if the host brings it later.
    fn load(
        &mut self,
        request: &str,
        from: &str,
        kind: StrId,
        import: Option<ImportId>,
    ) -> Res<Option<u32>> {
        let name = match self.ask_host(|h| h.resolve_module(request, from)) {
            Ok(n) => n,
            Err(e) => return self.type_error(&e),
        };
        if let Some(m) = self.find_module(&name, kind) {
            return Ok(Some(m));
        }
        match self.ask_host(|h| h.load_module(&name, import)) {
            Loaded::Source(s) => self.add_module(&name, &s, kind).map(Some),
            Loaded::Later if import.is_some() => Ok(None),
            Loaded::Later => self.type_error(&format!("module '{name}' is not ready")),
            Loaded::Failed(e) => self.type_error(&format!("cannot load module '{name}': {e}")),
        }
    }

    fn slot(&self, m: u32, name: StrId) -> Option<Target> {
        let module = self.module(m);
        let i = module
            .scope
            .as_ref()?
            .vars
            .iter()
            .position(|v| v.name == name)?;
        Some(Target::Var(module.env, i as u32))
    }

    /// `ResolveExport`
    fn resolve(&mut self, m: u32, name: StrId, seen: &mut Vec<(u32, StrId)>) -> Found {
        if seen.contains(&(m, name)) || !self.native_stack.ok() {
            return Found::Missing;
        }
        seen.push((m, name));
        let ast = &self.module(m).ast;
        if let Some(&(local, _)) = ast.exports.iter().find(|e| e.1 == name) {
            // An imported name that is exported again belongs to the other module.
            if let Some(i) = ast.imports.iter().find(|i| i.local == local) {
                let (d, outer) = (self.module(m).deps[i.request as usize], i.name);
                return match outer {
                    Some(n) => self.resolve(d, n, seen),
                    None => Found::Target(Target::Namespace(d)),
                };
            }
            return match self.slot(m, local) {
                Some(t) => Found::Target(t),
                None => Found::Missing,
            };
        }
        let mut all = Vec::new();
        for r in &ast.reexports {
            match *r {
                Reexport::Name(r, theirs, ours) if ours == name => {
                    let d = self.module(m).deps[r as usize];
                    return self.resolve(d, theirs, seen);
                }
                Reexport::Namespace(r, ours) if ours == name => {
                    return Found::Target(Target::Namespace(self.module(m).deps[r as usize]));
                }
                Reexport::All(r) => all.push(self.module(m).deps[r as usize]),
                _ => {}
            }
        }
        if name == self.names.default {
            return Found::Missing;
        }
        let mut found = None;
        for d in all {
            match self.resolve(d, name, seen) {
                Found::Target(t) => match found {
                    Some(old) if old != t => return Found::Ambiguous,
                    _ => found = Some(t),
                },
                Found::Missing => {}
                Found::Ambiguous => return Found::Ambiguous,
            }
        }
        found.map_or(Found::Missing, Found::Target)
    }

    fn export_names(&self, m: u32, seen: &mut Vec<u32>, out: &mut Vec<StrId>) {
        if seen.contains(&m) {
            return;
        }
        seen.push(m);
        let first = seen.len() == 1;
        let ast = &self.module(m).ast;
        let mut add = |n: StrId| {
            if !out.contains(&n) && (first || n != self.names.default) {
                out.push(n);
            }
        };
        ast.exports.iter().for_each(|e| add(e.1));
        let mut all = Vec::new();
        for r in &ast.reexports {
            match r {
                Reexport::Name(_, _, n) | Reexport::Namespace(_, n) => add(*n),
                Reexport::All(r) => all.push(self.module(m).deps[*r as usize]),
            }
        }
        for d in all {
            self.export_names(d, seen, out);
        }
    }

    /// Connects the names of a module and of all it needs.
    fn link(&mut self, m: u32) -> Res<()> {
        let mut todo = vec![m];
        let mut order = Vec::new();
        while let Some(m) = todo.pop() {
            if self.module(m).state == State::New && !order.contains(&m) {
                order.push(m);
                todo.extend(self.module(m).deps.iter().copied());
            }
        }
        for &m in &order {
            for i in 0..self.module(m).ast.reexports.len() {
                if let Reexport::Name(_, _, ours) = self.module(m).ast.reexports[i] {
                    self.must_resolve(m, ours)?;
                }
            }
            for i in 0..self.module(m).ast.imports.len() {
                let imp = &self.module(m).ast.imports[i];
                let (d, name, local) = (
                    self.module(m).deps[imp.request as usize],
                    imp.name,
                    imp.local,
                );
                let t = match name {
                    Some(n) => self.must_resolve(d, n)?,
                    None => Target::Namespace(d),
                };
                let v = match t {
                    Target::Var(env, slot) => {
                        Value::obj(self.object_of(ObjId::NONE, Kind::Binding(env, slot)))
                    }
                    Target::Namespace(d) => Value::obj(self.namespace(d)?),
                };
                if let Some(Target::Var(env, slot)) = self.slot(m, local) {
                    self.heap.env_mut(env).vars[slot as usize] = v;
                }
            }
        }
        for m in order {
            self.modules[m as usize].state = State::Linked;
        }
        Ok(())
    }

    fn must_resolve(&mut self, m: u32, name: StrId) -> Res<Target> {
        match self.resolve(m, name, &mut Vec::new()) {
            Found::Target(t) => Ok(t),
            Found::Missing => {
                let text = format!(
                    "module '{}' has no export '{}'",
                    self.module(m).name,
                    self.heap.text(name).to_rust()
                );
                self.syntax_error(&text)
            }
            Found::Ambiguous => {
                let text = format!(
                    "export '{}' of module '{}' is ambiguous",
                    self.heap.text(name).to_rust(),
                    self.module(m).name
                );
                self.syntax_error(&text)
            }
        }
    }

    pub(crate) fn namespace(&mut self, m: u32) -> Res<ObjId> {
        if !self.module(m).namespace.is_none() {
            return Ok(self.module(m).namespace);
        }
        let o = self.object_of(ObjId::NONE, Kind::Namespace(m));
        self.modules[m as usize].namespace = o;
        let tag = self.heap.intern("Module");
        self.heap
            .add_prop(o, Key::Sym(self.syms.to_string_tag), Value::str(tag), 0);
        self.heap.obj_mut(o).flags |= flag::NO_NEW;
        Ok(o)
    }

    fn ns_exports(&mut self, m: u32) {
        if self.module(m).exports.is_some() {
            return;
        }
        let mut names = Vec::new();
        self.export_names(m, &mut Vec::new(), &mut names);
        let mut out = Vec::new();
        for n in names {
            if let Found::Target(t) = self.resolve(m, n, &mut Vec::new()) {
                out.push((n, t));
            }
        }
        out.sort_by(|a, b| self.heap.text(a.0).compare(self.heap.text(b.0)));
        self.modules[m as usize].exports = Some(out);
    }

    /// Loads, connects and runs a module. Gives a promise.
    pub(crate) fn run_module(&mut self, m: u32) -> Res<ObjId> {
        self.load_deps(m)?;
        self.link(m)?;
        self.evaluate(m)
    }

    // Running follows the standard closely (`Evaluate` and what it uses), because the order
    // in which modules with `await` run can be seen by scripts.

    fn evaluate(&mut self, m: u32) -> Res<ObjId> {
        let m = match self.module(m).state {
            State::Waiting | State::Done => self.module(m).root,
            _ => m,
        };
        if !self.module(m).promise.is_none() {
            return Ok(self.module(m).promise);
        }
        let done = promise::new(self);
        self.modules[m as usize].promise = done;
        let mut open = Vec::new();
        match self.evaluate_inner(m, &mut open, 0) {
            Ok(_) => {
                if self.module(m).order.is_none() {
                    promise::resolve(self, done, Value::UNDEFINED);
                }
            }
            Err(Abrupt::Throw) => {
                let e = self.take_exception();
                for x in open {
                    let x = &mut self.modules[x as usize];
                    x.state = State::Done;
                    x.error = Some(e);
                }
                promise::reject(self, done, e);
            }
            Err(stop) => return Err(stop),
        }
        Ok(done)
    }

    /// Runs a module after the ones it needs. `open` holds the modules that may still turn
    /// out to be part of a cycle.
    fn evaluate_inner(&mut self, m: u32, open: &mut Vec<u32>, mut index: u32) -> Res<u32> {
        match self.module(m).state {
            State::Waiting | State::Done => {
                return match self.module(m).error {
                    Some(e) => self.throw(e),
                    None => Ok(index),
                };
            }
            State::Running => return Ok(index),
            _ => {}
        }
        if !self.native_stack.ok() {
            return self.range_error("the modules need each other in a chain that is too long");
        }
        let start = index;
        let x = &mut self.modules[m as usize];
        x.state = State::Running;
        x.first = start;
        x.root = m;
        index += 1;
        open.push(m);
        for i in 0..self.module(m).deps.len() {
            let mut d = self.module(m).deps[i];
            index = self.evaluate_inner(d, open, index)?;
            if self.module(d).state == State::Running {
                let first = self.module(d).first.min(self.module(m).first);
                self.modules[m as usize].first = first;
            } else {
                d = self.module(d).root;
                if let Some(e) = self.module(d).error {
                    return self.throw(e);
                }
            }
            if self.module(d).order.is_some() {
                self.modules[m as usize].pending += 1;
                self.modules[d as usize].parents.push(m);
            }
        }
        if self.module(m).pending > 0 || self.module(m).ast.has_await {
            self.module_order += 1;
            self.modules[m as usize].order = Some(self.module_order);
            if self.module(m).pending == 0 {
                self.execute_async(m)?;
            }
        } else {
            self.execute(m)?;
        }
        if self.module(m).first == start {
            while let Some(x) = open.pop() {
                let module = &mut self.modules[x as usize];
                module.root = m;
                module.state = if module.order.is_some() {
                    State::Waiting
                } else {
                    State::Done
                };
                if x == m {
                    break;
                }
            }
        }
        Ok(index)
    }

    /// Runs a module that does not wait for anything.
    fn execute(&mut self, m: u32) -> Res<()> {
        let co = self.module(m).co;
        let p = self.start_coroutine(co)?;
        if promise::state(self, p) == promise::State::Rejected {
            promise::mark_handled(self, p);
            let e = promise::value(self, p);
            return self.throw(e);
        }
        Ok(())
    }

    fn execute_async(&mut self, m: u32) -> Res<()> {
        let co = self.module(m).co;
        let p = self.start_coroutine(co)?;
        let ends: [crate::vm::NativeFn; 2] = [
            |vm, a| {
                let m = vm.captured(a, 0).as_int().unwrap_or(0) as u32;
                vm.module_ended(m)?;
                Ok(Value::UNDEFINED)
            },
            |vm, a| {
                let m = vm.captured(a, 0).as_int().unwrap_or(0) as u32;
                let e = vm.arg(a, 0);
                vm.module_failed(m, e);
                Ok(Value::UNDEFINED)
            },
        ];
        let [ok, err] =
            ends.map(|f| Value::obj(self.closure("", 1, f, vec![Value::int(m as i32)])));
        let cap = Cap::NONE;
        promise::react(self, p, Reaction::Then { ok, err, cap });
        Ok(())
    }

    /// A module that had to wait has ended. Runs the ones that waited for it.
    fn module_ended(&mut self, m: u32) -> Res<()> {
        if self.module(m).state == State::Done {
            return Ok(());
        }
        self.module_done(m);
        let mut ready = Vec::new();
        let mut todo = vec![m];
        while let Some(m) = todo.pop() {
            for p in self.module(m).parents.clone() {
                let root = self.module(p).root;
                if ready.contains(&p) || self.module(root).error.is_some() {
                    continue;
                }
                self.modules[p as usize].pending -= 1;
                if self.module(p).pending == 0 {
                    ready.push(p);
                    if !self.module(p).ast.has_await {
                        todo.push(p);
                    }
                }
            }
        }
        ready.sort_by_key(|&m| self.module(m).order);
        for m in ready {
            if self.module(m).state == State::Done {
                continue;
            }
            if self.module(m).ast.has_await {
                self.execute_async(m)?;
                continue;
            }
            match self.execute(m) {
                Ok(()) => self.module_done(m),
                Err(Abrupt::Throw) => {
                    let e = self.take_exception();
                    self.module_failed(m, e);
                }
                Err(stop) => return Err(stop),
            }
        }
        Ok(())
    }

    fn module_done(&mut self, m: u32) {
        let x = &mut self.modules[m as usize];
        x.order = None;
        x.state = State::Done;
        let p = x.promise;
        if !p.is_none() {
            promise::resolve(self, p, Value::UNDEFINED);
        }
    }

    fn module_failed(&mut self, m: u32, e: Value) {
        let mut todo = vec![m];
        while let Some(m) = todo.pop() {
            let x = &mut self.modules[m as usize];
            if x.state == State::Done {
                continue;
            }
            x.error = Some(e);
            x.state = State::Done;
            x.order = None;
            todo.extend(x.parents.iter().rev());
            let p = x.promise;
            if !p.is_none() {
                promise::reject(self, p, e);
            }
        }
    }

    pub(crate) fn import_meta(&mut self, script: &Rc<Script>) -> Res<Value> {
        let Some(m) = script.module.get() else {
            return Ok(Value::UNDEFINED);
        };
        // While the module is being added it is not in the list yet.
        if self.module(m).meta.is_none() {
            let o = self.object_of(ObjId::NONE, Kind::Ordinary);
            let name = self.module(m).name.clone();
            for (k, v) in self.ask_host(|h| h.import_meta(&name)) {
                let v = self.string(&v);
                self.put_name(o, &k, v)?;
            }
            self.modules[m as usize].meta = o;
        }
        Ok(Value::obj(self.module(m).meta))
    }

    /// `import(name)`
    pub(crate) fn import_call(
        &mut self,
        script: &Rc<Script>,
        what: Value,
        options: Value,
    ) -> Res<Value> {
        let p = promise::new(self);
        let base = script.base.borrow().clone();
        let from = base.unwrap_or_else(|| script.name.clone());
        let r = self.import_now(&from, what, options, p);
        match r {
            Ok(()) => {}
            Err(Abrupt::Throw) => {
                let e = self.take_exception();
                promise::reject(self, p, e);
            }
            Err(stop) => return Err(stop),
        }
        Ok(Value::obj(p))
    }

    fn import_now(&mut self, from: &str, what: Value, options: Value, p: ObjId) -> Res<()> {
        let request = self.to_text(what)?;
        let mut kind = StrId::NONE;
        if !options.is_undefined() {
            let Some(o) = options.as_obj() else {
                return self.type_error("the options of import are not an object");
            };
            let with = self.get(o, Key::Str(self.names.with))?;
            if !with.is_undefined() {
                let Some(w) = with.as_obj() else {
                    return self.type_error("'with' is not an object");
                };
                for k in self.listed_keys(w)? {
                    let v = self.get(w, k)?;
                    let Some(s) = v.as_str() else {
                        return self.type_error("an import attribute is not a string");
                    };
                    if self.key_text(k) != "type" {
                        return self.type_error("unknown import attribute");
                    }
                    kind = self.heap.atomize(s);
                }
            }
        }
        // Both must stay alive until the host is ready.
        let kind_value = if kind.is_none() {
            Value::UNDEFINED
        } else {
            Value::str(kind)
        };
        let pair = self.array(vec![Value::obj(p), kind_value]);
        let handle = self.keep(Value::obj(pair));
        let loaded = self.load(&request, from, kind, Some(ImportId(handle)));
        if let Ok(None) = loaded {
            return Ok(());
        }
        self.drop_kept(handle);
        if let Some(m) = loaded? {
            // It never runs before the script that asks for it has ended.
            let start = self.closure(
                "",
                0,
                |vm, a| {
                    let (m, p) = (vm.captured(a, 0).as_int(), vm.captured(a, 1).as_obj());
                    if let (Some(m), Some(p)) = (m, p) {
                        vm.import_ready(m as u32, p)?;
                    }
                    Ok(Value::UNDEFINED)
                },
                vec![Value::int(m as i32), Value::obj(p)],
            );
            self.queue_job(Value::obj(start), Vec::new());
        }
        Ok(())
    }

    /// Runs the module for an `import()`. Errors go to its promise.
    fn import_ready(&mut self, m: u32, p: ObjId) -> Res<()> {
        match self.finish_import_with(m, p) {
            Err(Abrupt::Throw) => {
                let e = self.take_exception();
                promise::reject(self, p, e);
                Ok(())
            }
            other => other,
        }
    }

    fn finish_import_with(&mut self, m: u32, p: ObjId) -> Res<()> {
        let done = self.run_module(m)?;
        let ns = self.namespace(m)?;
        let ok = self.closure(
            "",
            1,
            |vm, a| {
                if let Some(p) = vm.captured(a, 0).as_obj() {
                    let ns = vm.captured(a, 1);
                    promise::fulfill(vm, p, ns);
                }
                Ok(Value::UNDEFINED)
            },
            vec![Value::obj(p), Value::obj(ns)],
        );
        let err = self.closure(
            "",
            1,
            |vm, a| {
                let e = vm.arg(a, 0);
                if let Some(p) = vm.captured(a, 0).as_obj() {
                    promise::reject(vm, p, e);
                }
                Ok(Value::UNDEFINED)
            },
            vec![Value::obj(p)],
        );
        promise::react(
            self,
            done,
            Reaction::Then {
                ok: Value::obj(ok),
                err: Value::obj(err),
                cap: Cap::NONE,
            },
        );
        Ok(())
    }

    /// The host has the module for an `import()` now, or knows that there is none.
    pub(crate) fn finish_import(
        &mut self,
        id: ImportId,
        name: &str,
        source: Result<&str, &str>,
    ) -> Res<()> {
        let pair = self.handles[id.0 as usize];
        self.temp.push(pair);
        self.drop_kept(id.0);
        let items = pair.as_obj().and_then(|o| self.dense(o).cloned());
        let items = items.unwrap_or_default();
        let [p, kind] = items[..] else { return Ok(()) };
        let kind = kind.as_str().unwrap_or(StrId::NONE);
        let Some(p) = p.as_obj() else { return Ok(()) };
        let r = match source {
            Ok(s) => {
                let m = match self.find_module(name, kind) {
                    Some(m) => Ok(m),
                    None => self.add_module(name, s, kind),
                };
                m.and_then(|m| self.finish_import_with(m, p))
            }
            Err(e) => self.type_error(&format!("cannot load module '{name}': {e}")),
        };
        if r == Err(Abrupt::Throw) {
            let e = self.take_exception();
            promise::reject(self, p, e);
            return Ok(());
        }
        r
    }

    /// What a module asks for, so that the host can fetch it early.
    pub(crate) fn module_requests(&self, m: u32) -> Vec<String> {
        self.module(m)
            .ast
            .requests
            .iter()
            .map(|&r| self.heap.text(r).to_rust())
            .collect()
    }
}

// The object with all exports of a module

fn ns_find(vm: &mut Vm, m: u32, key: Key) -> Option<Target> {
    let name = match key {
        Key::Str(s) => s,
        Key::Index(i) => {
            let s = vm.heap.str(&i.to_string());
            vm.heap.atomize(s)
        }
        Key::Sym(_) => return None,
    };
    vm.ns_exports(m);
    vm.module(m)
        .exports
        .as_ref()?
        .iter()
        .find(|e| e.0 == name)
        .map(|e| e.1)
}

pub(crate) fn namespace_get(vm: &mut Vm, m: u32, key: Key) -> Res<Option<Own>> {
    let Some(t) = ns_find(vm, m, key) else {
        return Ok(None);
    };
    let value = match t {
        Target::Var(env, slot) => vm.heap.get_env(env).vars[slot as usize],
        Target::Namespace(d) => Value::obj(vm.namespace(d)?),
    };
    if value.is_empty() {
        let name = vm.key_text(key);
        return vm.reference_error(&format!("{name} is used before it was set"));
    }
    Ok(Some(Own {
        value,
        attrs: attr::W | attr::E,
    }))
}

pub(crate) fn namespace_has(vm: &mut Vm, m: u32, key: Key) -> bool {
    match key {
        Key::Sym(s) => s == vm.syms.to_string_tag,
        _ => ns_find(vm, m, key).is_some(),
    }
}

pub(crate) fn namespace_keys(vm: &mut Vm, m: u32) -> Vec<Key> {
    vm.ns_exports(m);
    let names: Vec<StrId> = vm.module(m).exports.iter().flatten().map(|e| e.0).collect();
    let mut keys: Vec<Key> = names.into_iter().map(|n| vm.heap.key_of(n)).collect();
    // Indexes come first, like in any object.
    keys.sort_by_key(|k| {
        if let Key::Index(i) = k {
            *i as u64
        } else {
            u64::MAX
        }
    });
    keys
}
