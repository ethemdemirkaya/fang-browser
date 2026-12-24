//! Turns the syntax tree of one function into bytecode.

use std::cell::Cell;
use std::rc::Rc;

use crate::ast::*;
use crate::code::*;
use crate::heap::Heap;
use crate::lexer::{PResult, SyntaxError, T, error};
use crate::limits::Stack;
use crate::names::Names;
use crate::object::FastMap;
use crate::op::{self, field_kind, throw_kind, zigzag};
use crate::parser::bare;
use crate::value::*;

/// Variables that a script or a sloppy `eval` adds to the world around it.
#[derive(Default)]
pub(crate) struct Globals {
    /// `let`, `const` and `class`, and whether the value can change.
    pub lexical: Vec<(Atom, bool)>,
    pub vars: Vec<Atom>,
    /// Functions, and their places in the list of the code.
    pub funcs: Vec<(Atom, u32)>,
}

pub(crate) struct Output {
    pub code: Rc<Code>,
    pub globals: Globals,
    /// The variables of a module by name, all in its outermost scope.
    pub scope: Option<Rc<StaticScope>>,
    /// The number of captured variables of a script. If there are some, whoever runs it
    /// makes their environment.
    pub top_vars: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum Slot {
    /// Never used, so it has no place.
    None,
    Loc(u32),
    Env(u32),
}

/// A scope that is open at this point of the code.
struct Open {
    scope: u32,
    /// Its captured variables exist at run time.
    env: bool,
    slots: Vec<Slot>,
}

/// What must happen when the code jumps out of something.
enum Ctl {
    Loop {
        labels: Vec<Atom>,
        breaks: Vec<usize>,
        continues: Vec<usize>,
        is_loop: bool,
    },
    Env,
    /// An open iterator, async or not, with its error handler.
    Iter(bool),
    Finally(Vec<Exit>),
    /// An error handler of `catch`.
    Handler,
    Drop(u32),
}

/// A jump that must run a `finally` block first.
#[derive(Clone, Copy, PartialEq)]
enum Exit {
    Break(usize),
    Continue(usize),
    Return,
}

/// Where a name was found.
enum Place {
    Loc(u32, DeclKind, bool),
    /// depth, index, kind, must be checked
    Env(u32, u32, DeclKind, bool),
    Global,
    /// `this` and others that are not kept in a variable.
    Direct,
}

/// Something that can be read and written. Its parts are on the stack.
enum Target {
    /// With the object of a `with` statement on the stack.
    Ident(Atom, u32, bool),
    Field(Atom, u32),
    Index(u32),
    Private(u32),
    Super(u32),
    /// The result of a call: an error, but only when it runs.
    Wrong,
}

impl Target {
    fn size(&self) -> u32 {
        match self {
            Target::Ident(_, _, dynamic) => *dynamic as u32,
            Target::Field(..) => 1,
            Target::Index(_) | Target::Private(_) => 2,
            Target::Super(_) => 3,
            Target::Wrong => 0,
        }
    }
}

pub(crate) struct Gen<'a> {
    pub heap: &'a mut Heap,
    n: Names,
    stack: Stack,
    ast: &'a FuncAst,
    info: Rc<FuncInfo>,
    out: Vec<u8>,
    consts: Vec<Value>,
    const_map: FastMap<u64, u32>,
    funcs: Vec<Rc<FuncInfo>>,
    templates: u32,
    scopes: Vec<Rc<StaticScope>>,
    ics: u32,
    lines: Vec<u8>,
    line_pc: usize,
    line_pos: u32,
    open: Vec<Open>,
    /// Captured variables around this point, for the functions inside.
    chain: Option<Rc<StaticScope>>,
    ctl: Vec<Ctl>,
    next_local: u32,
    max_local: u32,
    globals: Globals,
    /// Holds the value of the last statement, which `eval` gives.
    completion: Option<u32>,
    flags: u8,
    /// `var` and functions of a script or a sloppy `eval` live outside.
    outside: bool,
    module_scope: Option<Rc<StaticScope>>,
    /// Holds the value while a `return` closes what is open.
    return_local: Option<u32>,
    /// Jumps to `finally` blocks: the place in `ctl` and the jump.
    finally_jumps: Vec<(usize, usize)>,
    in_params: bool,
    /// See `Output::top_vars`.
    top_vars: u32,
}

pub(crate) fn compile(
    heap: &mut Heap,
    n: Names,
    stack: Stack,
    ast: &FuncAst,
    info: &Rc<FuncInfo>,
) -> PResult<Output> {
    let kind = info.pre.kind;
    let mut g = Gen {
        heap,
        n,
        stack,
        ast,
        info: info.clone(),
        out: Vec::new(),
        consts: Vec::new(),
        const_map: FastMap::default(),
        funcs: Vec::new(),
        templates: 0,
        scopes: Vec::new(),
        ics: 0,
        lines: Vec::new(),
        line_pc: 0,
        line_pos: info.pre.entry,
        open: Vec::new(),
        chain: info.scope.borrow().clone(),
        ctl: Vec::new(),
        next_local: 0,
        max_local: 0,
        globals: Globals::default(),
        completion: None,
        flags: if ast.strict { code_flag::STRICT } else { 0 },
        outside: kind == FnKind::Script || kind == FnKind::Eval && !ast.strict,
        module_scope: None,
        return_local: None,
        finally_jumps: Vec::new(),
        in_params: false,
        top_vars: 0,
    };
    g.function()?;
    let params = ast.params.len() as u32 - ast.params.last().is_some_and(|p| p.rest) as u32;
    if info.pre.is_async || info.pre.is_gen {
        g.flags |= code_flag::COROUTINE;
    }
    let code = Code {
        info: info.clone(),
        code: g.out.into(),
        consts: g.consts.into(),
        funcs: g.funcs.into(),
        templates: (0..g.templates).map(|_| Cell::new(ObjId::NONE)).collect(),
        scopes: g.scopes.into(),
        ics: (0..g.ics).map(|_| Cell::new(Ic::default())).collect(),
        lines: g.lines.into(),
        params,
        locals: g.max_local - params,
        flags: g.flags,
        mark: Cell::new(0),
    };
    g.heap.bytes += code.bytes();
    Ok(Output {
        code: Rc::new(code),
        globals: g.globals,
        scope: g.module_scope,
        top_vars: g.top_vars,
    })
}

fn is_anonymous(e: &Expr) -> bool {
    match &bare(e).ex {
        Ex::Func(info) => info.pre.name.is_none(),
        Ex::Class(c) => c.name.is_none(),
        _ => false,
    }
}

impl Gen<'_> {
    // Writing code

    fn op(&mut self, o: u8) {
        self.out.push(o);
    }

    fn num(&mut self, n: u32) {
        write_leb(&mut self.out, n);
    }

    fn op1(&mut self, o: u8, a: u32) {
        self.op(o);
        self.num(a);
    }

    fn op2(&mut self, o: u8, a: u32, b: u32) {
        self.op1(o, a);
        self.num(b);
    }

    fn cached(&mut self, o: u8, name: Atom) {
        let c = self.atom(name);
        self.op2(o, c, self.ics);
        self.ics += 1;
    }

    /// Writes a jump whose target comes later.
    fn jump(&mut self, o: u8) -> usize {
        self.op(o);
        self.hole()
    }

    fn hole(&mut self) -> usize {
        self.out.extend([0; 4]);
        self.out.len() - 4
    }

    fn land(&mut self, hole: usize) {
        self.point(hole, self.out.len());
    }

    fn point(&mut self, hole: usize, to: usize) {
        self.out[hole..hole + 4].copy_from_slice(&(to as u32).to_le_bytes());
    }

    fn jump_to(&mut self, o: u8, to: usize) {
        let h = self.jump(o);
        self.point(h, to);
    }

    fn constant(&mut self, v: Value) -> u32 {
        if let Some(&i) = self.const_map.get(&v.bits()) {
            return i;
        }
        let i = self.consts.len() as u32;
        self.consts.push(v);
        self.const_map.insert(v.bits(), i);
        i
    }

    fn atom(&mut self, a: Atom) -> u32 {
        self.constant(Value::str(a))
    }

    fn push_const(&mut self, v: Value) {
        if let Some(i) = v.as_int() {
            self.op1(op::INT, zigzag(i));
        } else {
            let c = self.constant(v);
            self.op1(op::CONST, c);
        }
    }

    /// The code from here on comes from this place in the source.
    fn mark(&mut self, pos: u32) {
        if pos == self.line_pos {
            return;
        }
        write_leb(&mut self.lines, (self.out.len() - self.line_pc) as u32);
        write_leb(&mut self.lines, zigzag(pos as i32 - self.line_pos as i32));
        self.line_pc = self.out.len();
        self.line_pos = pos;
    }

    fn local(&mut self) -> u32 {
        let l = self.next_local;
        self.next_local += 1;
        self.max_local = self.max_local.max(self.next_local);
        l
    }

    fn deeper(&self, pos: u32) -> PResult<()> {
        if self.stack.ok() {
            return Ok(());
        }
        Err(Box::new(SyntaxError {
            message: "script is nested too deeply".into(),
            pos,
            too_big: true,
        }))
    }

    // Scopes

    /// Opens a scope: finds a place for each variable and makes its functions.
    fn enter(&mut self, id: u32) {
        let scope = &self.ast.scopes[id as usize];
        let is_top = id == 0;
        let mut slots = Vec::with_capacity(scope.decls.len());
        let mut vars = Vec::new();
        for d in &scope.decls {
            let outside = is_top && self.outside && self.is_outside(d.kind);
            let slot = if outside {
                Slot::None
            } else if d.captured
                || is_top && self.info.pre.kind == FnKind::Module && d.kind != DeclKind::Hidden
            {
                vars.push(StaticVar {
                    name: d.name,
                    kind: d.kind,
                });
                Slot::Env(vars.len() as u32 - 1)
            } else if d.kind == DeclKind::Hidden && !self.needs_local(d.name)
                || d.kind == DeclKind::SelfName
            {
                Slot::None
            } else if d.kind == DeclKind::Param && self.ast.simple {
                // The last parameter with a name wins.
                let i = self
                    .ast
                    .params
                    .iter()
                    .rposition(|p| matches!(p.pat, Pat::Ident(a, _) if a == d.name));
                Slot::Loc(i.unwrap_or(0) as u32)
            } else {
                let l = self.local();
                if d.early {
                    self.op1(op::CLEAR_LOC, l);
                }
                Slot::Loc(l)
            };
            slots.push(slot);
        }
        let env = !vars.is_empty() || is_top && self.info.pre.kind == FnKind::Module;
        if env {
            if is_top && matches!(self.info.pre.kind, FnKind::Script | FnKind::Eval) {
                // Functions are declared before the code runs and need these too.
                self.top_vars = vars.len() as u32;
            } else {
                self.op1(op::PUSH_ENV, vars.len() as u32);
            }
            self.push_chain(StaticKind::Plain, vars);
        }
        if is_top && self.info.pre.kind == FnKind::Module {
            self.module_scope = self.chain.clone();
        }
        self.open.push(Open {
            scope: id,
            env,
            slots,
        });
        // Functions exist from the start of the block.
        for (i, d) in scope.decls.iter().enumerate() {
            let Some(info) = &d.func else { continue };
            let f = self.func(info.clone());
            if is_top && self.outside && self.is_outside(d.kind) {
                self.globals.funcs.push((d.name, f));
                continue;
            }
            self.op1(op::CLOSURE, f);
            let slot = self.open.last().map_or(Slot::None, |o| o.slots[i]);
            self.set_slot(slot, 0);
        }
    }

    fn is_outside(&self, kind: DeclKind) -> bool {
        match self.info.pre.kind {
            FnKind::Script => kind != DeclKind::Hidden,
            _ => matches!(kind, DeclKind::Var | DeclKind::Func),
        }
    }

    /// `this` of a child class starts empty, so it needs a variable even if no function
    /// inside uses it.
    fn needs_local(&self, name: Atom) -> bool {
        name == self.n.arguments
            || name == self.n.this && self.info.pre.kind == FnKind::DerivedCtor
            || self.heap.text(name).get(0) == Some(b'#' as u16)
    }

    fn push_chain(&mut self, kind: StaticKind, vars: Vec<StaticVar>) {
        self.chain = Some(Rc::new(StaticScope {
            parent: self.chain.take(),
            kind,
            vars,
            mark: Cell::new(0),
        }));
    }

    fn pop_chain(&mut self) {
        self.chain = self.chain.as_ref().and_then(|c| c.parent.clone());
    }

    /// Closes a scope. `code` is false if the code left it already.
    fn leave(&mut self, code: bool) {
        let Some(o) = self.open.pop() else { return };
        let scope = &self.ast.scopes[o.scope as usize];
        if o.env {
            if code {
                self.op(op::POP_ENV);
            }
            self.pop_chain();
        }
        let locals = scope
            .decls
            .iter()
            .zip(&o.slots)
            .filter(|(d, s)| {
                matches!(s, Slot::Loc(_)) && !(d.kind == DeclKind::Param && self.ast.simple)
            })
            .count();
        self.next_local -= locals as u32;
    }

    /// Opens a block and makes sure jumps out of it close it.
    fn enter_block(&mut self, id: u32) {
        self.enter(id);
        if self.open.last().is_some_and(|o| o.env) {
            self.ctl.push(Ctl::Env);
        }
    }

    fn leave_block(&mut self) {
        if self.open.last().is_some_and(|o| o.env) {
            self.ctl.pop();
        }
        self.leave(true);
    }

    /// Finds a name. Depth counts the sets of captured variables between here and there.
    fn find(&self, name: Atom, pos: u32) -> Place {
        let mut depth = 0;
        for o in self.open.iter().rev() {
            let scope = &self.ast.scopes[o.scope as usize];
            if let Some(i) = scope.find(name) {
                let d = &scope.decls[i];
                match o.slots[i] {
                    Slot::Loc(l) => {
                        let empty_this =
                            name == self.n.this && self.info.pre.kind == FnKind::DerivedCtor;
                        let early = d.early && (pos < d.pos || scope.kind == ScopeKind::Switch);
                        return Place::Loc(l, d.kind, early || empty_this);
                    }
                    Slot::Env(e) => {
                        let late = d.kind.lexical()
                            || d.kind == DeclKind::Param && !self.ast.simple
                            || d.kind == DeclKind::Hidden
                                && self.info.pre.kind == FnKind::DerivedCtor;
                        let check = late
                            && (pos < d.pos
                                || scope.kind == ScopeKind::Switch
                                || d.kind == DeclKind::Hidden
                                || d.kind == DeclKind::Import);
                        return Place::Env(depth, e, d.kind, check);
                    }
                    Slot::None if !matches!(d.kind, DeclKind::Hidden | DeclKind::SelfName) => {}
                    Slot::None => return Place::Direct,
                }
            }
            depth += o.env as u32;
            // A `with` object or the variables of `eval` are not in the list of scopes.
        }
        depth += self.extra_vars();
        let outer = self.info.scope.borrow();
        let mut s = outer.as_ref();
        while let Some(scope) = s {
            if let Some(i) = scope.vars.iter().position(|v| v.name == name) {
                let kind = scope.vars[i].kind;
                let check = !matches!(
                    kind,
                    DeclKind::Var | DeclKind::Func | DeclKind::CatchParam | DeclKind::SelfName
                );
                return Place::Env(depth, i as u32, kind, check);
            }
            depth += 1;
            s = scope.parent.as_ref();
        }
        Place::Global
    }

    /// One for the object that holds the variables of `eval`.
    fn extra_vars(&self) -> u32 {
        self.has_var_object() as u32
    }

    fn has_var_object(&self) -> bool {
        self.ast.has_eval
            && !self.ast.strict
            && !matches!(
                self.info.pre.kind,
                FnKind::Script | FnKind::Eval | FnKind::Module
            )
    }

    /// Depths of objects that may have the name, inside the place where it is declared.
    fn dynamic(&self, name: Atom) -> Vec<u32> {
        if name == self.n.this
            || name == self.n.new_target
            || self
                .heap
                .text(name)
                .get(0)
                .is_some_and(|c| c == b'%' as u16 || c == b'#' as u16)
        {
            return Vec::new();
        }
        let mut found = Vec::new();
        let mut depth = 0;
        for o in self.open.iter().rev() {
            let scope = &self.ast.scopes[o.scope as usize];
            if let Some(i) = scope.find(name)
                && o.slots[i] != Slot::None
            {
                return found;
            }
            if scope.kind == ScopeKind::With && o.env {
                found.push(depth);
            }
            depth += o.env as u32;
        }
        if self.has_var_object() {
            found.push(depth);
            depth += 1;
        }
        let outer = self.info.scope.borrow();
        let mut s = outer.as_ref();
        while let Some(scope) = s {
            if scope.kind != StaticKind::Plain {
                found.push(depth);
            } else if scope.vars.iter().any(|v| v.name == name) {
                return found;
            }
            depth += 1;
            s = scope.parent.as_ref();
        }
        found
    }

    fn set_slot(&mut self, slot: Slot, depth: u32) {
        match slot {
            Slot::None => self.op(op::POP),
            Slot::Loc(l) => self.op1(op::SET_LOC, l),
            Slot::Env(e) => self.op2(op::SET_ENV, depth, e),
        }
    }

    /// Gives a new variable its first value.
    fn init(&mut self, name: Atom, pos: u32) {
        match self.find(name, pos) {
            Place::Loc(l, ..) => self.op1(op::SET_LOC, l),
            Place::Env(d, e, ..) => self.op2(op::SET_ENV, d, e),
            Place::Global => {
                let c = self.atom(name);
                self.op1(op::INIT_GLOBAL, c);
            }
            Place::Direct => self.op(op::POP),
        }
    }

    fn get(&mut self, name: Atom, pos: u32) {
        let holes: Vec<usize> = self
            .dynamic(name)
            .into_iter()
            .map(|d| self.with_op(op::WITH_GET, d, name))
            .collect();
        self.get_static(name, pos);
        holes.into_iter().for_each(|h| self.land(h));
    }

    fn with_op(&mut self, o: u8, depth: u32, name: Atom) -> usize {
        let c = self.atom(name);
        self.op2(o, depth, c);
        self.hole()
    }

    fn get_static(&mut self, name: Atom, pos: u32) {
        match self.find(name, pos) {
            Place::Loc(l, _, false) => self.op1(op::GET_LOC, l),
            Place::Loc(l, _, true) => {
                self.mark(pos);
                let c = self.atom(name);
                self.op2(op::GET_LOC_CHECK, l, c);
            }
            Place::Env(d, e, DeclKind::Import, _) => {
                self.mark(pos);
                let c = self.atom(name);
                self.op2(op::GET_IMPORT, d, e);
                self.num(c);
            }
            Place::Env(d, e, _, false) => self.op2(op::GET_ENV, d, e),
            Place::Env(d, e, _, true) => {
                self.mark(pos);
                let c = self.atom(name);
                self.op2(op::GET_ENV_CHECK, d, e);
                self.num(c);
            }
            Place::Global => {
                if name == self.n.kw_undefined {
                    self.op(op::UNDEF);
                    return;
                }
                self.mark(pos);
                self.cached(op::GET_GLOBAL, name);
            }
            Place::Direct => {
                let n = self.n;
                match name {
                    a if a == n.this => {
                        self.flags |= code_flag::THIS;
                        self.op(op::THIS);
                    }
                    a if a == n.new_target => self.op(op::NEW_TARGET),
                    _ => self.op(op::CALLEE),
                }
            }
        }
    }

    /// `[value] -> []`: assigns to a name that is not in a `with`.
    fn set_static(&mut self, name: Atom, pos: u32) {
        let strict = self.ast.strict;
        let place = self.find(name, pos);
        let (kind, check) = match place {
            Place::Loc(_, k, c) | Place::Env(_, _, k, c) => (k, c),
            Place::Global => {
                self.mark(pos);
                return self.cached(op::SET_GLOBAL, name);
            }
            Place::Direct => (DeclKind::SelfName, false),
        };
        if check {
            self.mark(pos);
            let c = self.atom(name);
            match place {
                Place::Loc(l, ..) => self.op2(op::CHECK_LOC, l, c),
                Place::Env(d, e, ..) => {
                    self.op2(op::CHECK_ENV, d, e);
                    self.num(c);
                }
                _ => {}
            }
        }
        match (kind, place) {
            (DeclKind::Const | DeclKind::Import, _) => {
                self.mark(pos);
                let c = self.atom(name);
                self.op1(op::THROW_CONST, c);
            }
            (DeclKind::SelfName, _) => {
                if strict {
                    self.mark(pos);
                    let c = self.atom(name);
                    self.op1(op::THROW_CONST, c);
                } else {
                    self.op(op::POP);
                }
            }
            (_, Place::Loc(l, ..)) => self.op1(op::SET_LOC, l),
            (_, Place::Env(d, e, ..)) => self.op2(op::SET_ENV, d, e),
            _ => {}
        }
    }

    fn func(&mut self, info: Rc<FuncInfo>) -> u32 {
        *info.scope.borrow_mut() = self.chain.clone();
        self.funcs.push(info);
        self.funcs.len() as u32 - 1
    }

    // The function as a whole

    fn function(&mut self) -> PResult<()> {
        let ast = self.ast;
        let pre = self.info.pre.clone();
        let n = self.n;
        let kind = pre.kind;
        if pre.synthetic {
            return self.default_ctor(kind == FnKind::DerivedCtor);
        }
        let rest = ast.params.last().is_some_and(|p| p.rest);
        let params = ast.params.len() as u32 - rest as u32;
        self.next_local = params;
        self.max_local = params;
        let top = &ast.scopes[0];
        let own_arguments = top.find(n.arguments).map(|i| &top.decls[i]);
        // `var arguments` still starts with the object, a parameter or function does not.
        // Default values of parameters can see the object in any case.
        let body_has = ast.simple
            && ast.body_scope != 0
            && ast.scopes[ast.body_scope as usize]
                .find(n.arguments)
                .is_some_and(|i| ast.scopes[ast.body_scope as usize].decls[i].func.is_some());
        let uses_arguments = !matches!(
            kind,
            FnKind::Arrow
                | FnKind::Script
                | FnKind::Module
                | FnKind::Eval
                | FnKind::Field
                | FnKind::StaticBlock
        ) && own_arguments
            .is_some_and(|d| matches!(d.kind, DeclKind::Hidden) || d.kind == DeclKind::Var)
            && !body_has;
        if uses_arguments {
            self.flags |= code_flag::ARGUMENTS;
            if !ast.strict && ast.simple {
                self.flags |= code_flag::HAS_CALLEE;
            }
        }
        // The caller puts these two behind the parameters.
        let arguments_at = if uses_arguments { self.local() } else { 0 };
        let rest_at = if rest { self.local() } else { 0 };
        if rest {
            self.flags |= code_flag::REST;
        }
        if ast.busy {
            self.return_local = Some(self.local());
        }
        if self.has_var_object() {
            self.op(op::PUSH_VARS);
            self.push_chain(StaticKind::VarObject, Vec::new());
        }
        let mapped = uses_arguments && !ast.strict && ast.simple && params > 0;
        self.enter_top(mapped, params);
        if mapped {
            self.op2(op::MAP_ARGUMENTS, arguments_at, params);
        }
        if uses_arguments {
            self.op1(op::GET_LOC, arguments_at);
            self.init(n.arguments, 0);
        }
        if kind == FnKind::DerivedCtor {
            if let Place::Loc(l, ..) = self.find(n.this, 0) {
                self.op1(op::CLEAR_LOC, l);
            }
        } else if self.own_captured(n.this) {
            self.flags |= code_flag::THIS;
            self.op(op::THIS);
            self.init(n.this, 0);
        }
        if self.own_captured(n.new_target) {
            self.op(op::NEW_TARGET);
            self.init(n.new_target, 0);
        }
        if kind == FnKind::Normal && self.own_captured(pre.name) {
            let i = top.find(pre.name).unwrap_or(0);
            if top.decls[i].kind == DeclKind::SelfName {
                self.op(op::CALLEE);
                self.init(pre.name, 0);
            }
        }
        // Default values of parameters can use the fields already.
        if kind == FnKind::Ctor && pre.ctx & ctx::FIELDS != 0 {
            self.run_fields(op::THIS);
        }
        if ast.simple {
            for d in &top.decls {
                if d.kind == DeclKind::Param
                    && d.func.is_none()
                    && !mapped
                    && let Place::Env(depth, e, ..) = self.find(d.name, u32::MAX - 1)
                {
                    let i = ast
                        .params
                        .iter()
                        .rposition(|p| matches!(p.pat, Pat::Ident(a, _) if a == d.name));
                    self.op1(op::GET_LOC, i.unwrap_or(0) as u32);
                    self.op2(op::SET_ENV, depth, e);
                }
            }
            // A function with the name of a parameter wins.
            for d in &top.decls {
                if d.kind == DeclKind::Param
                    && let Some(info) = &d.func
                {
                    let f = self
                        .funcs
                        .iter()
                        .position(|f| Rc::ptr_eq(f, info))
                        .unwrap_or(0);
                    self.op1(op::CLOSURE, f as u32);
                    self.init(d.name, 0);
                }
            }
        } else {
            self.in_params = true;
            for (i, p) in ast.params.iter().enumerate() {
                self.op1(op::GET_LOC, if p.rest { rest_at } else { i as u32 });
                if let Some(d) = &p.default {
                    self.default_value(d, &p.pat)?;
                }
                self.pattern(&p.pat, true)?;
            }
            self.in_params = false;
        }
        if ast.body_scope != 0 {
            self.enter(ast.body_scope);
            // `var` with the name of a parameter starts with its value.
            let body = &ast.scopes[ast.body_scope as usize];
            for (i, d) in body.decls.iter().enumerate() {
                if d.kind != DeclKind::Var {
                    continue;
                }
                let slot = self.open.last().map_or(Slot::None, |o| o.slots[i]);
                if top.find(d.name).is_some() {
                    // Look it up as if the inner one was not there.
                    let inner = self.open.pop();
                    let depth_more = inner.as_ref().is_some_and(|o| o.env) as u32;
                    match self.find(d.name, u32::MAX - 1) {
                        Place::Loc(l, ..) => self.op1(op::GET_LOC, l),
                        Place::Env(depth, e, ..) => self.op2(op::GET_ENV, depth + depth_more, e),
                        _ => self.op(op::UNDEF),
                    }
                    self.open.extend(inner);
                } else if matches!(slot, Slot::Env(_)) {
                    self.op(op::UNDEF);
                } else {
                    continue;
                }
                self.set_slot(slot, 0);
            }
        }
        if matches!(kind, FnKind::Script | FnKind::Eval) {
            self.completion = Some(self.local());
        }
        if pre.is_gen || kind == FnKind::Module {
            // A module stops here too: its variables must exist before others can be
            // connected to them.
            self.op(op::START);
        }
        if let Some(e) = &ast.value {
            let name = self.info.name.get();
            if kind == FnKind::Field && name.is_none() && is_anonymous(e) {
                self.flags |= code_flag::UNNAMED;
            }
            if kind == FnKind::Field && !name.is_none() {
                self.named(e, name)?;
            } else {
                self.expr(e)?;
            }
            self.op(op::RET);
            return Ok(());
        }
        self.statements(&ast.body)?;
        if let Some(c) = self.completion {
            self.op1(op::GET_LOC, c);
            self.op(op::RET);
        } else if kind == FnKind::DerivedCtor {
            self.op(op::UNDEF);
            self.return_top();
        } else {
            self.op(op::RET_UNDEF);
        }
        Ok(())
    }

    /// Opens the outermost scope and gives `var` its start value.
    fn enter_top(&mut self, mapped: bool, params: u32) {
        let ast = self.ast;
        if mapped {
            // The object and the parameters share their variables, so all of them are
            // captured. They come first and in order, which `arguments` relies on.
            self.flags |= code_flag::MAPPED;
            let top = &ast.scopes[0];
            let mut vars = Vec::new();
            for p in &ast.params {
                if let Pat::Ident(name, _) = p.pat {
                    vars.push(StaticVar {
                        name,
                        kind: DeclKind::Param,
                    });
                }
            }
            let mut slots = Vec::new();
            for d in &top.decls {
                let slot = if d.kind == DeclKind::Param {
                    let i = vars
                        .iter()
                        .take(params as usize)
                        .rposition(|v| v.name == d.name);
                    Slot::Env(i.unwrap_or(0) as u32)
                } else if d.captured {
                    vars.push(StaticVar {
                        name: d.name,
                        kind: d.kind,
                    });
                    Slot::Env(vars.len() as u32 - 1)
                } else if d.kind == DeclKind::Hidden && !self.needs_local(d.name)
                    || d.kind == DeclKind::SelfName
                {
                    Slot::None
                } else {
                    let l = self.local();
                    if d.early {
                        self.op1(op::CLEAR_LOC, l);
                    }
                    Slot::Loc(l)
                };
                slots.push(slot);
            }
            // An earlier parameter with the same name cannot be reached by name.
            for i in 0..params as usize {
                if vars[i + 1..params as usize]
                    .iter()
                    .any(|v| v.name == vars[i].name)
                {
                    vars[i].name = self.n.home;
                }
            }
            self.push_chain(StaticKind::Plain, vars.clone());
            self.op1(op::PUSH_ENV, vars.len() as u32);
            for i in 0..params {
                self.op1(op::GET_LOC, i);
                self.op2(op::SET_ENV, 0, i);
            }
            self.open.push(Open {
                scope: 0,
                env: true,
                slots,
            });
            for (i, d) in top.decls.iter().enumerate() {
                if let Some(info) = &d.func {
                    let f = self.func(info.clone());
                    if d.kind != DeclKind::Param {
                        self.op1(op::CLOSURE, f);
                        let slot = self.open[0].slots[i];
                        self.set_slot(slot, 0);
                    }
                }
            }
        } else {
            self.enter(0);
        }
        // Captured variables start as "not ready".
        let top = &ast.scopes[0];
        for (i, d) in top.decls.iter().enumerate() {
            if d.kind == DeclKind::Var
                && matches!(self.open[0].slots[i], Slot::Env(_))
                && d.func.is_none()
            {
                self.op(op::UNDEF);
                self.set_slot(self.open[0].slots[i], 0);
            }
        }
        if self.outside {
            for d in &top.decls {
                match d.kind {
                    DeclKind::Var => self.globals.vars.push(d.name),
                    DeclKind::Func | DeclKind::Hidden => {}
                    k if self.is_outside(k) => {
                        self.globals.lexical.push((d.name, k != DeclKind::Const))
                    }
                    _ => {}
                }
            }
        }
    }

    /// Is the name one of our own hidden variables and used by a function inside?
    fn own_captured(&self, name: Atom) -> bool {
        let top = &self.ast.scopes[0];
        !name.is_none() && top.find(name).is_some_and(|i| top.decls[i].captured)
    }

    /// A constructor that nobody wrote: `constructor(...args) { super(...args) }`.
    fn default_ctor(&mut self, derived: bool) -> PResult<()> {
        self.next_local = 0;
        if derived {
            self.flags |= code_flag::REST;
            let args = self.local();
            let this = self.local();
            self.get_static(self.n.static_home, 0);
            self.op(op::SUPER_CTOR);
            self.op(op::NEW_TARGET);
            self.op1(op::GET_LOC, args);
            self.op(op::NEW_SPREAD);
            self.op1(op::SET_LOC, this);
            self.op1(op::GET_LOC, this);
            self.fields_after();
            self.op1(op::GET_LOC, this);
            self.op(op::RET);
        } else {
            if self.info.pre.ctx & ctx::FIELDS != 0 {
                self.run_fields(op::THIS);
            }
            self.op(op::RET_UNDEF);
        }
        Ok(())
    }

    fn run_fields(&mut self, this: u8) {
        self.op(this);
        self.fields_after();
    }

    /// `[this] -> []`: adds the fields of the class.
    fn fields_after(&mut self) {
        if let Place::Env(d, e, ..) = self.find(self.n.fields, u32::MAX - 1) {
            self.op2(op::GET_ENV, d, e);
            self.op(op::RUN_FIELDS);
        } else {
            self.op(op::POP);
        }
    }

    // Statements

    fn statements(&mut self, all: &[Stmt]) -> PResult<()> {
        all.iter().try_for_each(|s| self.statement(s))
    }

    /// Statements such as loops give undefined unless something inside gives a value.
    fn reset_completion(&mut self) {
        if let Some(c) = self.completion {
            self.op(op::UNDEF);
            self.op1(op::SET_LOC, c);
        }
    }

    fn block(&mut self, b: &Block) -> PResult<()> {
        self.enter_block(b.scope);
        self.statements(&b.body)?;
        self.leave_block();
        Ok(())
    }

    fn statement(&mut self, s: &Stmt) -> PResult<()> {
        self.deeper(s.pos)?;
        match &s.st {
            St::Empty => {}
            St::Expr(e) => match self.completion {
                Some(c) => {
                    self.expr(e)?;
                    self.op1(op::SET_LOC, c);
                }
                None => self.discard(e)?,
            },
            St::Var(kind, list) => {
                for (pat, init) in list {
                    match init {
                        Some(e) => {
                            if *kind == DeclKind::Var {
                                self.assign_to(pat, e)?;
                            } else {
                                self.value_for(pat, e)?;
                                self.pattern(pat, true)?;
                            }
                        }
                        None if *kind == DeclKind::Var => {}
                        None => {
                            self.op(op::UNDEF);
                            self.pattern(pat, true)?;
                        }
                    }
                }
            }
            St::CopyFunc(name) => {
                let block = self.open.last().map_or(0, |o| o.scope);
                if self.ast.copies.contains(&(block, *name)) {
                    self.get_static(*name, u32::MAX - 1);
                    self.set_var(*name, s.pos);
                }
            }
            St::Class(c) => {
                self.class(c, StrId::NONE)?;
                let name = if c.name.is_none() {
                    self.n.default_export
                } else {
                    c.name
                };
                self.init(name, s.pos);
            }
            St::Return(value) => {
                match value {
                    Some(e) => self.expr(e)?,
                    None => self.op(op::UNDEF),
                }
                if self.info.pre.is_async && self.info.pre.is_gen && value.is_some() {
                    self.op(op::AWAIT);
                }
                self.mark(s.pos);
                self.return_top();
            }
            St::If(test, yes, no) => {
                self.reset_completion();
                let skip = self.condition(test, false)?;
                self.statement(yes)?;
                if let Some(no) = no {
                    let end = self.jump(op::JMP);
                    skip.into_iter().for_each(|h| self.land(h));
                    self.statement(no)?;
                    self.land(end);
                } else {
                    skip.into_iter().for_each(|h| self.land(h));
                }
            }
            St::For { .. } | St::ForEach { .. } | St::While(..) | St::DoWhile(..) => {
                self.any_loop(s, Vec::new())?
            }
            St::Break(label) => self.jump_out(*label, true),
            St::Continue(label) => self.jump_out(*label, false),
            St::Throw(e) => {
                self.expr(e)?;
                self.mark(s.pos);
                self.op(op::THROW);
            }
            St::Try {
                block,
                param,
                param_scope,
                handler,
                finally,
            } => {
                self.reset_completion();
                self.try_statement(
                    block,
                    param.as_ref(),
                    *param_scope,
                    handler.as_ref(),
                    finally.as_ref(),
                )?;
            }
            St::Switch(scope, value, cases) => self.switch(*scope, value, cases)?,
            St::Labeled(labels, body) => match body.st {
                St::For { .. } | St::ForEach { .. } | St::While(..) | St::DoWhile(..) => {
                    self.any_loop(body, labels.clone())?
                }
                _ => {
                    self.ctl.push(Ctl::Loop {
                        labels: labels.clone(),
                        breaks: Vec::new(),
                        continues: Vec::new(),
                        is_loop: false,
                    });
                    self.statement(body)?;
                    self.end_loop(None);
                }
            },
            St::Block(b) => self.block(b)?,
            St::With(scope, object, body) => {
                self.reset_completion();
                self.expr(object)?;
                self.mark(object.pos);
                self.op(op::PUSH_WITH);
                self.push_chain(StaticKind::With, Vec::new());
                self.open.push(Open {
                    scope: *scope,
                    env: true,
                    slots: Vec::new(),
                });
                self.ctl.push(Ctl::Env);
                self.statement(body)?;
                self.ctl.pop();
                self.leave(true);
            }
            St::ExportDefault(e) => {
                self.named(e, self.n.default)?;
                self.init(self.n.default_export, s.pos);
            }
        }
        Ok(())
    }

    /// Writes to the variable of the function, not to one of a block with the same name.
    fn set_var(&mut self, name: Atom, pos: u32) {
        // Leave out the scopes inside the one where `var` belongs.
        let keep = self
            .open
            .iter()
            .position(|o| o.scope == self.ast.body_scope)
            .map_or(0, |i| i + 1);
        let inner = self.open.split_off(keep);
        let more = inner.iter().filter(|o| o.env).count() as u32;
        match self.find(name, pos) {
            Place::Loc(l, ..) => self.op1(op::SET_LOC, l),
            Place::Env(d, e, ..) => self.op2(op::SET_ENV, d + more, e),
            _ => {
                let holes = self.outer_var_object(name).map(|d| {
                    let c = self.atom(name);
                    self.op2(op::WITH_REF, d + more, c);
                    self.hole()
                });
                if let Some(h) = holes {
                    // `[value] -> [value object]`, then the usual order.
                    self.op(op::EMPTY);
                    self.land(h);
                    self.op(op::SWAP);
                    let c = self.atom(name);
                    self.op1(op::REF_SET, c);
                    let done = self.hole();
                    self.cached(op::SET_GLOBAL, name);
                    let end = self.jump(op::JMP);
                    self.land(done);
                    self.op(op::POP);
                    self.land(end);
                } else {
                    self.cached(op::SET_GLOBAL, name);
                }
            }
        }
        self.open.extend(inner);
    }

    /// The nearest place for variables of `eval`, seen from the outermost scope here.
    fn outer_var_object(&self, _name: Atom) -> Option<u32> {
        let mut depth = self.open.iter().filter(|o| o.env).count() as u32;
        let outer = self.info.scope.borrow();
        let mut s = outer.as_ref();
        while let Some(scope) = s {
            if scope.kind == StaticKind::VarObject {
                return Some(depth);
            }
            depth += 1;
            s = scope.parent.as_ref();
        }
        None
    }

    fn end_loop(&mut self, continue_at: Option<usize>) {
        if let Some(Ctl::Loop {
            breaks, continues, ..
        }) = self.ctl.pop()
        {
            if let Some(at) = continue_at {
                continues.into_iter().for_each(|h| self.point(h, at));
            }
            breaks.into_iter().for_each(|h| self.land(h));
        }
    }

    /// Points the `continue` jumps of the innermost loop to here.
    fn land_continues(&mut self) {
        if let Some(Ctl::Loop { continues, .. }) = self.ctl.last_mut() {
            let holes = std::mem::take(continues);
            holes.into_iter().for_each(|h| self.land(h));
        }
    }

    fn any_loop(&mut self, s: &Stmt, labels: Vec<Atom>) -> PResult<()> {
        self.reset_completion();
        let ctl = Ctl::Loop {
            labels,
            breaks: Vec::new(),
            continues: Vec::new(),
            is_loop: true,
        };
        match &s.st {
            St::While(test, body) => {
                self.ctl.push(ctl);
                // The test is at the end, which saves a jump per round.
                let first = self.jump(op::JMP);
                let top = self.out.len();
                self.statement(body)?;
                self.land_continues();
                self.land(first);
                for h in self.condition(test, true)? {
                    self.point(h, top);
                }
                self.end_loop(None);
            }
            St::DoWhile(body, test) => {
                self.ctl.push(ctl);
                let top = self.out.len();
                self.statement(body)?;
                self.land_continues();
                for h in self.condition(test, true)? {
                    self.point(h, top);
                }
                self.end_loop(None);
            }
            St::For {
                scope,
                init,
                test,
                update,
                body,
            } => {
                self.enter_block(*scope);
                if let Some(s) = init {
                    match &s.st {
                        St::Expr(e) => self.discard(e)?,
                        _ => self.statement(s)?,
                    }
                }
                // Each round has its own copy of captured variables.
                let copy = self.open.last().is_some_and(|o| o.env);
                self.ctl.push(ctl);
                if copy {
                    self.op(op::COPY_ENV);
                }
                let first = if test.is_some() {
                    Some(self.jump(op::JMP))
                } else {
                    None
                };
                let top = self.out.len();
                self.statement(body)?;
                self.land_continues();
                if copy {
                    self.op(op::COPY_ENV);
                }
                if let Some(e) = update {
                    self.discard(e)?;
                }
                match test {
                    Some(e) => {
                        if let Some(h) = first {
                            self.land(h);
                        }
                        for h in self.condition(e, true)? {
                            self.point(h, top);
                        }
                    }
                    None => self.jump_to(op::JMP, top),
                }
                self.end_loop(None);
                self.leave_block();
            }
            St::ForEach {
                scope,
                target,
                of,
                is_await,
                value,
                body,
            } => {
                if let ForTarget::Declare(DeclKind::Var, pat, Some(init)) = target {
                    self.assign_to(pat, init)?;
                }
                // The names exist while the value is worked out, but are not ready.
                self.enter_block(*scope);
                self.expr(value)?;
                self.leave_block();
                self.mark(value.pos);
                if *of {
                    self.for_of(*scope, target, *is_await, body, ctl)?
                } else {
                    self.for_in(*scope, target, body, ctl)?
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn for_target(&mut self, target: &ForTarget) -> PResult<()> {
        match target {
            ForTarget::Declare(DeclKind::Var, pat, _) => self.pattern(pat, false),
            ForTarget::Declare(_, pat, _) => self.pattern(pat, true),
            ForTarget::Assign(pat) => self.pattern(pat, false),
        }
    }

    fn for_in(&mut self, scope: u32, target: &ForTarget, body: &Stmt, ctl: Ctl) -> PResult<()> {
        self.op(op::FOR_IN);
        self.ctl.push(Ctl::Drop(1));
        self.ctl.push(ctl);
        let top = self.out.len();
        let end = self.jump(op::FOR_IN_NEXT);
        self.enter_block(scope);
        self.for_target(target)?;
        self.statement(body)?;
        self.leave_block();
        self.jump_to(op::JMP, top);
        self.end_loop(Some(top));
        self.land(end);
        self.ctl.pop();
        self.op(op::POP);
        Ok(())
    }

    fn for_of(
        &mut self,
        scope: u32,
        target: &ForTarget,
        is_await: bool,
        body: &Stmt,
        ctl: Ctl,
    ) -> PResult<()> {
        self.op1(op::ITER, is_await as u32);
        // A break closes the iterator, so the loop is outside of it.
        self.ctl.push(ctl);
        let handler = self.jump(op::TRY);
        self.ctl.push(Ctl::Iter(is_await));
        // `continue` stays inside, so it needs a loop of its own in here.
        let labels = match &self.ctl[self.ctl.len() - 2] {
            Ctl::Loop { labels, .. } => labels.clone(),
            _ => Vec::new(),
        };
        self.ctl.push(Ctl::Loop {
            labels,
            breaks: Vec::new(),
            continues: Vec::new(),
            is_loop: true,
        });
        let inner = self.ctl.len() - 1;
        let top = self.out.len();
        let end = if is_await {
            self.op(op::ITER_CALL);
            self.op(op::AWAIT);
            self.jump(op::ITER_UNPACK)
        } else {
            self.jump(op::ITER_NEXT)
        };
        self.enter_block(scope);
        self.for_target(target)?;
        self.statement(body)?;
        self.leave_block();
        self.jump_to(op::JMP, top);
        // Breaks were given to the outer one, see `jump_out`.
        debug_assert_eq!(inner, self.ctl.len() - 1);
        self.end_loop(Some(top));
        self.ctl.pop();
        self.land(handler);
        if is_await {
            self.close_async_throw();
        } else {
            self.op(op::ITER_CLOSE_THROW);
        }
        self.land(end);
        self.op(op::END_TRY);
        self.op1(op::NIP, 2);
        self.op(op::POP);
        self.end_loop(None);
        Ok(())
    }

    /// `[iterator next ended error]`: closes an async iterator and throws the error.
    fn close_async_throw(&mut self) {
        let e = self.local();
        self.op1(op::SET_LOC, e);
        let handler = self.jump(op::TRY);
        self.op1(op::ITER_RETURN, 1);
        let none = self.jump(op::JEMPTY);
        self.op(op::AWAIT);
        self.op(op::POP);
        self.land(none);
        self.op(op::END_TRY);
        let throw = self.jump(op::JMP);
        self.land(handler);
        self.op(op::POP);
        self.land(throw);
        self.op1(op::GET_LOC, e);
        self.op(op::THROW);
        self.next_local -= 1;
    }

    /// `[iterator next ended] -> []`
    fn close_iter(&mut self, is_async: bool) {
        if !is_async {
            self.op(op::ITER_CLOSE);
            return;
        }
        self.op1(op::ITER_RETURN, 0);
        let none = self.jump(op::JEMPTY);
        self.op(op::AWAIT);
        self.op(op::CHECK_OBJECT);
        self.op(op::POP);
        self.land(none);
    }

    /// Leaves everything above `keep` in the list of open things. Gives false if a
    /// `finally` block takes over.
    fn unwind(&mut self, keep: usize, exit: Exit) -> bool {
        for i in (keep..self.ctl.len()).rev() {
            match &self.ctl[i] {
                Ctl::Loop { .. } => {}
                Ctl::Env => self.op(op::POP_ENV),
                Ctl::Handler => self.op(op::END_TRY),
                Ctl::Iter(is_async) => {
                    let is_async = *is_async;
                    // A `yield` inside an expression may have left values above.
                    self.op(op::CUT);
                    self.op(op::END_TRY);
                    self.close_iter(is_async);
                }
                Ctl::Drop(n) => {
                    for _ in 0..*n {
                        self.op(op::POP);
                    }
                }
                Ctl::Finally(exits) => {
                    let k = exits.iter().position(|e| *e == exit).unwrap_or(exits.len());
                    if k == exits.len()
                        && let Ctl::Finally(exits) = &mut self.ctl[i]
                    {
                        exits.push(exit);
                    }
                    self.op(op::END_TRY);
                    self.op(op::UNDEF);
                    self.op1(op::INT, zigzag(k as i32 + 2));
                    let h = self.jump(op::JMP);
                    self.finally_jumps.push((i, h));
                    return false;
                }
            }
        }
        true
    }

    fn jump_out(&mut self, label: Atom, is_break: bool) {
        let found = self.ctl.iter().rposition(|c| match c {
            Ctl::Loop {
                labels, is_loop, ..
            } => {
                if label.is_none() {
                    *is_loop || is_break && labels.len() == 1 && labels[0] == self.n.home
                } else {
                    labels.contains(&label)
                }
            }
            _ => false,
        });
        let Some(mut i) = found else { return };
        // The inner half of a `for of` handles only `continue`.
        if is_break && i >= 2 && matches!(self.ctl[i - 1], Ctl::Iter(_)) {
            i -= 2;
        }
        self.leave_to(
            i,
            if is_break {
                Exit::Break(i)
            } else {
                Exit::Continue(i)
            },
        );
    }

    fn leave_to(&mut self, i: usize, exit: Exit) {
        if !self.unwind(i + 1, exit) {
            return;
        }
        let h = self.jump(op::JMP);
        if let Ctl::Loop {
            breaks, continues, ..
        } = &mut self.ctl[i]
        {
            if matches!(exit, Exit::Break(_)) {
                breaks.push(h)
            } else {
                continues.push(h)
            }
        }
    }

    /// `[value]`: returns it after everything open was closed.
    fn return_top(&mut self) {
        let busy = self
            .ctl
            .iter()
            .any(|c| !matches!(c, Ctl::Loop { .. } | Ctl::Env));
        if busy && let Some(tmp) = self.return_local {
            self.op1(op::SET_LOC, tmp);
            if !self.unwind(0, Exit::Return) {
                return;
            }
            self.op1(op::GET_LOC, tmp);
        }
        if self.info.pre.kind == FnKind::DerivedCtor {
            match self.find(self.n.this, u32::MAX - 1) {
                Place::Loc(l, ..) => self.op1(op::GET_LOC, l),
                Place::Env(d, e, ..) => self.op2(op::GET_ENV, d, e),
                _ => self.op(op::EMPTY),
            }
            self.op(op::CTOR_RESULT);
        }
        self.op(op::RET);
    }

    fn try_statement(
        &mut self,
        block: &Block,
        param: Option<&Pat>,
        param_scope: u32,
        handler: Option<&Block>,
        finally: Option<&Block>,
    ) -> PResult<()> {
        let outer = finally.map(|_| {
            let h = self.jump(op::TRY);
            self.ctl.push(Ctl::Finally(Vec::new()));
            h
        });
        if let Some(handler) = handler {
            let h = self.jump(op::TRY);
            // Jumps out of the block must remove the handler too.
            self.ctl.push(Ctl::Handler);
            self.block(block)?;
            self.ctl.pop();
            self.op(op::END_TRY);
            let end = self.jump(op::JMP);
            self.land(h);
            self.reset_completion();
            self.enter_block(param_scope);
            match param {
                Some(p) => self.pattern(p, true)?,
                None => self.op(op::POP),
            }
            self.block(handler)?;
            self.leave_block();
            self.land(end);
        } else {
            self.block(block)?;
        }
        let (Some(outer), Some(finally)) = (outer, finally) else {
            return Ok(());
        };
        let me = self.ctl.len() - 1;
        let Some(Ctl::Finally(exits)) = self.ctl.pop() else {
            return Ok(());
        };
        self.op(op::END_TRY);
        self.op(op::UNDEF);
        self.op1(op::INT, 0);
        let start = self.jump(op::JMP);
        self.land(outer);
        self.op1(op::INT, zigzag(1));
        self.land(start);
        let mut mine = Vec::new();
        self.finally_jumps.retain(|&(i, h)| {
            if i == me {
                mine.push(h);
            }
            i != me
        });
        mine.into_iter().for_each(|h| self.land(h));
        self.ctl.push(Ctl::Drop(2));
        // The block changes the value of the whole statement only if it jumps out.
        let before = self.completion.map(|c| {
            let tmp = self.local();
            self.op1(op::GET_LOC, c);
            self.op1(op::SET_LOC, tmp);
            self.reset_completion();
            tmp
        });
        // A `return` in here that gets lost again must not change the value of one outside.
        let value = self.return_local;
        if value.is_some() {
            self.return_local = Some(self.local());
        }
        self.block(finally)?;
        if value.is_some() {
            self.return_local = value;
            self.next_local -= 1;
        }
        if let (Some(c), Some(tmp)) = (self.completion, before) {
            self.op1(op::GET_LOC, tmp);
            self.op1(op::SET_LOC, c);
            self.next_local -= 1;
        }
        self.ctl.pop();
        let mut holes = Vec::new();
        for k in 0..exits.len() {
            self.op1(op::FINALLY_JUMP, k as u32 + 2);
            holes.push(self.hole());
        }
        self.op(op::END_FINALLY);
        if exits.is_empty() {
            return Ok(());
        }
        let end = self.jump(op::JMP);
        for (exit, h) in exits.into_iter().zip(holes) {
            self.land(h);
            self.op(op::POP);
            match exit {
                Exit::Return => {
                    if let Some(l) = self.return_local {
                        self.op1(op::GET_LOC, l);
                    }
                    self.return_top();
                }
                Exit::Break(i) | Exit::Continue(i) => self.leave_to(i, exit),
            }
        }
        self.land(end);
        Ok(())
    }

    fn switch(
        &mut self,
        scope: u32,
        value: &Expr,
        cases: &[(Option<Expr>, Vec<Stmt>)],
    ) -> PResult<()> {
        self.reset_completion();
        self.expr(value)?;
        let tmp = self.local();
        self.op1(op::SET_LOC, tmp);
        // A switch is something `break` finds, but `continue` does not.
        let labels = vec![self.n.home];
        self.ctl.push(Ctl::Loop {
            labels,
            breaks: Vec::new(),
            continues: Vec::new(),
            is_loop: false,
        });
        self.enter_block(scope);
        let mut holes = Vec::new();
        for (test, _) in cases {
            holes.push(match test {
                Some(e) => {
                    self.op1(op::GET_LOC, tmp);
                    self.expr(e)?;
                    self.op(op::SEQ);
                    Some(self.jump(op::JT))
                }
                None => None,
            });
        }
        let default = self.jump(op::JMP);
        let mut has_default = false;
        for ((_, body), hole) in cases.iter().zip(holes) {
            match hole {
                Some(h) => self.land(h),
                None => {
                    self.land(default);
                    has_default = true;
                }
            }
            self.statements(body)?;
        }
        if !has_default {
            self.land(default);
        }
        self.leave_block();
        self.end_loop(None);
        self.next_local -= 1;
        Ok(())
    }

    // Expressions

    /// Jumps if the condition is `when`, and goes on otherwise.
    fn condition(&mut self, e: &Expr, when: bool) -> PResult<Vec<usize>> {
        match &bare(e).ex {
            Ex::Unary(T::Not, inner) => return self.condition(inner, !when),
            Ex::Logical(o @ (T::AndAnd | T::OrOr), all) => {
                // One side decides early, the other only at the end.
                let early = *o == T::OrOr;
                let mut holes = Vec::new();
                let mut skip = Vec::new();
                for (i, e) in all.iter().enumerate() {
                    if i + 1 == all.len() || early == when {
                        holes.extend(self.condition(e, when)?);
                    } else {
                        skip.extend(self.condition(e, early)?);
                    }
                }
                skip.into_iter().for_each(|h| self.land(h));
                return Ok(holes);
            }
            _ => {}
        }
        self.expr(e)?;
        Ok(vec![self.jump(if when { op::JT } else { op::JF })])
    }

    /// An expression whose value nobody needs.
    fn discard(&mut self, e: &Expr) -> PResult<()> {
        match &e.ex {
            Ex::Assign(T::Assign, target, value) => {
                if let Pat::Ident(name, pos) = &**target
                    && self.dynamic(*name).is_empty()
                {
                    self.named(value, *name)?;
                    self.set_static(*name, *pos);
                    return Ok(());
                }
            }
            Ex::Update(_, by, target) => {
                if let Ex::Ident(name) = target.ex
                    && self.dynamic(name).is_empty()
                {
                    if let Place::Loc(l, k, false) = self.find(name, e.pos)
                        && !matches!(k, DeclKind::Const)
                    {
                        self.op2(op::ADD_LOC, l, zigzag(*by));
                        return Ok(());
                    }
                    self.get_static(name, target.pos);
                    self.op(if *by > 0 { op::INC } else { op::DEC });
                    self.set_static(name, target.pos);
                    return Ok(());
                }
                // The old value is not needed, so the simpler form will do.
                self.update(e.pos, true, *by, target)?;
                self.op(op::POP);
                return Ok(());
            }
            Ex::Paren(inner) => return self.discard(inner),
            Ex::Seq(all) => return all.iter().try_for_each(|e| self.discard(e)),
            Ex::Cond(test, yes, no) => {
                let skip = self.condition(test, false)?;
                self.discard(yes)?;
                let end = self.jump(op::JMP);
                skip.into_iter().for_each(|h| self.land(h));
                self.discard(no)?;
                self.land(end);
                return Ok(());
            }
            Ex::Logical(o @ (T::AndAnd | T::OrOr), all) => {
                let mut holes = Vec::new();
                for (i, e) in all.iter().enumerate() {
                    if i + 1 == all.len() {
                        self.discard(e)?;
                    } else {
                        holes.extend(self.condition(e, *o == T::OrOr)?);
                    }
                }
                holes.into_iter().for_each(|h| self.land(h));
                return Ok(());
            }
            _ => {}
        }
        self.expr(e)?;
        self.op(op::POP);
        Ok(())
    }

    /// An expression that may be a function without a name, which gets this one.
    fn named(&mut self, e: &Expr, name: Atom) -> PResult<()> {
        if is_anonymous(e) {
            match &bare(e).ex {
                Ex::Func(info) => info.name.set(name),
                Ex::Class(c) => return self.class(c, name),
                _ => {}
            }
        }
        self.expr(e)
    }

    fn value_for(&mut self, pat: &Pat, e: &Expr) -> PResult<()> {
        match pat {
            Pat::Ident(name, _) => self.named(e, *name),
            _ => self.expr(e),
        }
    }

    fn expr(&mut self, e: &Expr) -> PResult<()> {
        self.deeper(e.pos)?;
        match &e.ex {
            Ex::Num(n) => self.push_const(Value::num(*n)),
            Ex::BigInt(text) => {
                let text = self.heap.text(*text).to_rust();
                let v = self.heap.big(crate::bigint::Big::parse_literal(&text));
                self.push_const(v);
            }
            Ex::Str(a) => self.push_const(Value::str(*a)),
            Ex::Template(parts, values) => {
                let mut n = 0;
                for (i, part) in parts.iter().enumerate() {
                    if *part != self.heap.empty || i == 0 {
                        self.push_const(Value::str(*part));
                        n += 1;
                    }
                    if let Some(v) = values.get(i) {
                        self.expr(v)?;
                        n += 1;
                    }
                    // The stack does not grow without end.
                    if n > 200 {
                        self.op1(op::CONCAT, n);
                        n = 1;
                    }
                }
                self.mark(e.pos);
                self.op1(op::CONCAT, n);
            }
            Ex::Tagged(tag, parts, values) => {
                self.callee(tag)?;
                let first = self.consts.len() as u32;
                for (cooked, raw) in parts {
                    let v = if cooked.is_none() {
                        Value::UNDEFINED
                    } else {
                        Value::str(*cooked)
                    };
                    self.consts.push(v);
                    self.consts.push(Value::str(*raw));
                }
                self.op2(op::TEMPLATE, self.templates, first);
                self.num(parts.len() as u32);
                self.templates += 1;
                values.iter().try_for_each(|v| self.expr(v))?;
                self.mark(e.pos);
                self.op1(op::CALL, values.len() as u32 + 1);
            }
            Ex::Regexp(source, flags) => {
                let (s, f) = (self.atom(*source), self.atom(*flags));
                self.op2(op::REGEXP, s, f);
            }
            Ex::Ident(name) => self.get(*name, e.pos),
            Ex::This => self.get_static(self.n.this, e.pos),
            Ex::NewTarget => self.get_static(self.n.new_target, e.pos),
            Ex::ImportMeta => self.op(op::IMPORT_META),
            Ex::Import(what, options) => {
                self.expr(what)?;
                match options {
                    Some(o) => self.expr(o)?,
                    None => self.op(op::UNDEF),
                }
                self.mark(e.pos);
                self.op(op::IMPORT);
            }
            Ex::Null => self.op(op::NULL),
            Ex::Bool(b) => self.op(if *b { op::TRUE } else { op::FALSE }),
            Ex::Array(items) => self.array(items)?,
            Ex::Object(props, scope) => self.object(props, *scope)?,
            Ex::Func(info) => {
                let f = self.func(info.clone());
                self.op1(op::CLOSURE, f);
            }
            Ex::Class(c) => self.class(c, StrId::NONE)?,
            Ex::Unary(o, inner) => self.unary(e.pos, *o, inner)?,
            Ex::Update(prefix, by, target) => self.update(e.pos, *prefix, *by, target)?,
            Ex::Binary(first, rest) => {
                self.expr(first)?;
                for (o, e) in rest {
                    if let (T::Minus, Ex::Num(n)) = (o, &e.ex)
                        && n.abs() < 1e6
                        && n.fract() == 0.0
                        && *n != 0.0
                    {
                        self.mark(e.pos);
                        self.op1(op::ADD_INT, zigzag(-*n as i32));
                        continue;
                    }
                    self.expr(e)?;
                    self.mark(e.pos);
                    self.op(binary_op(*o));
                }
            }
            Ex::Logical(o, all) => {
                let jump = match o {
                    T::AndAnd => op::JF_KEEP,
                    T::OrOr => op::JT_KEEP,
                    _ => op::JVALUE_KEEP,
                };
                let mut holes = Vec::new();
                for (i, e) in all.iter().enumerate() {
                    self.expr(e)?;
                    if i + 1 < all.len() {
                        holes.push(self.jump(jump));
                    }
                }
                holes.into_iter().for_each(|h| self.land(h));
            }
            Ex::PrivateIn(name, object) => {
                self.get_static(*name, e.pos);
                self.expr(object)?;
                self.mark(e.pos);
                self.op(op::IN_PRIVATE);
            }
            Ex::Assign(o, target, value) => self.assign(e.pos, *o, target, value)?,
            Ex::Cond(test, yes, no) => {
                let skip = self.condition(test, false)?;
                self.expr(yes)?;
                let end = self.jump(op::JMP);
                skip.into_iter().for_each(|h| self.land(h));
                self.expr(no)?;
                self.land(end);
            }
            Ex::Chain(base, links) => self.chain(base, links, Want::Value)?,
            Ex::New(callee, args) => {
                self.expr(callee)?;
                self.op(op::DUP);
                let n = self.arguments(args)?;
                self.mark(e.pos);
                match n {
                    Some(n) => self.op1(op::NEW, n),
                    None => self.op(op::NEW_SPREAD),
                }
            }
            Ex::Super | Ex::Spread(..) | Ex::CoverInit(..) => {
                return error("unexpected token", e.pos);
            }
            Ex::Seq(all) => {
                for (i, e) in all.iter().enumerate() {
                    if i + 1 == all.len() {
                        self.expr(e)?
                    } else {
                        self.discard(e)?
                    }
                }
            }
            Ex::Yield(value, false) => {
                match value {
                    Some(v) => self.expr(v)?,
                    None => self.op(op::UNDEF),
                }
                let is_async = self.info.pre.is_async;
                self.mark(e.pos);
                if is_async {
                    self.op(op::AWAIT);
                }
                let back = self.jump(op::YIELD);
                let go_on = self.jump(op::JMP);
                self.land(back);
                self.return_received();
                self.land(go_on);
            }
            Ex::Yield(value, true) => {
                if let Some(v) = value {
                    self.expr(v)?;
                }
                self.delegate(e.pos);
            }
            Ex::Await(inner) => {
                self.expr(inner)?;
                self.mark(e.pos);
                self.op(op::AWAIT);
            }
            Ex::Paren(inner) => self.expr(inner)?,
        }
        Ok(())
    }

    /// `[value]`: a generator was told to return this.
    fn return_received(&mut self) {
        if self.info.pre.is_async {
            self.op(op::AWAIT);
        }
        self.return_top();
    }

    fn delegate(&mut self, pos: u32) {
        let is_async = self.info.pre.is_async;
        self.mark(pos);
        self.op1(op::ITER, is_async as u32);
        // `[iterator next ended]` becomes `[iterator next received mode]`.
        self.op(op::POP);
        self.op(op::UNDEF);
        self.op1(op::INT, 0);
        let top = self.out.len();
        self.op(op::DELEGATE);
        if is_async {
            self.op(op::AWAIT);
        }
        let end = self.jump(op::DELEGATE_CHECK);
        self.op(op::DELEGATE_YIELD);
        if is_async {
            // Being told to return a promise means to wait for it first.
            self.op(op::DUP);
            self.op1(op::INT, zigzag(2));
            self.op(op::SEQ);
            let other = self.jump(op::JF);
            self.op(op::POP);
            let handler = self.jump(op::TRY);
            self.op(op::AWAIT);
            self.op(op::END_TRY);
            self.op1(op::INT, zigzag(2));
            let ready = self.jump(op::JMP);
            self.land(handler);
            self.op1(op::NIP, 1);
            self.op1(op::INT, zigzag(1));
            self.land(ready);
            self.land(other);
        }
        self.jump_to(op::JMP, top);
        self.land(end);
        // `[value mode]`: 2 means that the generator must return.
        self.op1(op::INT, zigzag(2));
        self.op(op::SEQ);
        let go_on = self.jump(op::JF);
        self.return_top();
        self.land(go_on);
    }

    fn array(&mut self, items: &[Option<Expr>]) -> PResult<()> {
        let plain = items
            .iter()
            .take_while(|e| matches!(e, Some(e) if !matches!(e.ex, Ex::Spread(..))))
            .count()
            .min(64);
        for e in items[..plain].iter().flatten() {
            self.expr(e)?;
        }
        self.op1(op::NEW_ARRAY, plain as u32);
        for item in &items[plain..] {
            match item {
                None => self.op(op::ARRAY_HOLE),
                Some(Expr {
                    ex: Ex::Spread(inner, _),
                    pos,
                }) => {
                    self.expr(inner)?;
                    self.mark(*pos);
                    self.op(op::ARRAY_SPREAD);
                }
                Some(e) => {
                    self.expr(e)?;
                    self.op(op::ARRAY_PUSH);
                }
            }
        }
        Ok(())
    }

    /// Pushes a key that is already known or is worked out now.
    fn key(&mut self, name: &PropName) -> PResult<()> {
        match name {
            PropName::Name(a) => {
                let v = match self.heap.key_of(*a) {
                    Key::Index(i) => Value::num(i as f64),
                    _ => Value::str(*a),
                };
                self.push_const(v);
            }
            PropName::Private(a) => self.get_static(*a, u32::MAX - 1),
            PropName::Computed(e) => {
                self.expr(e)?;
                self.mark(e.pos);
                self.op(op::TO_KEY);
            }
        }
        Ok(())
    }

    fn is_index(&mut self, a: Atom) -> bool {
        matches!(self.heap.key_of(a), Key::Index(_))
    }

    fn object(&mut self, props: &[Prop], scope: u32) -> PResult<()> {
        if scope != NO_SCOPE {
            self.enter_block(scope);
        }
        self.op(op::NEW_OBJECT);
        if scope != NO_SCOPE && self.open.last().is_some_and(|o| o.env) {
            self.op(op::DUP);
            self.init(self.n.home, 0);
        }
        for p in props {
            match p {
                Prop::Value(PropName::Name(a), e) if !self.is_index(*a) => {
                    self.named(e, *a)?;
                    self.cached(op::DEF_FIELD, *a);
                }
                Prop::Short(a, e) => {
                    self.expr(e)?;
                    self.cached(op::DEF_FIELD, *a);
                }
                Prop::Value(name, e) => {
                    self.key(name)?;
                    self.expr(e)?;
                    if is_anonymous(e) {
                        self.op(op::NAME_FN);
                    }
                    self.op(op::DEF_INDEX);
                }
                Prop::Method(name, info) => self.method(name, info, 4)?,
                Prop::Get(name, info) => self.method(name, info, 5)?,
                Prop::Set(name, info) => self.method(name, info, 6)?,
                Prop::Spread(e, _) => {
                    self.expr(e)?;
                    self.mark(e.pos);
                    self.op(op::COPY_PROPS);
                }
                Prop::Proto(e) => {
                    self.expr(e)?;
                    self.op(op::SET_PROTO);
                }
            }
        }
        if scope != NO_SCOPE {
            self.leave_block();
        }
        Ok(())
    }

    /// `[object] -> [object]`: adds a method, getter or setter.
    fn method(&mut self, name: &PropName, info: &Rc<FuncInfo>, kind: u32) -> PResult<()> {
        self.key(name)?;
        self.closure_named(name, info);
        self.op1(op::DEF_METHOD, kind);
        Ok(())
    }

    /// `[key] -> [key function]`
    fn closure_named(&mut self, name: &PropName, info: &Rc<FuncInfo>) {
        if let PropName::Name(a) | PropName::Private(a) = name {
            info.name.set(*a);
        }
        let f = self.func(info.clone());
        self.op1(op::CLOSURE, f);
        if matches!(name, PropName::Computed(_)) {
            self.op(op::NAME_FN);
        }
    }

    fn unary(&mut self, pos: u32, o: T, inner: &Expr) -> PResult<()> {
        match o {
            T::Typeof => {
                if let Ex::Ident(name) = bare(inner).ex {
                    let holes: Vec<usize> = self
                        .dynamic(name)
                        .into_iter()
                        .map(|d| self.with_op(op::WITH_GET, d, name))
                        .collect();
                    if matches!(self.find(name, inner.pos), Place::Global) {
                        self.cached(op::TYPEOF_GLOBAL, name);
                    } else {
                        self.get_static(name, inner.pos);
                    }
                    holes.into_iter().for_each(|h| self.land(h));
                } else {
                    self.expr(inner)?;
                }
                self.op(op::TYPEOF);
            }
            T::Delete => match &bare(inner).ex {
                Ex::Ident(name) => {
                    let holes: Vec<usize> = self
                        .dynamic(*name)
                        .into_iter()
                        .map(|d| self.with_op(op::WITH_DELETE, d, *name))
                        .collect();
                    if matches!(self.find(*name, u32::MAX - 1), Place::Global) {
                        let c = self.atom(*name);
                        self.op1(op::DELETE_GLOBAL, c);
                    } else {
                        self.op(op::FALSE);
                    }
                    holes.into_iter().for_each(|h| self.land(h));
                }
                Ex::Chain(base, links) => {
                    self.mark(pos);
                    self.chain(base, links, Want::Delete)?;
                }
                _ => {
                    self.discard(inner)?;
                    self.op(op::TRUE);
                }
            },
            T::Void => {
                self.discard(inner)?;
                self.op(op::UNDEF);
            }
            _ => {
                self.expr(inner)?;
                self.mark(pos);
                self.op(match o {
                    T::Not => op::NOT,
                    T::Tilde => op::BIT_NOT,
                    T::Plus => op::PLUS,
                    _ => op::NEG,
                });
            }
        }
        Ok(())
    }

    fn update(&mut self, pos: u32, prefix: bool, by: i32, target: &Expr) -> PResult<()> {
        let t = self.target(target)?;
        self.target_get(&t);
        self.mark(pos);
        if !prefix {
            self.op(op::TO_NUMERIC);
            self.op1(op::TUCK, t.size());
        }
        self.op(if by > 0 { op::INC } else { op::DEC });
        self.target_set(&t);
        if !prefix {
            self.op(op::POP);
        }
        Ok(())
    }

    fn assign(&mut self, pos: u32, o: T, target: &Pat, value: &Expr) -> PResult<()> {
        if o == T::Assign {
            return match target {
                Pat::Ident(..) | Pat::Member(_) => {
                    let t = self.pat_target(target)?;
                    self.value_for(target, value)?;
                    self.mark(pos);
                    self.target_set(&t);
                    Ok(())
                }
                _ => {
                    self.expr(value)?;
                    self.op(op::DUP);
                    self.pattern(target, false)
                }
            };
        }
        let t = self.pat_target(target)?;
        self.target_get(&t);
        let jump = match o {
            T::AndAndEq => Some(op::JF_KEEP),
            T::OrOrEq => Some(op::JT_KEEP),
            T::QQEq => Some(op::JVALUE_KEEP),
            _ => None,
        };
        if let Some(jump) = jump {
            let skip = self.jump(jump);
            self.value_for(target, value)?;
            self.mark(pos);
            self.target_set(&t);
            if t.size() == 0 {
                self.land(skip);
            } else {
                let end = self.jump(op::JMP);
                self.land(skip);
                self.op1(op::NIP, t.size());
                self.land(end);
            }
            return Ok(());
        }
        self.expr(value)?;
        self.mark(pos);
        self.op(match o {
            T::PlusEq => op::ADD,
            T::MinusEq => op::SUB,
            T::StarEq => op::MUL,
            T::SlashEq => op::DIV,
            T::PercentEq => op::MOD,
            T::PowEq => op::POW,
            T::ShlEq => op::SHL,
            T::ShrEq => op::SHR,
            T::UShrEq => op::USHR,
            T::AndEq => op::AND,
            T::OrEq => op::OR,
            _ => op::XOR,
        });
        self.target_set(&t);
        Ok(())
    }

    /// `var x = value`, which writes like an assignment.
    fn assign_to(&mut self, pat: &Pat, value: &Expr) -> PResult<()> {
        if let Pat::Ident(name, pos) = pat {
            let t = self.ident_target(*name, *pos);
            self.named(value, *name)?;
            if t.size() == 0 {
                self.set_static(*name, *pos);
            } else {
                self.target_set(&t);
                self.op(op::POP);
            }
            return Ok(());
        }
        self.expr(value)?;
        self.pattern(pat, false)
    }

    // Things that can be written to

    fn pat_target(&mut self, p: &Pat) -> PResult<Target> {
        match p {
            Pat::Ident(name, pos) => Ok(self.ident_target(*name, *pos)),
            Pat::Member(e) => self.target(e),
            _ => error("this cannot be assigned to", 0),
        }
    }

    fn ident_target(&mut self, name: Atom, pos: u32) -> Target {
        let depths = self.dynamic(name);
        if depths.is_empty() {
            return Target::Ident(name, pos, false);
        }
        let holes: Vec<usize> = depths
            .into_iter()
            .map(|d| self.with_op(op::WITH_REF, d, name))
            .collect();
        self.op(op::EMPTY);
        holes.into_iter().for_each(|h| self.land(h));
        Target::Ident(name, pos, true)
    }

    fn target(&mut self, e: &Expr) -> PResult<Target> {
        let e = bare(e);
        match &e.ex {
            Ex::Ident(name) => Ok(self.ident_target(*name, e.pos)),
            Ex::Chain(base, links) => {
                let Some((last, before)) = links.split_last() else {
                    return error("this cannot be assigned to", e.pos);
                };
                if matches!(base.ex, Ex::Super) && before.is_empty() {
                    self.super_parts(&last.kind)?;
                    return Ok(Target::Super(last.pos));
                }
                if let LinkKind::Call(_) = last.kind {
                    self.expr(e)?;
                    self.mark(e.pos);
                    self.op1(op::THROW_ERROR, throw_kind::NOT_ASSIGNABLE);
                    return Ok(Target::Wrong);
                }
                if before.is_empty() {
                    self.expr(base)?
                } else {
                    self.chain(base, before, Want::Value)?
                }
                match &last.kind {
                    LinkKind::Member(a) => Ok(Target::Field(*a, last.pos)),
                    LinkKind::Index(e) => {
                        self.expr(e)?;
                        Ok(Target::Index(last.pos))
                    }
                    LinkKind::Private(a) => {
                        self.get_static(*a, last.pos);
                        Ok(Target::Private(last.pos))
                    }
                    LinkKind::Call(_) => Ok(Target::Wrong),
                }
            }
            _ => error("this cannot be assigned to", e.pos),
        }
    }

    /// `[] -> [this home key]`
    fn super_parts(&mut self, kind: &LinkKind) -> PResult<()> {
        self.get_static(self.n.this, u32::MAX - 1);
        let home = if self.ast.ctx & ctx::STATIC != 0 {
            self.n.static_home
        } else {
            self.n.home
        };
        self.get_static(home, u32::MAX - 1);
        match kind {
            LinkKind::Member(a) => self.push_const(Value::str(*a)),
            LinkKind::Index(e) => self.expr(e)?,
            _ => {}
        }
        // The expression may have changed the prototype.
        self.op(op::SUPER_BASE);
        Ok(())
    }

    /// `[parts] -> [parts value]`
    fn target_get(&mut self, t: &Target) {
        match *t {
            Target::Ident(name, pos, false) => self.get_static(name, pos),
            Target::Ident(name, pos, true) => {
                let c = self.atom(name);
                self.op1(op::REF_GET, c);
                let h = self.hole();
                self.get_static(name, pos);
                self.land(h);
            }
            Target::Field(name, pos) => {
                self.op(op::DUP);
                self.mark(pos);
                self.cached(op::GET_FIELD, name);
            }
            Target::Index(pos) => {
                self.mark(pos);
                self.op(op::REQUIRE_KEY);
                self.op(op::DUP2);
                self.op(op::GET_INDEX);
            }
            Target::Private(pos) => {
                self.op(op::DUP2);
                self.mark(pos);
                self.op(op::GET_PRIVATE);
            }
            Target::Super(pos) => {
                self.mark(pos);
                self.op(op::TO_KEY);
                self.op(op::DUP3);
                self.op(op::GET_SUPER);
            }
            Target::Wrong => self.op(op::UNDEF),
        }
    }

    /// `[parts value] -> [value]`
    fn target_set(&mut self, t: &Target) {
        match *t {
            Target::Ident(name, pos, false) => {
                self.op(op::DUP);
                self.set_static(name, pos);
            }
            Target::Ident(name, pos, true) => {
                let c = self.atom(name);
                self.op1(op::REF_SET, c);
                let h = self.hole();
                self.op(op::DUP);
                self.set_static(name, pos);
                self.land(h);
            }
            Target::Field(name, _) => self.cached(op::SET_FIELD, name),
            Target::Index(_) => self.op(op::SET_INDEX),
            Target::Private(_) => self.op(op::SET_PRIVATE),
            Target::Super(_) => self.op(op::SET_SUPER),
            Target::Wrong => {}
        }
    }

    // Patterns

    /// `[value] -> [value or default]`
    fn default_value(&mut self, d: &Expr, pat: &Pat) -> PResult<()> {
        let skip = self.jump(op::JDEFINED_KEEP);
        self.value_for(pat, d)?;
        self.land(skip);
        Ok(())
    }

    /// `[value] -> []`: takes it apart. `init` is for new variables.
    fn pattern(&mut self, pat: &Pat, init: bool) -> PResult<()> {
        self.deeper(0)?;
        match pat {
            Pat::Ident(name, pos) => {
                if init {
                    self.init(*name, *pos);
                } else {
                    let t = self.ident_target(*name, *pos);
                    if t.size() == 0 {
                        self.set_static(*name, *pos);
                    } else {
                        self.op(op::SWAP);
                        self.target_set(&t);
                        self.op(op::POP);
                    }
                }
            }
            Pat::Member(e) => {
                let t = self.target(e)?;
                self.op1(op::PICK, t.size());
                self.target_set(&t);
                self.op(op::POP);
                self.op(op::POP);
            }
            Pat::Array(items, rest, pos) => {
                self.mark(*pos);
                self.op1(op::ITER, 0);
                let handler = self.jump(op::TRY);
                self.ctl.push(Ctl::Iter(false));
                for item in items {
                    match item {
                        None => {
                            self.op1(op::ITER_STEP, 0);
                            self.op(op::POP);
                        }
                        Some((p, default)) => self.element(p, default.as_ref(), init, |g, n| {
                            g.op1(op::ITER_STEP, n);
                            Ok(())
                        })?,
                    }
                }
                if let Some(p) = rest {
                    self.element(p, None, init, |g, n| {
                        g.op1(op::ITER_REST, n);
                        Ok(())
                    })?;
                }
                self.ctl.pop();
                self.op(op::END_TRY);
                self.op(op::ITER_CLOSE);
                let end = self.jump(op::JMP);
                self.land(handler);
                self.op(op::ITER_CLOSE_THROW);
                self.land(end);
            }
            Pat::Object(items, rest, pos) => {
                self.mark(*pos);
                self.op(op::REQUIRE_OBJECT);
                let keys = if rest.is_some() {
                    let l = self.local();
                    self.op1(op::NEW_ARRAY, 0);
                    self.op1(op::SET_LOC, l);
                    Some(l)
                } else {
                    None
                };
                for (name, p, default) in items {
                    // A computed key is kept on the stack while the target is found.
                    let simple = match name {
                        PropName::Name(a) if !self.is_index(*a) => Some(*a),
                        _ => None,
                    };
                    let key = if simple.is_none() {
                        let l = self.local();
                        self.key(name)?;
                        self.op1(op::SET_LOC, l);
                        Some(l)
                    } else {
                        None
                    };
                    if let Some(l) = keys {
                        self.op1(op::GET_LOC, l);
                        match (simple, key) {
                            (Some(a), _) => self.push_const(Value::str(a)),
                            (_, Some(k)) => self.op1(op::GET_LOC, k),
                            _ => {}
                        }
                        self.op(op::ARRAY_PUSH);
                        self.op(op::POP);
                    }
                    self.element(p, default.as_ref(), init, |g, n| {
                        g.op1(op::PICK, n);
                        match (simple, key) {
                            (Some(a), _) => g.cached(op::GET_FIELD, a),
                            (_, Some(k)) => {
                                g.op1(op::GET_LOC, k);
                                g.op(op::GET_INDEX);
                            }
                            _ => {}
                        }
                        Ok(())
                    })?;
                    if key.is_some() {
                        self.next_local -= 1;
                    }
                }
                if let (Some(p), Some(l)) = (rest, keys) {
                    self.element(p, None, init, |g, n| {
                        g.op1(op::PICK, n);
                        g.op1(op::GET_LOC, l);
                        g.op(op::REST_OBJECT);
                        Ok(())
                    })?;
                    self.next_local -= 1;
                }
                self.op(op::POP);
            }
        }
        Ok(())
    }

    /// One part of a pattern. `read` pushes its value; it gets the number of values that
    /// were pushed for the target before.
    fn element(
        &mut self,
        p: &Pat,
        default: Option<&Expr>,
        init: bool,
        read: impl FnOnce(&mut Self, u32) -> PResult<()>,
    ) -> PResult<()> {
        let target = match p {
            Pat::Member(e) => Some(self.target(e)?),
            Pat::Ident(name, pos) if !init => Some(self.ident_target(*name, *pos)),
            _ => None,
        };
        read(self, target.as_ref().map_or(0, |t| t.size()))?;
        if let Some(d) = default {
            self.default_value(d, p)?;
        }
        match target {
            Some(Target::Ident(name, pos, false)) => self.set_static(name, pos),
            Some(t) => {
                self.target_set(&t);
                self.op(op::POP);
            }
            None => self.pattern(p, init)?,
        }
        Ok(())
    }

    // Members and calls

    /// Pushes the arguments. Gives their number, or nothing if they are in one array.
    fn arguments(&mut self, args: &[Expr]) -> PResult<Option<u32>> {
        if args.iter().all(|a| !matches!(a.ex, Ex::Spread(..))) && args.len() < 1000 {
            args.iter().try_for_each(|a| self.expr(a))?;
            return Ok(Some(args.len() as u32));
        }
        self.op1(op::NEW_ARRAY, 0);
        for a in args {
            match &a.ex {
                Ex::Spread(inner, _) => {
                    self.expr(inner)?;
                    self.mark(a.pos);
                    self.op(op::ARRAY_SPREAD);
                }
                _ => {
                    self.expr(a)?;
                    self.op(op::ARRAY_PUSH);
                }
            }
        }
        Ok(None)
    }

    /// Pushes a function and its `this`.
    fn callee(&mut self, e: &Expr) -> PResult<()> {
        let inner = bare(e);
        match &inner.ex {
            Ex::Ident(name) => {
                let holes: Vec<usize> = self
                    .dynamic(*name)
                    .into_iter()
                    .map(|d| self.with_op(op::WITH_CALL, d, *name))
                    .collect();
                self.get_static(*name, inner.pos);
                self.op(op::UNDEF);
                holes.into_iter().for_each(|h| self.land(h));
            }
            Ex::Chain(base, links)
                if !matches!(
                    links.last(),
                    Some(Link {
                        kind: LinkKind::Call(_),
                        ..
                    })
                ) =>
            {
                self.chain(base, links, Want::Callee)?;
            }
            _ => {
                self.expr(e)?;
                self.op(op::UNDEF);
            }
        }
        Ok(())
    }

    fn chain(&mut self, base: &Expr, links: &[Link], want: Want) -> PResult<()> {
        let mut nothing = Vec::new();
        // `[function this]` is on the stack instead of one value.
        let mut has_this = false;
        let mut i = 0;
        if matches!(base.ex, Ex::Super) {
            let link = &links[0];
            i = 1;
            if let LinkKind::Call(args) = &link.kind {
                self.super_call(args, link.pos)?;
            } else {
                self.super_parts(&link.kind)?;
                self.mark(link.pos);
                if want == Want::Delete && links.len() == 1 {
                    self.op1(op::THROW_ERROR, throw_kind::SUPER_DELETE);
                    return Ok(());
                }
                let call_next = matches!(
                    links.get(1),
                    Some(Link {
                        kind: LinkKind::Call(_),
                        ..
                    })
                ) || links.len() == 1 && want == Want::Callee;
                self.op(op::GET_SUPER);
                if call_next {
                    self.get_static(self.n.this, u32::MAX - 1);
                    has_this = true;
                }
            }
        } else if matches!(links[0].kind, LinkKind::Call(_)) {
            self.callee(base)?;
            has_this = true;
        } else {
            self.expr(base)?;
        }
        let is_eval = matches!(bare(base).ex, Ex::Ident(a) if a == self.n.eval);
        while i < links.len() {
            let link = &links[i];
            let last = i + 1 == links.len();
            let method = matches!(
                links.get(i + 1),
                Some(Link {
                    kind: LinkKind::Call(_),
                    ..
                })
            ) || last && want == Want::Callee;
            if link.optional {
                nothing.push(self.jump(if has_this {
                    op::JNULLISH_CALL
                } else {
                    op::JNULLISH
                }));
            }
            let delete = last && want == Want::Delete;
            match &link.kind {
                LinkKind::Member(a) => {
                    if delete {
                        let v = match self.heap.key_of(*a) {
                            Key::Index(i) => Value::num(i as f64),
                            _ => Value::str(*a),
                        };
                        self.push_const(v);
                        self.op(op::DELETE);
                    } else {
                        self.mark(link.pos);
                        if *a == self.n.length && !method {
                            self.op1(op::GET_LENGTH, self.ics);
                            self.ics += 1;
                        } else {
                            self.cached(
                                if method {
                                    op::GET_METHOD
                                } else {
                                    op::GET_FIELD
                                },
                                *a,
                            );
                        }
                    }
                }
                LinkKind::Index(e) => {
                    self.expr(e)?;
                    self.mark(link.pos);
                    self.op(if delete {
                        op::DELETE
                    } else if method {
                        op::GET_INDEX_METHOD
                    } else {
                        op::GET_INDEX
                    });
                }
                LinkKind::Private(a) => {
                    if method {
                        self.op(op::DUP);
                    }
                    self.get_static(*a, link.pos);
                    self.mark(link.pos);
                    self.op(op::GET_PRIVATE);
                    if method {
                        self.op(op::SWAP);
                    }
                }
                LinkKind::Call(args) => {
                    let n = self.arguments(args)?;
                    self.mark(if i == 0 {
                        base.pos
                    } else {
                        links[i - 1].pos + 1
                    });
                    match n {
                        n if i == 0 && is_eval && !link.optional => {
                            let at = self.scopes.len() as u32;
                            if let Some(c) = &self.chain {
                                self.scopes.push(c.clone());
                            }
                            let o = if n.is_some() {
                                op::EVAL
                            } else {
                                op::EVAL_SPREAD
                            };
                            let scope = if self.chain.is_some() { at + 1 } else { 0 };
                            self.op2(o, n.unwrap_or(0), scope);
                            let place = if self.in_params { ctx::IN_PARAMS } else { 0 };
                            self.num((self.ast.ctx | place) as u32);
                        }
                        Some(n) => self.op1(op::CALL, n),
                        None => self.op(op::CALL_SPREAD),
                    }
                    if last && want == Want::Delete {
                        self.op(op::POP);
                        self.op(op::TRUE);
                    }
                    if method {
                        self.op(op::UNDEF);
                    }
                }
            }
            has_this = method;
            i += 1;
        }
        if !nothing.is_empty() {
            let end = self.jump(op::JMP);
            nothing.into_iter().for_each(|h| self.land(h));
            match want {
                Want::Value => self.op(op::UNDEF),
                Want::Callee => {
                    self.op(op::UNDEF);
                    self.op(op::UNDEF);
                }
                Want::Delete => self.op(op::TRUE),
            }
            self.land(end);
        }
        Ok(())
    }

    fn super_call(&mut self, args: &[Expr], pos: u32) -> PResult<()> {
        let n = self.n;
        self.get_static(n.static_home, u32::MAX - 1);
        self.op(op::SUPER_CTOR);
        self.get_static(n.new_target, u32::MAX - 1);
        let count = self.arguments(args)?;
        self.mark(pos);
        match count {
            Some(c) => self.op1(op::NEW, c),
            None => self.op(op::NEW_SPREAD),
        }
        // `this` may be set only once.
        let place = self.find(n.this, u32::MAX - 1);
        match place {
            Place::Loc(l, ..) => self.op1(op::GET_LOC, l),
            Place::Env(d, e, ..) => self.op2(op::GET_ENV, d, e),
            _ => self.op(op::EMPTY),
        }
        let ok = self.jump(op::JEMPTY);
        self.op1(op::THROW_ERROR, throw_kind::SUPER_TWICE);
        self.land(ok);
        self.op(op::DUP);
        match place {
            Place::Loc(l, ..) => self.op1(op::SET_LOC, l),
            Place::Env(d, e, ..) => self.op2(op::SET_ENV, d, e),
            _ => self.op(op::POP),
        }
        self.op(op::DUP);
        self.fields_after();
        Ok(())
    }

    // Classes

    /// Pushes a class. `name` is used if it has none itself.
    fn class(&mut self, c: &Class, name: Atom) -> PResult<()> {
        let n = self.n;
        self.enter_block(c.scope);
        // Private names first: everything inside may use them.
        for d in &self.ast.scopes[c.scope as usize].decls {
            if self.heap.text(d.name).get(0) == Some(b'#' as u16) {
                let a = self.atom(d.name);
                self.op1(op::PRIVATE_NAME, a);
                self.init(d.name, 0);
            }
        }
        match &c.parent {
            Some(e) => {
                self.expr(e)?;
                self.mark(e.pos);
            }
            None => self.op(op::EMPTY),
        }
        if !name.is_none() && c.name.is_none() {
            c.ctor.name.set(name);
        }
        let f = self.func(c.ctor.clone());
        self.op1(op::CLASS, f);
        // `[class prototype]`
        self.op(op::DUP);
        self.init_if_used(n.home);
        self.op1(op::PICK, 1);
        self.init_if_used(n.static_home);
        let own = self.local();
        let statics = self.local();
        let has_static = c.members.iter().any(|m| {
            m.is_static
                && match &m.kind {
                    MemberKind::Method(k, _) | MemberKind::Get(k, _) | MemberKind::Set(k, _) => {
                        matches!(k, PropName::Private(_))
                    }
                    _ => true,
                }
        });
        if c.has_fields {
            self.op(op::NEW_FIELDS);
            self.op1(op::SET_LOC, own);
        }
        if has_static {
            self.op(op::NEW_FIELDS);
            self.op1(op::SET_LOC, statics);
        }
        for m in &c.members {
            let list = if m.is_static { statics } else { own };
            match &m.kind {
                MemberKind::Method(k, info) => self.class_method(m.is_static, list, k, info, 0)?,
                MemberKind::Get(k, info) => self.class_method(m.is_static, list, k, info, 1)?,
                MemberKind::Set(k, info) => self.class_method(m.is_static, list, k, info, 2)?,
                MemberKind::Field(k, init) => self.field(list, k, init.as_ref())?,
                MemberKind::Accessor(k, hidden, init) => {
                    self.field(list, &PropName::Private(*hidden), init.as_ref())?;
                    // `[class prototype]`, the functions go on one of them.
                    self.op1(op::PICK, if m.is_static { 1 } else { 0 });
                    self.key(k)?;
                    self.get_static(*hidden, u32::MAX - 1);
                    self.op(op::DEF_ACCESSOR);
                    self.op(op::POP);
                }
                MemberKind::Block(info) => {
                    self.op1(op::GET_LOC, list);
                    self.op(op::UNDEF);
                    let f = self.func(info.clone());
                    self.op1(op::CLOSURE, f);
                    self.op1(op::ADD_FIELD, field_kind::BLOCK);
                    self.op(op::POP);
                }
            }
        }
        self.op(op::POP);
        if !c.name.is_none() {
            self.op(op::DUP);
            self.init(c.name, 0);
        }
        if c.has_fields {
            self.op1(op::GET_LOC, own);
            self.init_if_used(n.fields);
        } else if self.is_used(n.fields) {
            self.op(op::UNDEF);
            self.init_if_used(n.fields);
        }
        if has_static {
            self.op(op::DUP);
            self.op1(op::GET_LOC, statics);
            self.op(op::RUN_FIELDS);
        }
        self.next_local -= 2;
        self.leave_block();
        Ok(())
    }

    fn is_used(&self, name: Atom) -> bool {
        matches!(self.find(name, 0), Place::Env(0, ..))
    }

    fn init_if_used(&mut self, name: Atom) {
        match self.find(name, 0) {
            Place::Env(d, e, ..) if self.is_used(name) => self.op2(op::SET_ENV, d, e),
            _ => self.op(op::POP),
        }
    }

    fn class_method(
        &mut self,
        is_static: bool,
        list: u32,
        key: &PropName,
        info: &Rc<FuncInfo>,
        kind: u32,
    ) -> PResult<()> {
        if let PropName::Private(_) = key {
            self.op1(op::GET_LOC, list);
            self.key(key)?;
            self.closure_named(key, info);
            self.op1(op::ADD_FIELD, field_kind::METHOD + kind);
            self.op(op::POP);
            return Ok(());
        }
        if is_static {
            self.op(op::SWAP);
        }
        self.method(key, info, kind)?;
        if is_static {
            self.op(op::SWAP);
        }
        Ok(())
    }

    fn field(&mut self, list: u32, key: &PropName, init: Option<&Rc<FuncInfo>>) -> PResult<()> {
        self.op1(op::GET_LOC, list);
        self.key(key)?;
        match init {
            Some(info) => {
                if let PropName::Name(a) | PropName::Private(a) = key {
                    info.name.set(*a);
                }
                let f = self.func(info.clone());
                self.op1(op::CLOSURE, f);
                self.op1(op::ADD_FIELD, field_kind::INIT);
            }
            None => {
                self.op(op::UNDEF);
                self.op1(op::ADD_FIELD, field_kind::VALUE);
            }
        }
        self.op(op::POP);
        Ok(())
    }
}

/// What the end of a chain leaves on the stack.
#[derive(Clone, Copy, PartialEq)]
enum Want {
    Value,
    Callee,
    Delete,
}

fn binary_op(t: T) -> u8 {
    match t {
        T::Or => op::OR,
        T::Xor => op::XOR,
        T::And => op::AND,
        T::Eq => op::EQ,
        T::Ne => op::NE,
        T::EqEq => op::SEQ,
        T::NeEq => op::SNE,
        T::Lt => op::LT,
        T::Gt => op::GT,
        T::Le => op::LE,
        T::Ge => op::GE,
        T::In => op::IN,
        T::Instanceof => op::INSTANCEOF,
        T::Shl => op::SHL,
        T::Shr => op::SHR,
        T::UShr => op::USHR,
        T::Plus => op::ADD,
        T::Minus => op::SUB,
        T::Star => op::MUL,
        T::Slash => op::DIV,
        T::Percent => op::MOD,
        _ => op::POW,
    }
}
