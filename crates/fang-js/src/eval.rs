//! Turning text into running code: scripts, `eval` and `new Function`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::ast::ModuleAst;
use crate::code::*;
use crate::emit::{self, Output};
use crate::lexer::SyntaxError;
use crate::object::*;
use crate::parser::{self, Start};
use crate::props::Desc;
use crate::string::to_wtf8;
use crate::value::*;
use crate::vm::{Args, Res, Vm};

type Compiled = (Rc<FuncInfo>, Output, Option<Box<ModuleAst>>);

/// Is the private name known in the code around?
fn knows(scope: &Option<Rc<StaticScope>>, name: StrId) -> bool {
    let mut s = scope.as_ref();
    while let Some(x) = s {
        if x.vars.iter().any(|v| v.name == name) {
            return true;
        }
        s = x.parent.as_ref();
    }
    false
}

impl Vm {
    pub(crate) fn new_script(&mut self, name: &str, source: &[u8], is_module: bool) -> Rc<Script> {
        self.heap.bytes += source.len();
        Rc::new(Script {
            name: name.into(),
            source: source.into(),
            base: RefCell::default(),
            known: RefCell::default(),
            is_module,
            module: Cell::new(None),
            mark: Cell::new(0),
        })
    }

    pub(crate) fn compile_script(
        &mut self,
        script: &Rc<Script>,
        kind: FnKind,
        strict: bool,
        rules: u8,
        scope: Option<Rc<StaticScope>>,
    ) -> Res<Compiled> {
        let around = scope.clone();
        let env = self.parser_env();
        let result = parser::parse_script(
            env,
            script,
            Start {
                kind,
                strict,
                ctx: rules,
            },
            &|name| knows(&around, name),
        );
        let (mut ast, pre) = match result {
            Ok(r) => r,
            Err(e) => return self.throw_syntax(script, &e),
        };
        let module = ast.module.take();
        let info = FuncInfo::new(script.clone(), pre);
        *info.scope.borrow_mut() = scope;
        match emit::compile(&mut self.heap, self.names, self.native_stack, &ast, &info) {
            Ok(out) => {
                *info.code.borrow_mut() = Some(out.code.clone());
                Ok((info, out, module))
            }
            Err(e) => self.throw_syntax(script, &e),
        }
    }

    /// Runs a script from native code, with its own top level.
    pub fn eval_script(&mut self, name: &str, source: &str) -> Res<Value> {
        self.run_script(name, source.as_bytes())
    }

    /// Runs a script in the global scope.
    pub(crate) fn run_script(&mut self, name: &str, source: &[u8]) -> Res<Value> {
        let script = self.new_script(name, source, false);
        let (info, out, _) = self.compile_script(&script, FnKind::Script, false, 0, None)?;
        let env = self.top_env(&out, EnvId::NONE);
        self.declare_globals(&out, false, env)?;
        self.run_code(info, env, Value::obj(self.global))
    }

    /// The environment for the outermost scope of a script.
    fn top_env(&mut self, out: &Output, around: EnvId) -> EnvId {
        if out.top_vars == 0 {
            return around;
        }
        let vars = vec![Value::EMPTY; out.top_vars as usize];
        self.heap.env(around, vars.into())
    }

    fn run_code(&mut self, info: Rc<FuncInfo>, env: EnvId, this: Value) -> Res<Value> {
        let f = self.function(info, env);
        self.call(Value::obj(f), this, &[])
    }

    /// `GlobalDeclarationInstantiation` and the same for `eval` in the global scope.
    fn declare_globals(&mut self, out: &Output, is_eval: bool, env: EnvId) -> Res<()> {
        let g = &out.globals;
        let global = self.global;
        let taken = |vm: &mut Vm, name: StrId| {
            let name = vm.heap.text(name).to_rust();
            vm.syntax_error(&format!("{name} is already declared"))
        };
        for &(name, _) in &g.lexical {
            let key = Key::Str(name);
            if self.has_own(self.lexical, key)? {
                return taken(self, name);
            }
            if self
                .get_own(global, key)?
                .is_some_and(|p| p.attrs & attr::C == 0)
            {
                return taken(self, name);
            }
        }
        for &name in g.vars.iter().chain(g.funcs.iter().map(|f| &f.0)) {
            if self.has_own(self.lexical, Key::Str(name))? {
                return taken(self, name);
            }
        }
        for &(name, _) in &g.funcs {
            let ok = match self.get_own(global, Key::Str(name))? {
                None => self.is_extensible(global)?,
                Some(p) => {
                    p.attrs & attr::C != 0
                        || p.attrs & attr::ACCESSOR == 0
                            && p.attrs & (attr::W | attr::E) == attr::W | attr::E
                }
            };
            if !ok {
                let name = self.heap.text(name).to_rust();
                return self.type_error(&format!("cannot declare the global function {name}"));
            }
        }
        let extensible = self.is_extensible(global)?;
        for &name in &g.vars {
            if !extensible && !self.has_own(global, Key::Str(name))? {
                let name = self.heap.text(name).to_rust();
                return self.type_error(&format!("cannot declare the global variable {name}"));
            }
        }
        for &(name, can_change) in &g.lexical {
            let attrs = if can_change { attr::W } else { 0 };
            self.heap
                .add_prop(self.lexical, Key::Str(name), Value::EMPTY, attrs);
        }
        let attrs = if is_eval {
            attr::ALL
        } else {
            attr::W | attr::E
        };
        for &(name, f) in &g.funcs {
            let info = out.code.funcs[f as usize].clone();
            let f = self.function(info, env);
            let old = self.get_own(global, Key::Str(name))?;
            let d = if old.is_none_or(|p| p.attrs & attr::C != 0) {
                Desc::data(Value::obj(f), attrs)
            } else {
                Desc {
                    value: Some(Value::obj(f)),
                    ..Desc::default()
                }
            };
            self.define(global, Key::Str(name), d)?;
            self.put(global, Key::Str(name), Value::obj(f))?;
        }
        for &name in &g.vars {
            if !self.has_own(global, Key::Str(name))? {
                self.define(global, Key::Str(name), Desc::data(Value::UNDEFINED, attrs))?;
            }
        }
        Ok(())
    }

    fn check_eval(&mut self) -> Res<()> {
        if !self.ask_host(|h| h.allow_eval()) {
            let e = self.make_error(
                self.intr.eval_error_proto,
                "code from text is not allowed here",
            );
            return self.throw(e);
        }
        Ok(())
    }

    /// `eval` called by another name: runs in the global scope.
    pub(crate) fn indirect_eval(&mut self, text: Value) -> Res<Value> {
        let Some(s) = text.as_str() else {
            return Ok(text);
        };
        self.check_eval()?;
        let source = to_wtf8(self.heap.flat(s));
        let script = self.new_script("eval", &source, false);
        let (info, out, _) = self.compile_script(&script, FnKind::Eval, false, 0, None)?;
        let env = self.top_env(&out, EnvId::NONE);
        self.declare_globals(&out, true, env)?;
        self.run_code(info, env, Value::obj(self.global))
    }

    /// `eval(text)`, which sees the variables around it.
    pub(crate) fn direct_eval(
        &mut self,
        text: Value,
        scope: Option<Rc<StaticScope>>,
        env: EnvId,
        rules: u8,
        strict: bool,
    ) -> Res<Value> {
        let Some(s) = text.as_str() else {
            return Ok(text);
        };
        self.check_eval()?;
        let source = to_wtf8(self.heap.flat(s));
        let script = self.new_script("eval", &source, false);
        // `import()` in the text starts from the same place.
        if let Some(f) = self.frames.last() {
            let around = &f.code.info.script;
            let base = around.base.borrow().clone();
            *script.base.borrow_mut() = Some(base.unwrap_or_else(|| around.name.clone()));
        }
        let in_params = rules & ctx::IN_PARAMS != 0;
        let rules = rules & !ctx::IN_PARAMS;
        let (info, out, _) =
            self.compile_script(&script, FnKind::Eval, strict, rules, scope.clone())?;
        let new_env = self.top_env(&out, env);
        // `var` and functions go to the nearest function or to the global object.
        let g = &out.globals;
        let (mut object, mut here) = (ObjId::NONE, env);
        let mut s = scope.as_ref();
        let mut found: Vec<(StrId, EnvId, usize)> = Vec::new();
        while let Some(x) = s {
            match x.kind {
                StaticKind::VarObject => {
                    object = self.heap.get_env(here).object;
                    break;
                }
                StaticKind::With => {}
                StaticKind::Plain => {
                    for &name in g.vars.iter().chain(g.funcs.iter().map(|f| &f.0)) {
                        let Some(i) = x.vars.iter().position(|v| v.name == name) else {
                            continue;
                        };
                        if in_params
                            || x.vars[i].kind.lexical()
                            || x.vars[i].kind == crate::ast::DeclKind::Func && s_is_block(x)
                        {
                            let name = self.heap.text(name).to_rust();
                            return self.syntax_error(&format!("{name} is already declared"));
                        }
                        if x.vars[i].kind != crate::ast::DeclKind::CatchParam {
                            found.push((name, here, i));
                        }
                    }
                }
            }
            here = self.heap.get_env(here).parent;
            s = x.parent.as_ref();
        }
        if object.is_none() && found.is_empty() {
            self.declare_globals(&out, true, new_env)?;
        } else {
            for &name in &g.vars {
                let key = Key::Str(name);
                if found.iter().any(|f| f.0 == name)
                    || object.is_none()
                    || self.has_own(object, key)?
                {
                    continue;
                }
                self.heap.add_prop(object, key, Value::UNDEFINED, attr::ALL);
            }
            for &(name, f) in &g.funcs {
                let info = out.code.funcs[f as usize].clone();
                let f = Value::obj(self.function(info, new_env));
                if let Some(&(_, env, i)) = found.iter().find(|f| f.0 == name) {
                    self.heap.env_mut(env).vars[i] = f;
                } else if !object.is_none() {
                    self.create(object, Key::Str(name), f)?;
                }
            }
        }
        self.run_code(info, new_env, Value::obj(self.global))
    }

    /// `new Function(a, b, body)` and its relatives.
    pub(crate) fn make_function(&mut self, a: &Args, is_async: bool, is_gen: bool) -> Res<Value> {
        let mut parts = Vec::new();
        for i in 0..a.len {
            let v = self.arg(a, i);
            parts.push(self.to_string(v)?);
        }
        self.check_eval()?;
        let mut texts: Vec<Vec<u8>> = parts
            .into_iter()
            .map(|p| to_wtf8(self.heap.flat(p)))
            .collect();
        let body = texts.pop().unwrap_or_default();
        let params = texts.join(&b","[..]);
        let start = match (is_async, is_gen) {
            (false, false) => "function",
            (true, false) => "async function",
            (false, true) => "function*",
            (true, true) => "async function*",
        };
        // Parameters and body must each be correct, so that a trick like `*/` in one of
        // them cannot change the meaning of the whole.
        for (is_params, text) in [(true, &params), (false, &body)] {
            let part = self.new_script("Function", text, false);
            let env = self.parser_env();
            if let Err(e) = parser::check_part(env, &part, is_params, is_async, is_gen) {
                return self.throw_syntax(&part, &e);
            }
        }
        let mut text = format!("({start} anonymous(").into_bytes();
        text.extend(&params);
        text.extend(b"\n) {\n");
        text.extend(&body);
        text.extend(b"\n})");
        let script = self.new_script("Function", &text, false);
        let (_, out, _) = self.compile_script(&script, FnKind::Script, false, 0, None)?;
        let Some(info) = out.code.funcs.first().cloned() else {
            let e = SyntaxError {
                message: "wrong function".into(),
                pos: 0,
                too_big: false,
            };
            return self.throw_syntax(&script, &e);
        };
        let f = self.function(info, EnvId::NONE);
        if !a.new_target.is_undefined() && a.new_target != Value::obj(a.callee) {
            let proto = self.proto_for(
                a.new_target,
                match (is_async, is_gen) {
                    (false, false) => |i| i.function_proto,
                    (true, false) => |i| i.async_function_proto,
                    (false, true) => |i| i.generator_function_proto,
                    (true, true) => |i| i.async_generator_function_proto,
                },
            )?;
            self.set_proto_of(f, proto)?;
        }
        Ok(Value::obj(f))
    }
}

/// Function declarations of blocks are like `let` for `eval`. Those of a function are not,
/// and only a function has parameters or `arguments`, so a scope with them is one.
fn s_is_block(s: &StaticScope) -> bool {
    !s.vars.iter().any(|v| {
        matches!(
            v.kind,
            crate::ast::DeclKind::Param | crate::ast::DeclKind::Hidden | crate::ast::DeclKind::Var
        )
    })
}

impl Vm {
    /// Runs a small script of the engine itself. It is kept, so it is read only once.
    pub(crate) fn internal_script(
        &mut self,
        name: &'static str,
        source: &'static str,
    ) -> Res<Value> {
        if let Some(e) = self.internal.iter().find(|e| e.0 == name) {
            return Ok(e.1);
        }
        let v = self.run_script(name, source.as_bytes())?;
        self.internal.push((name, v));
        Ok(v)
    }
}
