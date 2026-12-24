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
    /// Started, may still wait for something.
    Running,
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
    promise: ObjId,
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
        let _ = out.code;
        let co = self.call(Value::obj(f), Value::UNDEFINED, &[])?;
        module.co = co.as_obj().unwrap_or(ObjId::NONE);
        module.env = self.coroutine_env(module.co);
        module.scope = out.scope;
        module.ast = ast.map(|a| *a).unwrap_or_default();
        self.modules.push(module);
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
        let mut order = Vec::new();
        self.run_order(m, &mut order, &mut Vec::new());
        let done = promise::new(self);
        let list = order.into_iter().map(|m| Value::int(m as i32)).collect();
        self.run_list(list, 0, done)?;
        Ok(done)
    }

    /// Modules come after the ones they need.
    fn run_order(&self, m: u32, out: &mut Vec<u32>, seen: &mut Vec<u32>) {
        // An explicit stack, because chains of modules can be long.
        let mut stack = vec![(m, 0)];
        seen.push(m);
        while let Some((m, i)) = stack.pop() {
            match self.module(m).deps.get(i) {
                Some(&d) => {
                    stack.push((m, i + 1));
                    if !seen.contains(&d) {
                        seen.push(d);
                        stack.push((d, 0));
                    }
                }
                None => out.push(m),
            }
        }
    }

    /// Runs modules one after the other. Goes on later if one has to wait.
    fn run_list(&mut self, list: Vec<Value>, from: usize, done: ObjId) -> Res<()> {
        for i in from..list.len() {
            let m = list[i].as_int().unwrap_or(0) as u32;
            if self.module(m).state == State::Linked {
                self.modules[m as usize].state = State::Running;
                let co = self.module(m).co;
                self.modules[m as usize].promise = self.start_coroutine(co)?;
            }
            let p = self.module(m).promise;
            if p.is_none() {
                continue;
            }
            match promise::state(self, p) {
                promise::State::Fulfilled => self.modules[m as usize].state = State::Done,
                promise::State::Rejected => {
                    promise::mark_handled(self, p);
                    let e = promise::value(self, p);
                    promise::reject(self, done, e);
                    return Ok(());
                }
                promise::State::Pending => {
                    let last = i + 1 == list.len();
                    // A module that waits for itself through a cycle would never end.
                    if last && self.module(m).state == State::Done {
                        continue;
                    }
                    let mut data = vec![Value::obj(done), Value::int(i as i32 + 1)];
                    data.extend(list);
                    let go_on = self.closure(
                        "",
                        1,
                        |vm, a| {
                            let Kind::Closure(c) = &vm.heap.obj(a.callee).kind else {
                                return Ok(Value::UNDEFINED);
                            };
                            let data = c.data.clone();
                            if let (Some(done), Some(from)) = (data[0].as_obj(), data[1].as_int()) {
                                vm.run_list(data[2..].to_vec(), from as usize, done)?;
                            }
                            Ok(Value::UNDEFINED)
                        },
                        data,
                    );
                    let fail = self.closure(
                        "",
                        1,
                        |vm, a| {
                            let e = vm.arg(a, 0);
                            if let Some(p) = vm.captured(a, 0).as_obj() {
                                promise::reject(vm, p, e);
                            }
                            Ok(Value::UNDEFINED)
                        },
                        vec![Value::obj(done)],
                    );
                    let r = Reaction::Then {
                        ok: Value::obj(go_on),
                        err: Value::obj(fail),
                        cap: Cap::NONE,
                    };
                    promise::react(self, p, r);
                    return Ok(());
                }
            }
        }
        promise::resolve(self, done, Value::UNDEFINED);
        Ok(())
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
        let from = script.name.clone();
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
        let handle = self.keep(Value::obj(p));
        let kind_handle = self.keep(if kind.is_none() {
            Value::UNDEFINED
        } else {
            Value::str(kind)
        });
        debug_assert_eq!(kind_handle, handle + 1);
        let loaded = self.load(&request, from, kind, Some(ImportId(handle)));
        if let Ok(None) = loaded {
            return Ok(());
        }
        self.drop_kept(kind_handle);
        self.drop_kept(handle);
        if let Some(m) = loaded? {
            self.finish_import_with(m, p)?;
        }
        Ok(())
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
        let p = self.handles[id.0 as usize];
        let kind = self.handles[id.0 as usize + 1]
            .as_str()
            .unwrap_or(StrId::NONE);
        self.temp.push(p);
        self.drop_kept(id.0 + 1);
        self.drop_kept(id.0);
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
