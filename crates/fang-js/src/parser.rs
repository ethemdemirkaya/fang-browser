//! Turns source text into a syntax tree and finds out which names belong to which scope.
//!
//! The tree of a function is made only when its code is needed. When a function is found
//! inside another one it is read once to find errors and the names it uses, and then only
//! a short note (`PreFunc`) is kept. Pages load far more code than they run.

use std::rc::Rc;

use crate::ast::*;
use crate::code::{FnKind, FuncInfo, PreFunc, Script, ctx};
use crate::heap::Heap;
use crate::lexer::*;
use crate::limits::Stack;
use crate::names::Names;
use crate::object::FastMap;
use crate::value::StrId;

struct Ref {
    scope: u32,
    name: Atom,
    pos: u32,
    /// Used by a function inside.
    inner: bool,
}

/// The function that is being read.
struct Fun {
    kind: FnKind,
    is_async: bool,
    is_gen: bool,
    strict: bool,
    ctx: u8,
    scopes: Vec<Scope>,
    cur: u32,
    /// Where `var` goes.
    var_scope: u32,
    refs: Vec<Ref>,
    has_eval: bool,
    /// Labels, and whether they name a loop.
    labels: Vec<(Atom, bool)>,
    loops: u32,
    breakable: u32,
    /// Blocks that a `var` was lifted out of.
    lifted: FastMap<(u32, Atom), ()>,
    /// Functions in blocks that may also become variables of the function.
    block_funcs: Vec<(u32, Atom)>,
    /// Inside the parameters of an async function or generator.
    in_params: bool,
    /// See `FuncAst::busy`.
    busy: bool,
    /// The parameters of an arrow function follow the rules for `await` and `yield` of the
    /// code around it.
    outer_await: bool,
    outer_yield: bool,
}

impl Fun {
    fn new(kind: FnKind, is_async: bool, is_gen: bool, strict: bool, ctx: u8) -> Fun {
        let mut f = Fun {
            kind,
            is_async,
            is_gen,
            strict,
            ctx,
            scopes: Vec::new(),
            cur: NO_SCOPE,
            var_scope: 0,
            refs: Vec::new(),
            has_eval: false,
            labels: Vec::new(),
            loops: 0,
            breakable: 0,
            lifted: FastMap::default(),
            block_funcs: Vec::new(),
            in_params: false,
            busy: false,
            outer_await: false,
            outer_yield: false,
        };
        f.push_scope(ScopeKind::Function);
        f
    }

    fn push_scope(&mut self, kind: ScopeKind) -> u32 {
        let id = self.scopes.len() as u32;
        self.scopes.push(Scope {
            parent: self.cur,
            kind,
            decls: Vec::new(),
            index: None,
        });
        self.cur = id;
        id
    }

    fn pop_scope(&mut self) {
        self.cur = self.scopes[self.cur as usize].parent;
    }

    fn scope(&mut self, id: u32) -> &mut Scope {
        &mut self.scopes[id as usize]
    }
}

/// How a script starts.
#[derive(Clone, Copy)]
pub(crate) struct Start {
    pub kind: FnKind,
    pub strict: bool,
    pub ctx: u8,
}

pub(crate) struct Parser<'a> {
    h: &'a mut Heap,
    n: Names,
    script: &'a Rc<Script>,
    lx: Lexer<'a>,
    tok: Token,
    prev_end: u32,
    f: Fun,
    stack: Stack,
    /// How many more nodes the tree may have.
    nodes: usize,
    /// The place of `{a = 1}` or a second `__proto__` that must turn out to be a pattern.
    cover: Option<u32>,
    allow_in: bool,
    module: Option<Box<ModuleAst>>,
    /// Names that a module exports and where.
    exported: Vec<(Atom, u32)>,
    /// Entries of the functions directly inside the one that is being read.
    asked: Vec<u32>,
    /// The name of the function declaration that is about to be read.
    declared: Atom,
    /// `eval` in a place that has no `this` of its own.
    own_this: bool,
}

/// Everything needed to come back to a place.
struct Saved {
    pos: usize,
    tok: Token,
    prev_end: u32,
    refs: usize,
    scopes: usize,
    cover: Option<u32>,
    has_eval: bool,
}

type FnParts = (FuncAst, Box<[Atom]>);
/// A piece of a template: its value and how it was written.
type Part = (Atom, Atom);

pub(crate) struct Env<'a> {
    pub heap: &'a mut Heap,
    pub names: Names,
    pub stack: Stack,
    /// Bytes that the tree may take.
    pub memory: usize,
}

fn make<'a>(env: Env<'a>, script: &'a Rc<Script>, f: Fun) -> Parser<'a> {
    let tok = Token {
        t: T::Eof,
        start: 0,
        end: 0,
        newline: false,
        escaped: false,
        atom: StrId::NONE,
        raw: StrId::NONE,
        tail: false,
        num: 0.0,
    };
    Parser {
        h: env.heap,
        n: env.names,
        script,
        lx: Lexer {
            src: &script.source,
            pos: 0,
            html_comments: !script.is_module,
        },
        tok,
        prev_end: 0,
        f,
        stack: env.stack,
        nodes: env.memory / 64,
        cover: None,
        allow_in: true,
        module: None,
        exported: Vec::new(),
        asked: Vec::new(),
        declared: StrId::NONE,
        own_this: false,
    }
}

/// Reads a whole script, module or `eval` text.
pub(crate) fn parse_script(
    env: Env,
    script: &Rc<Script>,
    start: Start,
    outer_private: &dyn Fn(Atom) -> bool,
) -> PResult<(FuncAst, Rc<PreFunc>)> {
    let is_module = start.kind == FnKind::Module;
    let f = Fun::new(
        start.kind,
        is_module,
        false,
        start.strict || is_module,
        start.ctx,
    );
    let mut p = make(env, script, f);
    if is_module {
        p.module = Some(Box::default());
    }
    p.own_this = start.kind == FnKind::Eval && !outer_private(p.n.this);
    p.advance()?;
    let mut body = Vec::new();
    p.directives(&mut body, true)?;
    while p.tok.t != T::Eof {
        let s = if is_module {
            p.module_item()?
        } else {
            p.statement_item()?
        };
        body.push(s);
    }
    if is_module {
        for (name, pos) in std::mem::take(&mut p.exported) {
            if p.f.scopes[0].find(name).is_none() {
                return error("an exported name is not declared", pos);
            }
        }
    }
    let strict = p.f.strict;
    let module = p.module.take();
    let f = std::mem::replace(&mut p.f, Fun::new(FnKind::Normal, false, false, false, 0));
    let (mut ast, free) = p.finish(f, Vec::new(), body, None, true)?;
    if let Some(&name) = free.iter().find(|&&n| p.is_private(n) && !outer_private(n)) {
        let name = p.h.text(name).to_rust();
        return error(format!("private name {name} is not declared"), 0);
    }
    ast.module = module;
    let end = script.source.len() as u32;
    let pre = PreFunc {
        kind: start.kind,
        start: 0,
        end,
        entry: 0,
        body_end: end,
        length: 0,
        is_async: is_module,
        is_gen: false,
        strict,
        has_eval: ast.has_eval,
        synthetic: false,
        ctx: start.ctx,
        name: StrId::NONE,
        free,
    };
    Ok((ast, Rc::new(pre)))
}

/// Reads the parameters and the body for `new Function`. Both must be complete on their own.
pub(crate) fn check_part(
    env: Env,
    script: &Rc<Script>,
    is_params: bool,
    is_async: bool,
    is_gen: bool,
) -> PResult<()> {
    let f = Fun::new(FnKind::Normal, is_async, is_gen, false, ctx::NEW_TARGET);
    let mut p = make(env, script, f);
    p.advance()?;
    if is_params {
        p.params(T::Eof)?;
    } else {
        let mut body = Vec::new();
        p.directives(&mut body, true)?;
        while p.tok.t != T::Eof {
            p.statement_item()?;
        }
    }
    Ok(())
}

/// Reads a function again, this time to keep its tree.
pub(crate) fn parse_function(env: Env, info: &FuncInfo) -> PResult<FuncAst> {
    let pre = &info.pre;
    // Errors in names were found the first time.
    let f = Fun::new(pre.kind, pre.is_async, pre.is_gen, pre.strict, pre.ctx);
    let mut p = make(env, &info.script, f);
    // What comes after the body does not belong to it.
    p.lx.src = &info.script.source[..pre.body_end as usize];
    p.lx.pos = pre.entry as usize;
    p.advance()?;
    if pre.kind == FnKind::Arrow && pre.is_async {
        p.advance()?;
    }
    let (ast, _) = p.function_rest(pre.name)?;
    // The notes about functions inside have moved into the tree.
    let mut known = info.script.known.borrow_mut();
    for e in &p.asked {
        known.remove(e);
    }
    Ok(ast)
}

fn binary_rank(t: T) -> u8 {
    match t {
        T::QQ => 1,
        T::OrOr => 2,
        T::AndAnd => 3,
        T::Or => 4,
        T::Xor => 5,
        T::And => 6,
        T::Eq | T::Ne | T::EqEq | T::NeEq => 7,
        T::Lt | T::Gt | T::Le | T::Ge | T::In | T::Instanceof => 8,
        T::Shl | T::Shr | T::UShr => 9,
        T::Plus | T::Minus => 10,
        T::Star | T::Slash | T::Percent => 11,
        T::StarStar => 12,
        _ => 0,
    }
}

fn is_assign(t: T) -> bool {
    t as u8 >= T::Assign as u8 && t as u8 <= T::QQEq as u8
}

fn is_reserved(t: T) -> bool {
    t as u8 >= T::Break as u8 || t == T::EscapedKeyword
}

/// The same expression without brackets around it.
pub(crate) fn bare(mut e: &Expr) -> &Expr {
    while let Ex::Paren(inner) = &e.ex {
        e = inner;
    }
    e
}

impl<'a> Parser<'a> {
    fn fail<X>(&self, message: &str) -> PResult<X> {
        error(message, self.tok.start)
    }

    fn unexpected<X>(&self) -> PResult<X> {
        if self.tok.t == T::Eof {
            return self.fail("unexpected end of input");
        }
        let text = &self.script.source[self.tok.start as usize..self.tok.end as usize];
        let text: String = String::from_utf8_lossy(text).chars().take(30).collect();
        self.fail(&format!("unexpected token '{text}'"))
    }

    fn advance(&mut self) -> PResult<()> {
        self.prev_end = self.tok.end;
        self.tok = self.lx.next(self.h, &self.n)?;
        Ok(())
    }

    fn eat(&mut self, t: T) -> PResult<bool> {
        if self.tok.t == t {
            self.advance()?;
            return Ok(true);
        }
        Ok(false)
    }

    fn expect(&mut self, t: T) -> PResult<()> {
        if self.tok.t != t {
            return self.unexpected();
        }
        self.advance()
    }

    fn save(&self) -> Saved {
        Saved {
            pos: self.lx.pos,
            tok: self.tok,
            prev_end: self.prev_end,
            refs: self.f.refs.len(),
            scopes: self.f.scopes.len(),
            cover: self.cover,
            has_eval: self.f.has_eval,
        }
    }

    fn restore(&mut self, s: Saved) {
        self.lx.pos = s.pos;
        self.tok = s.tok;
        self.prev_end = s.prev_end;
        self.f.refs.truncate(s.refs);
        self.f.scopes.truncate(s.scopes);
        self.cover = s.cover;
        self.f.has_eval = s.has_eval;
    }

    fn peek(&mut self) -> PResult<Token> {
        let pos = self.lx.pos;
        let t = self.lx.next(self.h, &self.n);
        self.lx.pos = pos;
        t
    }

    /// Is this the word `name`, written without escapes?
    fn is_word(&self, name: Atom) -> bool {
        self.tok.t == T::Ident && self.tok.atom == name && !self.tok.escaped
    }

    fn is_private(&self, name: Atom) -> bool {
        self.h.text(name).get(0) == Some(b'#' as u16)
    }

    fn semicolon(&mut self) -> PResult<()> {
        if self.eat(T::Semi)? || self.tok.t == T::RBrace || self.tok.t == T::Eof || self.tok.newline
        {
            return Ok(());
        }
        self.unexpected()
    }

    /// Counts a node and checks the depth. Called wherever the grammar can nest.
    fn deeper(&mut self) -> PResult<()> {
        if !self.stack.ok() || self.nodes == 0 {
            let what = if self.nodes == 0 {
                "script is too big"
            } else {
                "script is nested too deeply"
            };
            return Err(Box::new(SyntaxError {
                message: what.into(),
                pos: self.tok.start,
                too_big: true,
            }));
        }
        self.nodes -= 1;
        Ok(())
    }

    fn e(&mut self, pos: u32, ex: Ex) -> Expr {
        self.nodes = self.nodes.saturating_sub(1);
        Expr { pos, ex }
    }

    fn refer(&mut self, name: Atom) {
        let scope = self.f.cur;
        self.f.refs.push(Ref {
            scope,
            name,
            pos: self.tok.start,
            inner: false,
        });
    }

    // Names and scopes

    /// Checks that a word may be used as a name here.
    fn check_name(&self, tok: &Token) -> PResult<()> {
        self.check_label(tok)?;
        if tok.atom == self.n.arguments && self.f.ctx & ctx::NO_ARGUMENTS != 0 {
            return error("arguments cannot be used here", tok.start);
        }
        Ok(())
    }

    /// The same for the name of a label, which may be `arguments` everywhere.
    fn check_label(&self, tok: &Token) -> PResult<()> {
        let (a, n) = (tok.atom, &self.n);
        if tok.t != T::Ident {
            return error("a reserved word cannot be a name", tok.start);
        }
        let strict = self.f.strict;
        if strict
            && [
                n.kw_let,
                n.kw_static,
                n.implements,
                n.interface,
                n.package,
                n.kw_private,
                n.kw_protected,
                n.kw_public,
                n.kw_yield,
            ]
            .contains(&a)
        {
            return error("a reserved word cannot be a name", tok.start);
        }
        let f = &self.f;
        if a == n.kw_yield && (f.is_gen || f.in_params && f.outer_yield) {
            return error("yield cannot be a name here", tok.start);
        }
        if a == n.kw_await
            && (f.is_async
                || self.script.is_module
                || f.ctx & ctx::NO_AWAIT != 0
                || f.in_params && f.outer_await)
        {
            return error("await cannot be a name here", tok.start);
        }
        Ok(())
    }

    fn check_binding(&self, tok: &Token) -> PResult<()> {
        self.check_name(tok)?;
        if self.f.strict && (tok.atom == self.n.eval || tok.atom == self.n.arguments) {
            return error("eval and arguments cannot be declared here", tok.start);
        }
        Ok(())
    }

    fn binding_name(&mut self) -> PResult<Atom> {
        let tok = self.tok;
        if tok.t != T::Ident && !is_reserved(tok.t) {
            return self.unexpected();
        }
        self.check_binding(&tok)?;
        self.advance()?;
        Ok(tok.atom)
    }

    fn duplicate<X>(&self, name: Atom, pos: u32) -> PResult<X> {
        let name = self.h.text(name).to_rust();
        error(format!("{name} is already declared"), pos)
    }

    fn declare(&mut self, name: Atom, kind: DeclKind, pos: u32) -> PResult<()> {
        self.declare_func(name, kind, pos, None)
    }

    fn declare_func(
        &mut self,
        name: Atom,
        kind: DeclKind,
        pos: u32,
        func: Option<Rc<FuncInfo>>,
    ) -> PResult<()> {
        let cur = self.f.cur;
        let var_scope = self.f.var_scope;
        let at_top = cur == var_scope;
        // The place may be read only after the declaration.
        let ready = if kind.lexical() { u32::MAX } else { 0 };
        let decl = Decl {
            name,
            kind,
            captured: false,
            pos: ready,
            early: false,
            func,
            private: 0,
        };
        // Functions at the top of a module are like `let`.
        let var_like = kind == DeclKind::Var
            || (kind == DeclKind::Func && at_top && self.f.kind != FnKind::Module);
        if var_like {
            let mut s = cur;
            while s != var_scope {
                let scope = &self.f.scopes[s as usize];
                if let Some(i) = scope.find(name)
                    && scope.decls[i].kind != DeclKind::CatchParam
                {
                    return self.duplicate(name, pos);
                }
                let parent = scope.parent;
                self.f.lifted.insert((s, name), ());
                s = parent;
            }
            let scope = self.f.scope(var_scope);
            if let Some(i) = scope.find(name) {
                let old = &mut scope.decls[i];
                if old.kind.lexical() {
                    return self.duplicate(name, pos);
                }
                if decl.func.is_some() {
                    // A parameter with the name of a function keeps its place.
                    if old.kind != DeclKind::Param {
                        old.kind = DeclKind::Func;
                    }
                    old.func = decl.func;
                }
                return Ok(());
            }
            scope.add(decl);
            return Ok(());
        }
        if self.f.lifted.contains_key(&(cur, name)) {
            return self.duplicate(name, pos);
        }
        let sloppy = !self.f.strict;
        let scope = self.f.scope(cur);
        if let Some(i) = scope.find(name) {
            let old = &mut scope.decls[i];
            let plain = |f: &Option<Rc<FuncInfo>>| {
                f.as_ref().is_some_and(|f| !f.pre.is_async && !f.pre.is_gen)
            };
            if sloppy
                && kind == DeclKind::Func
                && old.kind == DeclKind::Func
                && !at_top
                && plain(&old.func)
                && plain(&decl.func)
            {
                old.func = decl.func;
                return Ok(());
            }
            if matches!(kind, DeclKind::CatchParam | DeclKind::Param)
                || old.kind != DeclKind::Hidden
            {
                return self.duplicate(name, pos);
            }
        }
        // `let` in a body cannot have the name of a parameter.
        if at_top && matches!(scope.kind, ScopeKind::Body)
            || matches!(scope.kind, ScopeKind::Block) && self.is_catch_body(cur)
        {
            let parent = self.f.scopes[cur as usize].parent as usize;
            if self.f.scopes[parent].find(name).is_some() {
                return self.duplicate(name, pos);
            }
        }
        self.f.scope(cur).add(decl);
        Ok(())
    }

    fn is_catch_body(&self, scope: u32) -> bool {
        let parent = self.f.scopes[scope as usize].parent;
        parent != NO_SCOPE && self.f.scopes[parent as usize].kind == ScopeKind::Catch
    }

    /// From here on the names of a pattern have values.
    fn ready(&mut self, pat: &Pat) {
        let pos = self.prev_end;
        let mut names = Vec::new();
        pattern_names(pat, &mut names);
        let cur = self.f.cur;
        for name in names {
            let scope = self.f.scope(cur);
            if let Some(i) = scope.find(name) {
                scope.decls[i].pos = pos;
            }
        }
    }

    /// Finds the scope of every name and gives the names that belong further out.
    fn finish(
        &mut self,
        mut f: Fun,
        params: Vec<Param>,
        body: Vec<Stmt>,
        value: Option<Expr>,
        simple: bool,
    ) -> PResult<FnParts> {
        let mut copies = Vec::new();
        for (block, name) in std::mem::take(&mut f.block_funcs) {
            let mut s = f.scopes[block as usize].parent;
            let mut free = true;
            loop {
                let scope = &f.scopes[s as usize];
                if let Some(i) = scope.find(name) {
                    let kind = scope.decls[i].kind;
                    let top = s == f.var_scope;
                    free &= kind == DeclKind::CatchParam
                        || top && !kind.lexical() && kind != DeclKind::Param
                        || !top && kind == DeclKind::Hidden;
                }
                if s == f.var_scope {
                    break;
                }
                s = scope.parent;
            }
            // A parameter blocks it too, even if the body has a scope of its own.
            if f.var_scope != 0 && f.scopes[0].find(name).is_some() {
                free = false;
            }
            if free && !f.strict {
                let top = &mut f.scopes[f.var_scope as usize];
                if top.find(name).is_none() {
                    top.add(Decl {
                        name,
                        kind: DeclKind::Var,
                        captured: false,
                        pos: 0,
                        early: false,
                        func: None,
                        private: 0,
                    });
                }
                copies.push((block, name));
            }
        }
        let own_this = match f.kind {
            FnKind::Arrow => false,
            FnKind::Eval => self.own_this,
            _ => true,
        };
        let n = self.n;
        let hidden = [n.this, n.new_target, n.arguments];
        let has_arguments = !matches!(
            f.kind,
            FnKind::Script
                | FnKind::Module
                | FnKind::Field
                | FnKind::StaticBlock
                | FnKind::Arrow
                | FnKind::Eval
        );
        // `var arguments` in a body with a scope of its own starts with the object.
        if has_arguments
            && f.var_scope != 0
            && f.scopes[0].find(n.arguments).is_none()
            && let Some(i) = f.scopes[f.var_scope as usize].find(n.arguments)
            && f.scopes[f.var_scope as usize].decls[i].kind == DeclKind::Var
        {
            f.scopes[0].add(Decl {
                name: n.arguments,
                kind: DeclKind::Hidden,
                captured: false,
                pos: 0,
                early: false,
                func: None,
                private: 0,
            });
        }
        let mut free: FastMap<Atom, ()> = FastMap::default();
        let mut free_order = Vec::new();
        for r in &f.refs {
            let mut s = r.scope;
            let mut found = false;
            while s != NO_SCOPE {
                let scope = &mut f.scopes[s as usize];
                if let Some(i) = scope.find(r.name) {
                    let in_switch = scope.kind == ScopeKind::Switch;
                    let d = &mut scope.decls[i];
                    d.captured |= r.inner;
                    d.early |= !r.inner && (r.pos < d.pos || in_switch) && d.pos != 0;
                    found = true;
                    break;
                }
                s = scope.parent;
            }
            if found {
                continue;
            }
            if own_this && hidden.contains(&r.name) && (r.name != n.arguments || has_arguments) {
                let d = Decl {
                    name: r.name,
                    kind: DeclKind::Hidden,
                    captured: r.inner,
                    pos: 0,
                    early: false,
                    func: None,
                    private: 0,
                };
                f.scopes[0].add(d);
            } else if free.insert(r.name, ()).is_none() {
                free_order.push(r.name);
            }
        }
        if f.has_eval {
            // It can ask for any variable by name.
            for s in &mut f.scopes {
                s.decls.iter_mut().for_each(|d| d.captured = true);
            }
        }
        let ast = FuncAst {
            params,
            body,
            value,
            scopes: f.scopes,
            body_scope: f.var_scope,
            has_eval: f.has_eval,
            busy: f.busy,
            strict: f.strict,
            simple,
            copies,
            ctx: f.ctx,
            module: None,
        };
        Ok((ast, free_order.into()))
    }

    // Functions

    /// Reads the parameters and the body of a function. `self.f` is already the new one and
    /// the current token is the first of the parameters.
    fn function_rest(&mut self, name: Atom) -> PResult<FnParts> {
        let kind = self.f.kind;
        let declared = std::mem::replace(&mut self.declared, StrId::NONE);
        let mut params = Vec::new();
        let mut simple = true;
        let mut value = None;
        let mut body = Vec::new();
        match kind {
            FnKind::Field => {
                self.expect(T::Assign)?;
                value = Some(self.assign()?);
            }
            FnKind::StaticBlock => {
                self.expect(T::LBrace)?;
                while self.tok.t != T::RBrace {
                    body.push(self.statement_item()?);
                }
            }
            _ => {
                if kind == FnKind::Arrow && self.tok.t != T::LParen {
                    let tok = self.tok;
                    self.f.in_params = true;
                    let name = self.binding_name()?;
                    self.f.in_params = false;
                    self.declare(name, DeclKind::Param, tok.start)?;
                    params.push(Param {
                        pat: Pat::Ident(name, tok.start),
                        default: None,
                        rest: false,
                    });
                } else {
                    self.expect(T::LParen)?;
                    params = self.params(T::RParen)?;
                    self.advance()?;
                }
                simple = params
                    .iter()
                    .all(|p| p.default.is_none() && !p.rest && matches!(p.pat, Pat::Ident(..)));
                match kind {
                    FnKind::Getter if !params.is_empty() => {
                        return self.fail("a getter has no parameters");
                    }
                    FnKind::Setter if params.len() != 1 || params[0].rest => {
                        return self.fail("a setter has one parameter");
                    }
                    _ => {}
                }
                if kind == FnKind::Arrow {
                    if self.tok.t != T::Arrow || self.tok.newline {
                        return self.unexpected();
                    }
                    self.advance()?;
                }
                if !simple {
                    self.f.var_scope = self.f.push_scope(ScopeKind::Body);
                }
                if kind == FnKind::Arrow && self.tok.t != T::LBrace {
                    value = Some(self.assign()?);
                } else {
                    self.expect(T::LBrace)?;
                    self.allow_in = true;
                    let was_strict = self.f.strict;
                    self.directives(&mut body, simple)?;
                    if self.f.strict && !was_strict {
                        let name = if declared.is_none() { name } else { declared };
                        self.recheck(&params, name)?;
                    }
                    while self.tok.t != T::RBrace {
                        body.push(self.statement_item()?);
                    }
                }
            }
        }
        // The name of a function expression, unless something inside has the same name.
        if kind == FnKind::Normal && !name.is_none() && self.f.scopes[0].find(name).is_none() {
            let d = Decl {
                name,
                kind: DeclKind::SelfName,
                captured: false,
                pos: 0,
                early: false,
                func: None,
                private: 0,
            };
            self.f.scopes[0].add(d);
        }
        let f = std::mem::replace(&mut self.f, Fun::new(kind, false, false, false, 0));
        self.finish(f, params, body, value, simple)
    }

    /// `"use strict"` in the body also counts for the names before it.
    fn recheck(&mut self, params: &[Param], name: Atom) -> PResult<()> {
        let mut names = vec![name];
        params
            .iter()
            .for_each(|p| pattern_names(&p.pat, &mut names));
        for (i, &a) in names.iter().enumerate() {
            if a.is_none() {
                continue;
            }
            let tok = Token {
                atom: a,
                t: T::Ident,
                ..self.tok
            };
            self.check_binding(&tok)?;
            if i > 0 && names[1..i].contains(&a) {
                return self.duplicate(a, tok.start);
            }
        }
        Ok(())
    }

    fn params(&mut self, end: T) -> PResult<Vec<Param>> {
        let mut out: Vec<Param> = Vec::new();
        let mut dup = None;
        let mut simple = true;
        self.f.in_params = true;
        let allow_in = std::mem::replace(&mut self.allow_in, true);
        while self.tok.t != end {
            let pos = self.tok.start;
            let rest = self.eat(T::Ellipsis)?;
            let pat = self.binding(DeclKind::Param, &mut dup)?;
            let default = if !rest && self.eat(T::Assign)? {
                Some(self.assign()?)
            } else {
                None
            };
            simple &= !rest && default.is_none() && matches!(pat, Pat::Ident(..));
            self.ready(&pat);
            out.push(Param { pat, default, rest });
            if rest && self.tok.t != end {
                return error("the rest parameter must be the last one", pos);
            }
            if self.tok.t != end {
                self.expect(T::Comma)?;
            }
        }
        self.f.in_params = false;
        self.allow_in = allow_in;
        if let Some((name, pos)) = dup
            && (self.f.strict || !simple || !matches!(self.f.kind, FnKind::Normal))
        {
            return self.duplicate(name, pos);
        }
        if out.len() > 60_000 {
            return self.fail("too many parameters");
        }
        Ok(out)
    }

    fn directives(&mut self, body: &mut Vec<Stmt>, simple: bool) -> PResult<()> {
        let mut octal = None;
        while self.tok.t == T::Str {
            let tok = self.tok;
            if tok.escaped {
                octal = Some(tok.start);
            }
            let s = self.statement()?;
            if let St::Expr(Expr { ex: Ex::Str(_), .. }) = s.st {
                let text = &self.script.source[tok.start as usize + 1..tok.end as usize - 1];
                if text == b"use strict" {
                    if !simple {
                        return error("'use strict' needs simple parameters", tok.start);
                    }
                    self.f.strict = true;
                }
            } else {
                body.push(s);
                break;
            }
            body.push(s);
        }
        if let Some(pos) = octal
            && self.f.strict
        {
            return error("octal escapes are not allowed here", pos);
        }
        Ok(())
    }

    /// Reads a function whose parameters start at the current token and gives a note
    /// about it. `start` is where its text starts.
    fn function(
        &mut self,
        start: u32,
        name: Atom,
        kind: FnKind,
        is_async: bool,
        is_gen: bool,
        extra: u8,
    ) -> PResult<Rc<FuncInfo>> {
        self.deeper()?;
        // An async arrow function starts at the word `async`, which was already read.
        let entry = if kind == FnKind::Arrow {
            start
        } else {
            self.tok.start
        };
        self.asked.push(entry);
        let known = self.script.known.borrow().get(&entry).cloned();
        let pre = match known {
            Some(pre) => {
                self.lx.pos = pre.body_end as usize;
                self.tok.end = pre.body_end;
                self.advance()?;
                pre
            }
            None => {
                let inherited = match kind {
                    FnKind::Arrow => self.f.ctx & !ctx::NO_AWAIT,
                    _ => extra,
                };
                let mut f = Fun::new(kind, is_async, is_gen, self.f.strict, inherited);
                if kind == FnKind::Arrow {
                    let o = &self.f;
                    f.outer_await =
                        o.is_async || o.ctx & ctx::NO_AWAIT != 0 || o.in_params && o.outer_await;
                    f.outer_yield = o.is_gen || o.in_params && o.outer_yield;
                    // Functions in the parameters were read as if they stood outside.
                    if is_async || f.outer_await {
                        let mut known = self.script.known.borrow_mut();
                        for e in self.asked.iter().rev().skip(1).take_while(|&&e| e > entry) {
                            known.remove(e);
                        }
                    }
                }
                let outer = std::mem::replace(&mut self.f, f);
                let (cover, allow_in, asked) = (
                    self.cover.take(),
                    self.allow_in,
                    std::mem::take(&mut self.asked),
                );
                let result = self.function_rest(name);
                self.asked = asked;
                self.cover = cover;
                self.allow_in = allow_in;
                self.f = outer;
                let (ast, free) = result?;
                let has_braces = ast.value.is_none();
                if has_braces && self.tok.t != T::RBrace {
                    return self.unexpected();
                }
                let body_end = if has_braces {
                    self.tok.end
                } else {
                    self.prev_end
                };
                let length = ast
                    .params
                    .iter()
                    .take_while(|p| p.default.is_none() && !p.rest)
                    .count() as u32;
                let pre = Rc::new(PreFunc {
                    kind,
                    start,
                    end: body_end,
                    entry,
                    body_end,
                    length,
                    is_async,
                    is_gen,
                    strict: ast.strict,
                    has_eval: ast.has_eval,
                    synthetic: false,
                    ctx: inherited,
                    name,
                    free,
                });
                self.script.known.borrow_mut().insert(entry, pre.clone());
                if has_braces {
                    self.advance()?;
                }
                pre
            }
        };
        self.use_free(&pre);
        Ok(FuncInfo::new(self.script.clone(), pre))
    }

    fn use_free(&mut self, pre: &PreFunc) {
        let scope = self.f.cur;
        self.f.refs.extend(pre.free.iter().map(|&name| Ref {
            scope,
            name,
            pos: 0,
            inner: true,
        }));
        self.f.has_eval |= pre.has_eval;
        if pre.has_eval {
            self.use_hidden();
        }
    }

    /// `eval` inside may use anything that has no declaration.
    fn use_hidden(&mut self) {
        let n = self.n;
        let c = self.f.ctx;
        let home = if c & ctx::STATIC != 0 {
            n.static_home
        } else {
            n.home
        };
        let mut names = vec![n.this, n.new_target];
        if c & ctx::NO_ARGUMENTS == 0 {
            names.push(n.arguments);
        }
        if c & ctx::SUPER_PROP != 0 {
            names.push(home);
        }
        if c & ctx::SUPER_CALL != 0 {
            names.extend([n.static_home, n.fields]);
        }
        let scope = self.f.cur;
        self.f.refs.extend(names.into_iter().map(|name| Ref {
            scope,
            name,
            pos: 0,
            inner: true,
        }));
    }

    fn function_expr(&mut self, start: u32, is_async: bool) -> PResult<Expr> {
        self.expect(T::Function)?;
        let is_gen = self.eat(T::Star)?;
        let mut name = StrId::NONE;
        if self.tok.t != T::LParen {
            // The rules of the function itself count for the name.
            let outer = (self.f.is_async, self.f.is_gen, self.f.ctx);
            self.f.is_async = is_async;
            self.f.is_gen = is_gen;
            self.f.ctx &= !(ctx::NO_AWAIT | ctx::NO_ARGUMENTS);
            let result = self.binding_name();
            (self.f.is_async, self.f.is_gen, self.f.ctx) = outer;
            name = result?;
        }
        let info = self.function(
            start,
            name,
            FnKind::Normal,
            is_async,
            is_gen,
            ctx::NEW_TARGET,
        )?;
        Ok(self.e(start, Ex::Func(info)))
    }

    /// Declares the function where it stands. Its value is there from the start of the block.
    fn function_decl(&mut self, default: bool) -> PResult<Stmt> {
        let pos = self.tok.start;
        let is_async = self.is_word(self.n.kw_async);
        if is_async {
            self.advance()?;
        }
        self.expect(T::Function)?;
        let is_gen = self.eat(T::Star)?;
        let name_pos = self.tok.start;
        let name = if default && self.tok.t == T::LParen {
            self.n.default_export
        } else {
            self.binding_name()?
        };
        // The function does not have a variable for its own name inside.
        self.declared = name;
        let info = self.function(
            pos,
            StrId::NONE,
            FnKind::Normal,
            is_async,
            is_gen,
            ctx::NEW_TARGET,
        )?;
        self.declared = StrId::NONE;
        info.name.set(if name == self.n.default_export {
            self.n.default
        } else {
            name
        });
        self.declare_func(name, DeclKind::Func, name_pos, Some(info))?;
        let block = self.f.cur;
        let st = if block != self.f.var_scope && !self.f.strict && !is_async && !is_gen {
            self.f.block_funcs.push((block, name));
            St::CopyFunc(name)
        } else {
            St::Empty
        };
        Ok(Stmt { pos, st })
    }

    /// Reads an arrow function that is known to start here because it was read before.
    fn try_arrow(&mut self, start: u32, is_async: bool) -> PResult<Option<Expr>> {
        let known = self
            .script
            .known
            .borrow()
            .get(&start)
            .is_some_and(|p| p.kind == FnKind::Arrow);
        if known {
            self.arrow(start, is_async).map(Some)
        } else {
            Ok(None)
        }
    }

    fn arrow(&mut self, start: u32, is_async: bool) -> PResult<Expr> {
        let info = self.function(start, StrId::NONE, FnKind::Arrow, is_async, false, 0)?;
        Ok(self.e(start, Ex::Func(info)))
    }

    // Classes

    fn class(&mut self, need_name: bool, declare: bool) -> PResult<Box<Class>> {
        self.deeper()?;
        let start = self.tok.start;
        self.expect(T::Class)?;
        let strict = std::mem::replace(&mut self.f.strict, true);
        let mut name = StrId::NONE;
        let name_pos = self.tok.start;
        if self.tok.t == T::Ident {
            name = self.binding_name()?;
        } else if need_name {
            return self.unexpected();
        }
        if declare {
            let outer = if name.is_none() {
                self.n.default_export
            } else {
                name
            };
            self.declare(outer, DeclKind::Class, name_pos)?;
        }
        let scope = self.f.push_scope(ScopeKind::Class);
        for a in [self.n.home, self.n.static_home, self.n.fields] {
            self.declare(a, DeclKind::Hidden, start)?;
        }
        if !name.is_none() {
            self.declare(name, DeclKind::Const, start)?;
        }
        let refs = self.f.refs.len();
        let parent = if self.eat(T::Extends)? {
            Some(self.left_side()?)
        } else {
            None
        };
        self.check_cover()?;
        // The private names of the class are not known in front of its body.
        let around = self.f.scopes[scope as usize].parent;
        for i in refs..self.f.refs.len() {
            if self.is_private(self.f.refs[i].name) {
                self.f.refs[i].scope = around;
            }
        }
        self.expect(T::LBrace)?;
        let allow_in = std::mem::replace(&mut self.allow_in, true);
        let mut ctor = None;
        let mut members = Vec::new();
        let mut has_fields = false;
        while self.tok.t != T::RBrace {
            if self.eat(T::Semi)? {
                continue;
            }
            self.deeper()?;
            if let Some(m) = self.member(&mut ctor, parent.is_some())? {
                has_fields |= !m.is_static
                    && match &m.kind {
                        MemberKind::Field(..) | MemberKind::Accessor(..) => true,
                        MemberKind::Method(n, _)
                        | MemberKind::Get(n, _)
                        | MemberKind::Set(n, _) => {
                            matches!(n, PropName::Private(_))
                        }
                        MemberKind::Block(_) => false,
                    };
                members.push(m);
            }
        }
        let end = self.tok.end;
        let base = match ctor {
            Some(info) => info,
            None => {
                let n = self.n;
                let kind = if parent.is_some() {
                    FnKind::DerivedCtor
                } else {
                    FnKind::Ctor
                };
                let free = if parent.is_some() {
                    vec![n.static_home, n.fields]
                } else {
                    Vec::new()
                };
                let pre = PreFunc {
                    kind,
                    start,
                    end,
                    entry: start,
                    body_end: end,
                    length: 0,
                    is_async: false,
                    is_gen: false,
                    strict: true,
                    has_eval: false,
                    synthetic: true,
                    ctx: 0,
                    name,
                    free: free.into(),
                };
                self.use_free(&pre);
                FuncInfo::new(self.script.clone(), Rc::new(pre))
            }
        };
        // `toString` of a class gives the whole class.
        let pre = &base.pre;
        let mut c = pre.ctx;
        if has_fields {
            c |= ctx::FIELDS;
            let scope = self.f.cur;
            self.f.refs.push(Ref {
                scope,
                name: self.n.fields,
                pos: 0,
                inner: true,
            });
        }
        let pre = PreFunc {
            start,
            end,
            name,
            ctx: c,
            free: pre.free.clone(),
            ..**pre
        };
        let ctor = FuncInfo::new(self.script.clone(), Rc::new(pre));
        self.f.pop_scope();
        self.allow_in = allow_in;
        self.f.strict = strict;
        self.advance()?;
        Ok(Box::new(Class {
            name,
            scope,
            parent,
            ctor,
            members,
            has_fields,
        }))
    }

    fn member(
        &mut self,
        ctor: &mut Option<Rc<FuncInfo>>,
        derived: bool,
    ) -> PResult<Option<Member>> {
        let n = self.n;
        let mut start = self.tok.start;
        let mut is_static = false;
        // Is the word followed by something that makes it a modifier and not a name?
        let modifier = |p: &mut Self, same_line: bool| -> PResult<bool> {
            let next = p.peek()?;
            Ok(
                !matches!(next.t, T::LParen | T::Assign | T::Semi | T::RBrace | T::Eof)
                    && !(same_line && next.newline),
            )
        };
        if self.is_word(n.kw_static) && modifier(self, false)? {
            is_static = true;
            self.advance()?;
            start = self.tok.start;
            if self.tok.t == T::LBrace {
                let c = ctx::SUPER_PROP
                    | ctx::NEW_TARGET
                    | ctx::STATIC
                    | ctx::NO_ARGUMENTS
                    | ctx::NO_AWAIT;
                let info =
                    self.function(start, StrId::NONE, FnKind::StaticBlock, false, false, c)?;
                return Ok(Some(Member {
                    is_static,
                    kind: MemberKind::Block(info),
                }));
            }
        }
        let home = if is_static { ctx::STATIC } else { 0 };
        let mut is_async = false;
        let mut is_gen = false;
        let mut kind = FnKind::Method;
        let mut accessor = false;
        if self.is_word(n.kw_async) && modifier(self, true)? {
            is_async = true;
            self.advance()?;
        } else if (self.is_word(n.get) || self.is_word(n.set))
            && modifier(self, false)?
            && self.peek()?.t != T::Star
        {
            kind = if self.tok.atom == n.get {
                FnKind::Getter
            } else {
                FnKind::Setter
            };
            self.advance()?;
        } else if self.is_word(n.accessor) && modifier(self, true)? && self.peek()?.t != T::Star {
            accessor = true;
            self.advance()?;
        }
        if kind == FnKind::Method && !accessor && self.eat(T::Star)? {
            is_gen = true;
        }
        let name_tok = self.tok;
        let name = if self.tok.t == T::Private {
            let a = self.tok.atom;
            if self.h.text(a).is("#constructor") {
                return self.fail("a private name cannot be #constructor");
            }
            self.advance()?;
            PropName::Private(a)
        } else {
            self.prop_name()?
        };
        let plain =
            matches!(name_tok.t, T::Str) || name_tok.t == T::Ident || is_reserved(name_tok.t);
        let is_ctor_name = plain && name_tok.atom == n.constructor;
        if self.tok.t == T::LParen && !accessor {
            if let PropName::Private(a) = name {
                let bit = match kind {
                    FnKind::Getter => 1,
                    FnKind::Setter => 2,
                    _ => 3,
                };
                self.declare_private(a, bit | if is_static { 4 } else { 0 }, name_tok.start)?;
            }
            if is_ctor_name && !is_static {
                if kind != FnKind::Method || is_async || is_gen {
                    return error("a constructor cannot be of this kind", name_tok.start);
                }
                if ctor.is_some() {
                    return error("a class has only one constructor", name_tok.start);
                }
                let (kind, c) = if derived {
                    (
                        FnKind::DerivedCtor,
                        ctx::SUPER_PROP | ctx::SUPER_CALL | ctx::NEW_TARGET,
                    )
                } else {
                    (FnKind::Ctor, ctx::SUPER_PROP | ctx::NEW_TARGET)
                };
                let info = self.function(start, StrId::NONE, kind, false, false, c)?;
                *ctor = Some(info);
                return Ok(None);
            }
            if is_static && plain && name_tok.atom == n.prototype {
                return error("a static member cannot be called prototype", name_tok.start);
            }
            let info = self.function(
                start,
                StrId::NONE,
                kind,
                is_async,
                is_gen,
                ctx::SUPER_PROP | ctx::NEW_TARGET | home,
            )?;
            let kind = match kind {
                FnKind::Getter => MemberKind::Get(name, info),
                FnKind::Setter => MemberKind::Set(name, info),
                _ => MemberKind::Method(name, info),
            };
            return Ok(Some(Member { is_static, kind }));
        }
        if is_async || is_gen || kind != FnKind::Method {
            return self.unexpected();
        }
        if is_ctor_name || is_static && plain && name_tok.atom == n.prototype {
            return error("a field cannot have this name", name_tok.start);
        }
        if let PropName::Private(a) = name {
            self.declare_private(a, 3 | if is_static { 4 } else { 0 }, name_tok.start)?;
        }
        let init = if self.tok.t == T::Assign {
            let c = ctx::SUPER_PROP | ctx::NEW_TARGET | ctx::NO_ARGUMENTS | home;
            Some(self.function(self.tok.start, StrId::NONE, FnKind::Field, false, false, c)?)
        } else {
            None
        };
        self.semicolon()?;
        if accessor {
            let hidden = self.h.str(&format!("#%{}", name_tok.start));
            let hidden = self.h.atomize(hidden);
            self.declare_private(hidden, 3, name_tok.start)?;
            // The two functions are made by the engine and use the name.
            let kind = MemberKind::Accessor(name, hidden, init);
            return Ok(Some(Member { is_static, kind }));
        }
        Ok(Some(Member {
            is_static,
            kind: MemberKind::Field(name, init),
        }))
    }

    /// `bits`: 1 getter, 2 setter, 3 everything else, 4 static.
    fn declare_private(&mut self, name: Atom, bits: u8, pos: u32) -> PResult<()> {
        let cur = self.f.cur;
        let scope = self.f.scope(cur);
        if let Some(i) = scope.find(name) {
            let old = &mut scope.decls[i];
            // Only a getter and a setter can share a name.
            if old.private & 3 & bits != 0 || old.private & 4 != bits & 4 {
                return self.duplicate(name, pos);
            }
            old.private |= bits;
            return Ok(());
        }
        scope.add(Decl {
            name,
            kind: DeclKind::Hidden,
            captured: false,
            pos: 0,
            func: None,
            private: bits,
            early: false,
        });
        Ok(())
    }

    fn prop_name(&mut self) -> PResult<PropName> {
        let tok = self.tok;
        let name = match tok.t {
            T::LBracket => {
                self.advance()?;
                let allow_in = std::mem::replace(&mut self.allow_in, true);
                let e = self.assign()?;
                self.allow_in = allow_in;
                self.expect(T::RBracket)?;
                return Ok(PropName::Computed(e));
            }
            T::Str => {
                self.check_octal(&tok)?;
                tok.atom
            }
            T::Num => {
                self.check_octal(&tok)?;
                let s = crate::number::to_string(tok.num);
                let s = self.h.str(&s);
                self.h.atomize(s)
            }
            T::BigInt => {
                let text = self.h.text(tok.atom).to_rust();
                let s = crate::bigint::Big::parse_literal(&text).to_string_radix(10);
                let s = self.h.str(&s);
                self.h.atomize(s)
            }
            t if t == T::Ident || is_reserved(t) => tok.atom,
            _ => return self.unexpected(),
        };
        self.advance()?;
        Ok(PropName::Name(name))
    }

    fn check_octal(&self, tok: &Token) -> PResult<()> {
        if tok.escaped && self.f.strict {
            return error("octal numbers and escapes are not allowed here", tok.start);
        }
        Ok(())
    }

    // Patterns

    /// A name or a pattern that declares names.
    fn binding(&mut self, kind: DeclKind, dup: &mut Option<(Atom, u32)>) -> PResult<Pat> {
        self.deeper()?;
        let pos = self.tok.start;
        match self.tok.t {
            T::LBracket => {
                self.f.busy = true;
                self.advance()?;
                let (mut items, mut rest) = (Vec::new(), None);
                while self.tok.t != T::RBracket {
                    if self.eat(T::Comma)? {
                        items.push(None);
                        continue;
                    }
                    if self.eat(T::Ellipsis)? {
                        rest = Some(Box::new(self.binding(kind, dup)?));
                        break;
                    }
                    let pat = self.binding(kind, dup)?;
                    let default = self.default_value()?;
                    items.push(Some((pat, default)));
                    if self.tok.t != T::RBracket {
                        self.expect(T::Comma)?;
                    }
                }
                self.expect(T::RBracket)?;
                Ok(Pat::Array(items, rest, pos))
            }
            T::LBrace => {
                self.advance()?;
                let (mut items, mut rest) = (Vec::new(), None);
                while self.tok.t != T::RBrace {
                    if self.eat(T::Ellipsis)? {
                        let at = self.tok.start;
                        let name = self.binding_name()?;
                        self.declare_binding(name, kind, at, dup)?;
                        rest = Some(Box::new(Pat::Ident(name, at)));
                        break;
                    }
                    let tok = self.tok;
                    let name = self.prop_name()?;
                    if self.eat(T::Colon)? {
                        let pat = self.binding(kind, dup)?;
                        let default = self.default_value()?;
                        items.push((name, pat, default));
                    } else {
                        if tok.t != T::Ident {
                            return error("a name is missing", tok.start);
                        }
                        self.check_binding(&tok)?;
                        self.declare_binding(tok.atom, kind, tok.start, dup)?;
                        let default = self.default_value()?;
                        items.push((name, Pat::Ident(tok.atom, tok.start), default));
                    }
                    if self.tok.t != T::RBrace {
                        self.expect(T::Comma)?;
                    }
                }
                self.expect(T::RBrace)?;
                Ok(Pat::Object(items, rest, pos))
            }
            _ => {
                let name = self.binding_name()?;
                self.declare_binding(name, kind, pos, dup)?;
                Ok(Pat::Ident(name, pos))
            }
        }
    }

    fn declare_binding(
        &mut self,
        name: Atom,
        kind: DeclKind,
        pos: u32,
        dup: &mut Option<(Atom, u32)>,
    ) -> PResult<()> {
        if kind.lexical() && name == self.n.kw_let {
            return error("let cannot be declared here", pos);
        }
        if kind == DeclKind::Param {
            let scope = self.f.scope(0);
            if scope.find(name).is_some() {
                *dup = Some((name, pos));
                return Ok(());
            }
            let d = Decl {
                name,
                kind,
                captured: false,
                pos: u32::MAX,
                early: false,
                func: None,
                private: 0,
            };
            scope.add(d);
            return Ok(());
        }
        self.declare(name, kind, pos)
    }

    fn default_value(&mut self) -> PResult<Option<Expr>> {
        if !self.eat(T::Assign)? {
            return Ok(None);
        }
        let allow_in = std::mem::replace(&mut self.allow_in, true);
        let e = self.assign()?;
        self.allow_in = allow_in;
        Ok(Some(e))
    }

    /// The same for the whole left side, where the result of a call is allowed in old code.
    /// Writing to it fails only when it runs.
    fn to_left_side(&mut self, e: Expr, op: T) -> PResult<Pat> {
        if let Ex::Chain(_, links) = &bare(&e).ex
            && !self.f.strict
            && !matches!(op, T::AndAndEq | T::OrOrEq | T::QQEq)
            && matches!(links.last(), Some(l) if matches!(l.kind, LinkKind::Call(_)))
            && !links.iter().any(|l| l.optional)
        {
            return Ok(Pat::Member(e));
        }
        self.to_target(e, op == T::Assign)
    }

    /// Turns an expression into something that can be written to.
    fn to_target(&mut self, e: Expr, pattern: bool) -> PResult<Pat> {
        self.deeper()?;
        let pos = e.pos;
        match e.ex {
            Ex::Ident(a) => {
                self.check_target_name(a, pos)?;
                Ok(Pat::Ident(a, pos))
            }
            Ex::Chain(base, links) => {
                let last = links.last().map(|l| &l.kind);
                if links.iter().any(|l| l.optional)
                    || matches!(last, Some(LinkKind::Call(_)) | None)
                {
                    return error("this cannot be assigned to", pos);
                }
                Ok(Pat::Member(Expr {
                    pos,
                    ex: Ex::Chain(base, links),
                }))
            }
            Ex::Paren(inner) => {
                if let Ex::Object(..) | Ex::Array(..) = bare(&inner).ex {
                    return error("a pattern cannot be in brackets", pos);
                }
                match self.to_target(*inner, pattern)? {
                    // Functions assigned to a name in brackets do not get that name.
                    Pat::Ident(a, p) => {
                        let inner = Box::new(Expr {
                            pos: p,
                            ex: Ex::Ident(a),
                        });
                        Ok(Pat::Member(Expr {
                            pos,
                            ex: Ex::Paren(inner),
                        }))
                    }
                    other => Ok(other),
                }
            }
            Ex::Array(items) if pattern => {
                self.f.busy = true;
                let count = items.len();
                let (mut out, mut rest) = (Vec::with_capacity(count), None);
                for (i, item) in items.into_iter().enumerate() {
                    match item {
                        None => out.push(None),
                        Some(Expr {
                            ex: Ex::Spread(inner, comma),
                            pos,
                        }) => {
                            if i + 1 != count || comma || matches!(inner.ex, Ex::Assign(..)) {
                                return error("the rest element must be the last one", pos);
                            }
                            rest = Some(Box::new(self.to_target(*inner, true)?));
                        }
                        Some(e) => out.push(Some(self.to_default(e)?)),
                    }
                }
                Ok(Pat::Array(out, rest, pos))
            }
            Ex::Object(props, _) if pattern => {
                let count = props.len();
                let (mut out, mut rest) = (Vec::with_capacity(count), None);
                for (i, p) in props.into_iter().enumerate() {
                    match p {
                        Prop::Value(name, e) => {
                            let (pat, default) = self.to_default(e)?;
                            out.push((name, pat, default));
                        }
                        Prop::Proto(e) => {
                            let (pat, default) = self.to_default(e)?;
                            out.push((PropName::Name(self.n.proto), pat, default));
                        }
                        Prop::Short(a, e) => {
                            let default = match e.ex {
                                Ex::CoverInit(d) => Some(*d),
                                _ => None,
                            };
                            self.check_target_name(a, e.pos)?;
                            out.push((PropName::Name(a), Pat::Ident(a, e.pos), default));
                        }
                        Prop::Spread(e, comma) => {
                            if i + 1 != count
                                || comma
                                || matches!(e.ex, Ex::Object(..) | Ex::Array(..))
                            {
                                return error("wrong rest element", e.pos);
                            }
                            rest = Some(Box::new(self.to_target(e, true)?));
                        }
                        _ => return error("this cannot be assigned to", pos),
                    }
                }
                Ok(Pat::Object(out, rest, pos))
            }
            _ => error("this cannot be assigned to", pos),
        }
    }

    fn to_default(&mut self, e: Expr) -> PResult<(Pat, Option<Expr>)> {
        match e.ex {
            Ex::Assign(T::Assign, target, value) => {
                // Old pages need `f() = 1` to fail only when it runs, but not in a pattern.
                if let Pat::Member(m) = &*target
                    && let Ex::Chain(_, links) = &bare(m).ex
                    && let Some(LinkKind::Call(_)) = links.last().map(|l| &l.kind)
                {
                    return error("this cannot be assigned to", m.pos);
                }
                Ok((*target, Some(*value)))
            }
            _ => Ok((self.to_target(e, true)?, None)),
        }
    }

    fn check_target_name(&self, a: Atom, pos: u32) -> PResult<()> {
        if self.f.strict && (a == self.n.eval || a == self.n.arguments) {
            return error("eval and arguments cannot be changed here", pos);
        }
        Ok(())
    }

    fn check_cover(&mut self) -> PResult<()> {
        match self.cover {
            Some(pos) => error("unexpected token", pos),
            None => Ok(()),
        }
    }

    // Expressions

    pub fn expression(&mut self) -> PResult<Expr> {
        let e = self.sequence()?;
        self.check_cover()?;
        Ok(e)
    }

    fn sequence(&mut self) -> PResult<Expr> {
        let first = self.assign_cover()?;
        if self.tok.t != T::Comma {
            return Ok(first);
        }
        let pos = first.pos;
        let mut all = vec![first];
        while self.eat(T::Comma)? {
            all.push(self.assign_cover()?);
        }
        Ok(self.e(pos, Ex::Seq(all)))
    }

    /// An expression that cannot become a pattern later.
    fn assign(&mut self) -> PResult<Expr> {
        let outer = self.cover.take();
        let e = self.assign_cover()?;
        self.check_cover()?;
        self.cover = outer;
        Ok(e)
    }

    fn assign_cover(&mut self) -> PResult<Expr> {
        self.deeper()?;
        let pos = self.tok.start;
        let n = self.n;
        if self.tok.t == T::Ident {
            if self.f.is_gen && self.tok.atom == n.kw_yield {
                if self.tok.escaped {
                    return self.unexpected();
                }
                return self.yield_expr();
            }
            // `x => ...` and `async x => ...`
            let next = if self.is_word(n.kw_async) || self.could_be_arrow() {
                Some(self.peek()?)
            } else {
                None
            };
            if let Some(next) = next {
                if next.t == T::Arrow && !next.newline {
                    return self.arrow(pos, false);
                }
                if self.is_word(n.kw_async) && !next.newline && next.t == T::Ident {
                    let s = self.save();
                    self.advance()?;
                    if self.peek()?.t == T::Arrow {
                        return self.arrow(pos, true);
                    }
                    self.restore(s);
                }
                if self.is_word(n.kw_async) && !next.newline && next.t == T::LParen {
                    let s = self.save();
                    self.advance()?;
                    if let Some(e) = self.try_arrow(pos, true)? {
                        return Ok(e);
                    }
                    self.restore(s);
                }
            }
        }
        if self.tok.t == T::LParen
            && let Some(e) = self.try_arrow(pos, false)?
        {
            return Ok(e);
        }
        let before = self.save();
        let is_bracket = self.tok.t == T::LParen;
        let is_async = self.is_word(n.kw_async);
        let outer = self.cover.take();
        let left = self.conditional()?;
        if self.tok.t == T::Arrow && !self.tok.newline {
            // What was read was a list of parameters. Read it again as one.
            let ends_with_bracket =
                self.script.source.get(self.prev_end as usize - 1) == Some(&b')');
            if ends_with_bracket && is_bracket && matches!(left.ex, Ex::Paren(_)) {
                self.restore(before);
                return self.arrow(pos, false);
            }
            if ends_with_bracket && is_async && is_async_call(&left, n.kw_async) {
                self.restore(before);
                self.advance()?;
                if self.tok.newline {
                    return self.unexpected();
                }
                return self.arrow(pos, true);
            }
            return self.unexpected();
        }
        let op = self.tok.t;
        if !is_assign(op) {
            self.cover = outer.or(self.cover);
            return Ok(left);
        }
        let target = self.to_left_side(left, op)?;
        if matches!(target, Pat::Array(..) | Pat::Object(..)) {
            self.cover = None;
        }
        self.check_cover()?;
        self.advance()?;
        let value = self.assign()?;
        self.cover = outer;
        Ok(self.e(pos, Ex::Assign(op, Box::new(target), Box::new(value))))
    }

    /// Looks one character ahead, so that not every name costs a whole token.
    fn could_be_arrow(&self) -> bool {
        let mut i = self.lx.pos;
        while matches!(self.lx.src.get(i), Some(b' ' | b'\t')) {
            i += 1;
        }
        matches!(self.lx.src.get(i), Some(b'=' | b'/'))
    }

    fn yield_expr(&mut self) -> PResult<Expr> {
        let pos = self.tok.start;
        if self.f.in_params {
            return self.fail("yield is not allowed in parameters");
        }
        self.advance()?;
        if self.tok.newline
            || matches!(
                self.tok.t,
                T::RParen
                    | T::RBracket
                    | T::RBrace
                    | T::Comma
                    | T::Semi
                    | T::Colon
                    | T::Eof
                    | T::In
            )
        {
            return Ok(self.e(pos, Ex::Yield(None, false)));
        }
        let all = self.eat(T::Star)?;
        let e = self.assign()?;
        Ok(self.e(pos, Ex::Yield(Some(Box::new(e)), all)))
    }

    fn conditional(&mut self) -> PResult<Expr> {
        let pos = self.tok.start;
        let test = self.binary(1)?;
        if self.tok.t != T::Question {
            return Ok(test);
        }
        self.advance()?;
        let allow_in = std::mem::replace(&mut self.allow_in, true);
        let yes = self.assign()?;
        self.allow_in = allow_in;
        self.expect(T::Colon)?;
        let no = self.assign()?;
        Ok(self.e(pos, Ex::Cond(Box::new(test), Box::new(yes), Box::new(no))))
    }

    fn binary(&mut self, min: u8) -> PResult<Expr> {
        self.deeper()?;
        let pos = self.tok.start;
        let mut left = if self.tok.t == T::Private {
            let name = self.tok.atom;
            self.advance()?;
            if self.tok.t != T::In || !self.allow_in || min > 8 {
                return self.unexpected();
            }
            self.refer(name);
            self.advance()?;
            let right = self.binary(9)?;
            self.e(pos, Ex::PrivateIn(name, Box::new(right)))
        } else {
            self.unary()?
        };
        let mut left_rank = 0;
        loop {
            let op = self.tok.t;
            let rank = binary_rank(op);
            if rank < min || rank == 0 || op == T::In && !self.allow_in {
                return Ok(left);
            }
            if op == T::StarStar {
                if matches!(left.ex, Ex::Unary(..) | Ex::Await(_)) {
                    return self.fail("use brackets around the left side of **");
                }
                self.advance()?;
                let right = self.binary(12)?;
                left = self.e(pos, Ex::Binary(Box::new(left), vec![(op, right)]));
                left_rank = 12;
                continue;
            }
            self.advance()?;
            let right = self.binary(rank + 1)?;
            if rank <= 3 {
                let mixed = |e: &Expr| match &e.ex {
                    Ex::Logical(o, _) => (*o == T::QQ) != (op == T::QQ),
                    _ => false,
                };
                if mixed(&left) || mixed(&right) {
                    return self.fail("use brackets to mix ?? with && or ||");
                }
            }
            match &mut left.ex {
                Ex::Logical(o, all) if left_rank == rank && *o == op => all.push(right),
                Ex::Binary(_, all) if left_rank == rank && rank > 3 => all.push((op, right)),
                _ => {
                    let ex = if rank <= 3 {
                        Ex::Logical(op, vec![left, right])
                    } else {
                        Ex::Binary(Box::new(left), vec![(op, right)])
                    };
                    left = self.e(pos, ex);
                }
            }
            left_rank = rank;
        }
    }

    fn unary(&mut self) -> PResult<Expr> {
        self.deeper()?;
        let pos = self.tok.start;
        let op = self.tok.t;
        match op {
            T::Not | T::Tilde | T::Plus | T::Minus | T::Typeof | T::Void | T::Delete => {
                self.advance()?;
                let e = self.unary()?;
                if op == T::Delete {
                    let inner = bare(&e);
                    if self.f.strict && matches!(inner.ex, Ex::Ident(_)) {
                        return error("a variable cannot be deleted", pos);
                    }
                    if let Ex::Chain(_, links) = &inner.ex
                        && matches!(
                            links.last(),
                            Some(Link {
                                kind: LinkKind::Private(_),
                                ..
                            })
                        )
                    {
                        return error("a private name cannot be deleted", pos);
                    }
                }
                if let (T::Minus, Ex::Num(n)) = (op, &e.ex) {
                    let n = -n;
                    // Keep the form for the check of `**`.
                    if self.tok.t != T::StarStar {
                        return Ok(self.e(pos, Ex::Num(n)));
                    }
                }
                Ok(self.e(pos, Ex::Unary(op, Box::new(e))))
            }
            T::PlusPlus | T::MinusMinus => {
                self.advance()?;
                let e = self.unary()?;
                self.check_update(&e)?;
                let by = if op == T::PlusPlus { 1 } else { -1 };
                Ok(self.e(pos, Ex::Update(true, by, Box::new(e))))
            }
            T::Ident if self.tok.atom == self.n.kw_await && self.f.is_async => {
                if self.tok.escaped {
                    return self.unexpected();
                }
                if self.f.in_params {
                    return self.fail("await is not allowed in parameters");
                }
                self.advance()?;
                if self.f.kind == FnKind::Module
                    && let Some(m) = &mut self.module
                {
                    m.has_await = true;
                }
                let e = self.unary()?;
                Ok(self.e(pos, Ex::Await(Box::new(e))))
            }
            _ => {
                let e = self.left_side()?;
                if matches!(self.tok.t, T::PlusPlus | T::MinusMinus) && !self.tok.newline {
                    self.check_update(&e)?;
                    let by = if self.tok.t == T::PlusPlus { 1 } else { -1 };
                    self.advance()?;
                    return Ok(self.e(pos, Ex::Update(false, by, Box::new(e))));
                }
                Ok(e)
            }
        }
    }

    fn check_update(&self, e: &Expr) -> PResult<()> {
        let inner = bare(e);
        match &inner.ex {
            Ex::Ident(a) => self.check_target_name(*a, inner.pos),
            Ex::Chain(_, links) if links.iter().all(|l| !l.optional) => match links
                .last()
                .map(|l| &l.kind)
            {
                Some(LinkKind::Call(_)) if self.f.strict => error("this cannot be changed", e.pos),
                _ => Ok(()),
            },
            _ => error("this cannot be changed", e.pos),
        }
    }

    fn arguments(&mut self) -> PResult<Vec<Expr>> {
        self.expect(T::LParen)?;
        let allow_in = std::mem::replace(&mut self.allow_in, true);
        let mut out = Vec::new();
        while self.tok.t != T::RParen {
            let pos = self.tok.start;
            if self.eat(T::Ellipsis)? {
                let e = self.assign_cover()?;
                out.push(self.e(pos, Ex::Spread(Box::new(e), false)));
            } else {
                out.push(self.assign_cover()?);
            }
            if self.tok.t != T::RParen {
                self.expect(T::Comma)?;
            }
        }
        self.allow_in = allow_in;
        self.advance()?;
        Ok(out)
    }

    /// Calls, members and templates after a value.
    fn left_side(&mut self) -> PResult<Expr> {
        let base = if self.tok.t == T::New {
            self.new_expr()?
        } else {
            self.primary()?
        };
        self.links(base, true)
    }

    fn links(&mut self, base: Expr, calls: bool) -> PResult<Expr> {
        let start = base.pos;
        let mut base = base;
        let mut links: Vec<Link> = Vec::new();
        let mut optional_seen = false;
        let is_super = matches!(base.ex, Ex::Super);
        loop {
            let pos = self.tok.start;
            let mut optional = false;
            if self.tok.t == T::QDot {
                if !calls {
                    return self.fail("a chain with ?. cannot be used with new");
                }
                if is_super && links.is_empty() {
                    return self.unexpected();
                }
                self.advance()?;
                optional = true;
                optional_seen = true;
                if !matches!(self.tok.t, T::LParen | T::LBracket) {
                    let kind = self.member_name()?;
                    links.push(Link {
                        pos,
                        optional,
                        kind,
                    });
                    self.deeper()?;
                    continue;
                }
            }
            let kind = match self.tok.t {
                T::Dot => {
                    self.advance()?;
                    self.member_name()?
                }
                T::LBracket => {
                    self.advance()?;
                    let allow_in = std::mem::replace(&mut self.allow_in, true);
                    let outer = self.cover.take();
                    let e = self.expression()?;
                    self.cover = outer;
                    self.allow_in = allow_in;
                    self.expect(T::RBracket)?;
                    LinkKind::Index(e)
                }
                T::LParen if calls => {
                    let could_be_async_arrow =
                        links.is_empty() && matches!(base.ex, Ex::Ident(a) if a == self.n.kw_async);
                    let outer = self.cover.take();
                    let args = self.arguments()?;
                    if !could_be_async_arrow || self.tok.t != T::Arrow {
                        self.check_cover()?;
                    }
                    self.cover = outer;
                    if links.is_empty()
                        && !optional
                        && matches!(bare(&base).ex, Ex::Ident(a) if a == self.n.eval)
                    {
                        self.f.has_eval = true;
                        self.use_hidden();
                    }
                    LinkKind::Call(args)
                }
                T::Template => {
                    if optional_seen {
                        return self.fail("a template cannot follow ?.");
                    }
                    let tag = if links.is_empty() {
                        base
                    } else {
                        self.e(start, Ex::Chain(Box::new(base), std::mem::take(&mut links)))
                    };
                    let (parts, values) = self.template(true)?;
                    base = self.e(pos, Ex::Tagged(Box::new(tag), parts, values));
                    continue;
                }
                _ => break,
            };
            if is_super && links.is_empty() && matches!(kind, LinkKind::Private(_)) {
                return error("super has no private names", pos);
            }
            links.push(Link {
                pos,
                optional,
                kind,
            });
            self.deeper()?;
        }
        if links.is_empty() {
            if is_super {
                return self.unexpected();
            }
            return Ok(base);
        }
        // `{a = 1}.b` is no pattern any more.
        if matches!(base.ex, Ex::Object(..) | Ex::Array(..)) && self.cover >= Some(start) {
            self.check_cover()?;
        }
        Ok(self.e(start, Ex::Chain(Box::new(base), links)))
    }

    fn member_name(&mut self) -> PResult<LinkKind> {
        let tok = self.tok;
        let kind = match tok.t {
            T::Private => {
                self.refer(tok.atom);
                LinkKind::Private(tok.atom)
            }
            t if t == T::Ident || is_reserved(t) => LinkKind::Member(tok.atom),
            _ => return self.unexpected(),
        };
        self.advance()?;
        Ok(kind)
    }

    fn new_expr(&mut self) -> PResult<Expr> {
        self.deeper()?;
        let pos = self.tok.start;
        self.expect(T::New)?;
        if self.eat(T::Dot)? {
            if !self.is_word(self.n.target) || self.f.ctx & ctx::NEW_TARGET == 0 {
                return self.unexpected();
            }
            self.advance()?;
            self.refer(self.n.new_target);
            return Ok(self.e(pos, Ex::NewTarget));
        }
        if self.tok.t == T::Import {
            let next = self.peek()?;
            if next.t == T::LParen {
                return self.unexpected();
            }
        }
        let base = if self.tok.t == T::New {
            self.new_expr()?
        } else {
            self.primary()?
        };
        if matches!(base.ex, Ex::Import(..)) {
            return error("import() cannot be used with new", pos);
        }
        let callee = self.links(base, false)?;
        let args = if self.tok.t == T::LParen {
            let outer = self.cover.take();
            let args = self.arguments()?;
            self.check_cover()?;
            self.cover = outer;
            args
        } else {
            Vec::new()
        };
        Ok(self.e(pos, Ex::New(Box::new(callee), args)))
    }

    fn template(&mut self, tagged: bool) -> PResult<(Vec<Part>, Vec<Expr>)> {
        let mut parts = Vec::new();
        let mut values = Vec::new();
        loop {
            let tok = self.tok;
            if tok.atom.is_none() && !tagged {
                return error("wrong escape in a template", tok.start);
            }
            parts.push((tok.atom, tok.raw));
            if tok.tail {
                self.advance()?;
                return Ok((parts, values));
            }
            self.advance()?;
            let allow_in = std::mem::replace(&mut self.allow_in, true);
            let outer = self.cover.take();
            values.push(self.expression()?);
            self.cover = outer;
            self.allow_in = allow_in;
            if self.tok.t != T::RBrace {
                return self.unexpected();
            }
            self.prev_end = self.tok.end;
            self.lx.pos = self.tok.end as usize;
            let mut tok = Token {
                t: T::Template,
                start: self.tok.start,
                newline: false,
                escaped: false,
                ..self.tok
            };
            self.lx.template(&mut tok, self.h, &self.n)?;
            self.tok = tok;
        }
    }

    fn primary(&mut self) -> PResult<Expr> {
        self.deeper()?;
        let tok = self.tok;
        let pos = tok.start;
        let n = self.n;
        let ex = match tok.t {
            T::Num => {
                self.check_octal(&tok)?;
                Ex::Num(tok.num)
            }
            T::BigInt => Ex::BigInt(tok.atom),
            T::Str => {
                self.check_octal(&tok)?;
                Ex::Str(tok.atom)
            }
            T::Null => Ex::Null,
            T::True => Ex::Bool(true),
            T::False => Ex::Bool(false),
            T::This => {
                self.refer(n.this);
                Ex::This
            }
            T::Ident => {
                if self.is_word(n.kw_async) {
                    let next = self.peek()?;
                    if next.t == T::Function && !next.newline {
                        self.advance()?;
                        return self.function_expr(pos, true);
                    }
                }
                self.check_name(&tok)?;
                self.refer(tok.atom);
                Ex::Ident(tok.atom)
            }
            T::Template => {
                let (parts, values) = self.template(false)?;
                let parts: Vec<Atom> = parts.into_iter().map(|p| p.0).collect();
                return Ok(self.e(
                    pos,
                    if values.is_empty() {
                        Ex::Str(parts[0])
                    } else {
                        Ex::Template(parts, values)
                    },
                ));
            }
            T::Function => return self.function_expr(pos, false),
            T::Class => {
                let c = self.class(false, false)?;
                return Ok(self.e(pos, Ex::Class(c)));
            }
            T::LParen => return self.bracketed(),
            T::LBracket => return self.array(),
            T::LBrace => return self.object(),
            T::Slash | T::SlashEq => {
                self.lx.pos = pos as usize + 1;
                let (source, flags) = self.lx.regexp(self.h)?;
                self.tok.end = self.lx.pos as u32;
                if let Err(e) =
                    crate::regexp::compile(self.h.text(source), self.h.text(flags), self.stack)
                {
                    return error(e, pos);
                }
                Ex::Regexp(source, flags)
            }
            T::Super => {
                self.advance()?;
                let c = self.f.ctx;
                let is_static = c & ctx::STATIC != 0;
                match self.tok.t {
                    T::LParen if c & ctx::SUPER_CALL != 0 => {
                        for a in [n.this, n.new_target, n.static_home, n.fields] {
                            self.refer(a);
                        }
                    }
                    T::Dot | T::LBracket if c & ctx::SUPER_PROP != 0 => {
                        self.refer(n.this);
                        self.refer(if is_static { n.static_home } else { n.home });
                    }
                    _ => return error("super is not allowed here", pos),
                }
                return Ok(self.e(pos, Ex::Super));
            }
            T::Import => {
                self.advance()?;
                if self.eat(T::Dot)? {
                    if self.is_word(n.meta) && self.script.is_module {
                        self.advance()?;
                        return Ok(self.e(pos, Ex::ImportMeta));
                    }
                    return self.unexpected();
                }
                self.expect(T::LParen)?;
                let allow_in = std::mem::replace(&mut self.allow_in, true);
                let what = self.assign()?;
                let mut options = None;
                if self.eat(T::Comma)? && self.tok.t != T::RParen {
                    options = Some(Box::new(self.assign()?));
                    self.eat(T::Comma)?;
                }
                self.allow_in = allow_in;
                self.expect(T::RParen)?;
                return Ok(self.e(pos, Ex::Import(Box::new(what), options)));
            }
            _ => return self.unexpected(),
        };
        self.advance()?;
        Ok(self.e(pos, ex))
    }

    /// `( ... )`: a value in brackets, or what will turn out to be parameters.
    fn bracketed(&mut self) -> PResult<Expr> {
        let pos = self.tok.start;
        self.advance()?;
        let allow_in = std::mem::replace(&mut self.allow_in, true);
        let mut all = Vec::new();
        let mut params_only = false;
        while self.tok.t != T::RParen {
            let at = self.tok.start;
            if self.eat(T::Ellipsis)? {
                // Only possible in parameters, which are read again.
                let e = if matches!(self.tok.t, T::LBracket | T::LBrace) {
                    self.primary()?
                } else {
                    self.left_side()?
                };
                all.push(self.e(at, Ex::Spread(Box::new(e), false)));
                params_only = true;
                break;
            }
            all.push(self.assign_cover()?);
            if self.tok.t != T::RParen {
                self.expect(T::Comma)?;
                params_only = self.tok.t == T::RParen;
            }
        }
        params_only |= all.is_empty();
        self.allow_in = allow_in;
        self.expect(T::RParen)?;
        if params_only && self.tok.t != T::Arrow {
            return self.unexpected();
        }
        if self.tok.t != T::Arrow {
            // A pattern cannot be in brackets.
            self.check_cover()?;
        }
        let inner = if all.len() == 1 {
            all.remove(0)
        } else {
            Expr {
                pos,
                ex: Ex::Seq(all),
            }
        };
        Ok(self.e(pos, Ex::Paren(Box::new(inner))))
    }

    fn array(&mut self) -> PResult<Expr> {
        let pos = self.tok.start;
        self.advance()?;
        let allow_in = std::mem::replace(&mut self.allow_in, true);
        let mut items = Vec::new();
        while self.tok.t != T::RBracket {
            let at = self.tok.start;
            if self.eat(T::Comma)? {
                items.push(None);
                self.deeper()?;
                continue;
            }
            if self.eat(T::Ellipsis)? {
                let e = self.assign_cover()?;
                let comma = self.tok.t == T::Comma;
                items.push(Some(self.e(at, Ex::Spread(Box::new(e), comma))));
            } else {
                items.push(Some(self.assign_cover()?));
            }
            if self.tok.t != T::RBracket {
                self.expect(T::Comma)?;
            }
        }
        self.allow_in = allow_in;
        self.advance()?;
        Ok(self.e(pos, Ex::Array(items)))
    }

    fn object(&mut self) -> PResult<Expr> {
        let pos = self.tok.start;
        let n = self.n;
        self.advance()?;
        let allow_in = std::mem::replace(&mut self.allow_in, true);
        let mut props = Vec::new();
        let mut scope = NO_SCOPE;
        let mut has_proto = false;
        while self.tok.t != T::RBrace {
            self.deeper()?;
            let tok = self.tok;
            if self.eat(T::Ellipsis)? {
                let e = self.assign_cover()?;
                props.push(Prop::Spread(e, self.tok.t == T::Comma));
                if self.tok.t != T::RBrace {
                    self.expect(T::Comma)?;
                }
                continue;
            }
            let start = tok.start;
            let mut kind = FnKind::Method;
            let (mut is_async, mut is_gen) = (false, false);
            if tok.t == T::Ident && !tok.escaped && [n.get, n.set, n.kw_async].contains(&tok.atom) {
                let next = self.peek()?;
                let is_name = matches!(
                    next.t,
                    T::LParen | T::Comma | T::Colon | T::RBrace | T::Assign | T::Eof
                );
                if !is_name
                    && !(tok.atom == n.kw_async && next.newline)
                    && !(tok.atom != n.kw_async && next.t == T::Star)
                {
                    self.advance()?;
                    match tok.atom {
                        a if a == n.get => kind = FnKind::Getter,
                        a if a == n.set => kind = FnKind::Setter,
                        _ => is_async = true,
                    }
                }
            }
            if kind == FnKind::Method && self.eat(T::Star)? {
                is_gen = true;
            }
            let name_tok = self.tok;
            let name = self.prop_name()?;
            if self.tok.t == T::LParen {
                if scope == NO_SCOPE {
                    scope = self.f.push_scope(ScopeKind::Class);
                    self.declare(n.home, DeclKind::Hidden, pos)?;
                }
                let info = self.function(
                    start,
                    StrId::NONE,
                    kind,
                    is_async,
                    is_gen,
                    ctx::SUPER_PROP | ctx::NEW_TARGET,
                )?;
                props.push(match kind {
                    FnKind::Getter => Prop::Get(name, info),
                    FnKind::Setter => Prop::Set(name, info),
                    _ => Prop::Method(name, info),
                });
            } else if is_async || is_gen || kind != FnKind::Method {
                return self.unexpected();
            } else if self.eat(T::Colon)? {
                let e = self.assign_cover()?;
                let is_proto = !matches!(name, PropName::Computed(_)) && name_tok.atom == n.proto;
                if is_proto {
                    if has_proto {
                        self.cover = self.cover.or(Some(name_tok.start));
                    }
                    has_proto = true;
                    props.push(Prop::Proto(e));
                } else {
                    props.push(Prop::Value(name, e));
                }
            } else {
                if name_tok.t != T::Ident {
                    return if self.tok.t == T::Eof || matches!(name_tok.t, T::Str | T::Num) {
                        self.unexpected()
                    } else {
                        error("a reserved word cannot be a name", name_tok.start)
                    };
                }
                self.check_name(&name_tok)?;
                self.refer(name_tok.atom);
                let at = name_tok.start;
                if self.tok.t == T::Assign {
                    self.cover = self.cover.or(Some(self.tok.start));
                    self.advance()?;
                    let d = self.assign()?;
                    props.push(Prop::Short(
                        name_tok.atom,
                        Expr {
                            pos: at,
                            ex: Ex::CoverInit(Box::new(d)),
                        },
                    ));
                } else {
                    props.push(Prop::Short(
                        name_tok.atom,
                        Expr {
                            pos: at,
                            ex: Ex::Ident(name_tok.atom),
                        },
                    ));
                }
            }
            if self.tok.t != T::RBrace {
                self.expect(T::Comma)?;
            }
        }
        if scope != NO_SCOPE {
            self.f.pop_scope();
        }
        self.allow_in = allow_in;
        self.advance()?;
        Ok(self.e(pos, Ex::Object(props, scope)))
    }

    // Statements

    fn is_let_decl(&mut self) -> PResult<bool> {
        if !self.is_word(self.n.kw_let) {
            return Ok(false);
        }
        let next = self.peek()?;
        Ok(match next.t {
            T::LBracket | T::LBrace | T::Ident | T::EscapedKeyword => true,
            // Only as a clear error: `let let` or `let yield`.
            t => is_reserved(t) && !matches!(t, T::In | T::Instanceof),
        })
    }

    /// A statement or a declaration.
    fn statement_item(&mut self) -> PResult<Stmt> {
        let pos = self.tok.start;
        let t = self.tok.t;
        match t {
            T::Const => self.lexical(DeclKind::Const),
            T::Class => {
                let c = self.class(true, true)?;
                let (name, end, cur) = (c.name, self.prev_end, self.f.cur);
                let scope = self.f.scope(cur);
                if let Some(i) = scope.find(name) {
                    scope.decls[i].pos = end;
                }
                Ok(Stmt {
                    pos,
                    st: St::Class(c),
                })
            }
            T::Function => self.function_decl(false),
            T::Ident if self.is_let_decl()? => self.lexical(DeclKind::Let),
            T::Ident if self.is_async_function()? => self.function_decl(false),
            _ => self.statement(),
        }
    }

    fn is_async_function(&mut self) -> PResult<bool> {
        if !self.is_word(self.n.kw_async) {
            return Ok(false);
        }
        let next = self.peek()?;
        Ok(next.t == T::Function && !next.newline)
    }

    fn lexical(&mut self, kind: DeclKind) -> PResult<Stmt> {
        let pos = self.tok.start;
        self.advance()?;
        let list = self.declarations(kind, false)?;
        self.semicolon()?;
        Ok(Stmt {
            pos,
            st: St::Var(kind, list),
        })
    }

    fn declarations(&mut self, kind: DeclKind, in_for: bool) -> PResult<Vec<(Pat, Option<Expr>)>> {
        let mut out = Vec::new();
        loop {
            let pos = self.tok.start;
            let pat = self.binding(kind, &mut None)?;
            let init = if self.eat(T::Assign)? {
                Some(self.assign()?)
            } else {
                None
            };
            if init.is_none() {
                let ends =
                    in_for && (self.tok.t == T::In || self.is_word(self.n.kw_of)) && out.is_empty();
                if !ends && (kind == DeclKind::Const || !matches!(pat, Pat::Ident(..))) {
                    return error("a value is missing in the declaration", pos);
                }
            }
            if kind.lexical() {
                self.ready(&pat);
            }
            out.push((pat, init));
            self.deeper()?;
            if !self.eat(T::Comma)? {
                return Ok(out);
            }
        }
    }

    fn block(&mut self) -> PResult<Block> {
        let scope = self.f.push_scope(ScopeKind::Block);
        let body = self.block_body()?;
        self.f.pop_scope();
        Ok(Block { scope, body })
    }

    fn block_body(&mut self) -> PResult<Vec<Stmt>> {
        self.expect(T::LBrace)?;
        let mut body = Vec::new();
        while self.tok.t != T::RBrace {
            body.push(self.statement_item()?);
        }
        self.advance()?;
        Ok(body)
    }

    fn condition(&mut self) -> PResult<Expr> {
        self.expect(T::LParen)?;
        let e = self.expression()?;
        self.expect(T::RParen)?;
        Ok(e)
    }

    /// The statement that belongs to `if`, a loop or a label. Declarations are not allowed.
    fn sub_statement(&mut self) -> PResult<Box<Stmt>> {
        if matches!(self.tok.t, T::Class | T::Const | T::Function) || self.is_async_function()? {
            return self.unexpected();
        }
        if self.is_word(self.n.kw_let) {
            let next = self.peek()?;
            if next.t == T::LBracket || !next.newline && matches!(next.t, T::Ident | T::LBrace) {
                return self.unexpected();
            }
        }
        if self.tok.t == T::Ident && self.peek()?.t == T::Colon {
            self.deeper()?;
            return Ok(Box::new(self.labeled(true)?));
        }
        Ok(Box::new(self.statement()?))
    }

    fn loop_body(&mut self) -> PResult<Box<Stmt>> {
        self.f.loops += 1;
        self.f.breakable += 1;
        let body = self.sub_statement();
        self.f.loops -= 1;
        self.f.breakable -= 1;
        body
    }

    /// The body of `if`. Old code may have a function there.
    fn if_body(&mut self) -> PResult<Box<Stmt>> {
        if self.tok.t == T::Function && !self.f.strict {
            let pos = self.tok.start;
            let scope = self.f.push_scope(ScopeKind::Block);
            if self.peek()?.t == T::Star {
                return self.unexpected();
            }
            let s = self.function_decl(false)?;
            self.f.pop_scope();
            return Ok(Box::new(Stmt {
                pos,
                st: St::Block(Block {
                    scope,
                    body: vec![s],
                }),
            }));
        }
        self.sub_statement()
    }

    fn statement(&mut self) -> PResult<Stmt> {
        self.deeper()?;
        let pos = self.tok.start;
        let t = self.tok.t;
        let st = match t {
            T::LBrace => St::Block(self.block()?),
            T::Semi => {
                self.advance()?;
                St::Empty
            }
            T::Var => {
                self.advance()?;
                let list = self.declarations(DeclKind::Var, false)?;
                self.semicolon()?;
                St::Var(DeclKind::Var, list)
            }
            T::If => {
                self.advance()?;
                let test = self.condition()?;
                let yes = self.if_body()?;
                let no = if self.eat(T::Else)? {
                    Some(self.if_body()?)
                } else {
                    None
                };
                St::If(test, yes, no)
            }
            T::For => self.for_statement()?,
            T::While => {
                self.advance()?;
                let test = self.condition()?;
                St::While(test, self.loop_body()?)
            }
            T::Do => {
                self.advance()?;
                let body = self.loop_body()?;
                self.expect(T::While)?;
                let test = self.condition()?;
                self.eat(T::Semi)?;
                St::DoWhile(body, test)
            }
            T::Continue | T::Break => {
                let is_break = self.tok.t == T::Break;
                self.advance()?;
                let mut label = StrId::NONE;
                if self.tok.t == T::Ident && !self.tok.newline {
                    let tok = self.tok;
                    self.check_label(&tok)?;
                    label = tok.atom;
                    match self.f.labels.iter().rev().find(|l| l.0 == label) {
                        Some((_, is_loop)) if is_break || *is_loop => {}
                        _ => return self.fail("this label does not exist here"),
                    }
                    self.advance()?;
                } else if is_break && self.f.breakable == 0 || !is_break && self.f.loops == 0 {
                    return error("there is no loop around this", pos);
                }
                self.semicolon()?;
                if is_break {
                    St::Break(label)
                } else {
                    St::Continue(label)
                }
            }
            T::Return => {
                if matches!(
                    self.f.kind,
                    FnKind::Script | FnKind::Module | FnKind::Eval | FnKind::StaticBlock
                ) {
                    return self.fail("return is allowed only in functions");
                }
                self.advance()?;
                let ends = self.tok.newline || matches!(self.tok.t, T::Semi | T::RBrace | T::Eof);
                let value = if ends { None } else { Some(self.expression()?) };
                self.semicolon()?;
                St::Return(value)
            }
            T::With => {
                if self.f.strict {
                    return self.fail("with is not allowed here");
                }
                self.advance()?;
                let object = self.condition()?;
                let scope = self.f.push_scope(ScopeKind::With);
                let body = self.sub_statement()?;
                self.f.pop_scope();
                St::With(scope, object, body)
            }
            T::Switch => self.switch()?,
            T::Throw => {
                self.advance()?;
                if self.tok.newline {
                    return self.fail("the value to throw is missing");
                }
                let e = self.expression()?;
                self.semicolon()?;
                St::Throw(e)
            }
            T::Try => self.try_statement()?,
            T::Debugger => {
                self.advance()?;
                self.semicolon()?;
                St::Empty
            }
            T::Function | T::Class => return self.unexpected(),
            T::Import if self.peek()?.t != T::LParen && self.peek()?.t != T::Dot => {
                return self.fail("import is allowed only at the top of a module");
            }
            T::Ident => {
                if self.is_async_function()? {
                    return self.unexpected();
                }
                if self.is_word(self.n.kw_let) && self.peek()?.t == T::LBracket {
                    return self.unexpected();
                }
                if self.peek()?.t == T::Colon {
                    return self.labeled(false);
                }
                let e = self.expression()?;
                self.semicolon()?;
                St::Expr(e)
            }
            _ => {
                let e = self.expression()?;
                self.semicolon()?;
                St::Expr(e)
            }
        };
        Ok(Stmt { pos, st })
    }

    /// `inside` means that it belongs to another statement and cannot be a function.
    fn labeled(&mut self, inside: bool) -> PResult<Stmt> {
        let pos = self.tok.start;
        let mut names = Vec::new();
        while self.tok.t == T::Ident && self.peek()?.t == T::Colon {
            let tok = self.tok;
            self.check_label(&tok)?;
            if names.contains(&tok.atom) || self.f.labels.iter().any(|l| l.0 == tok.atom) {
                return error("this label is already used", tok.start);
            }
            names.push(tok.atom);
            self.advance()?;
            self.advance()?;
        }
        let is_loop = matches!(self.tok.t, T::For | T::While | T::Do);
        let before = self.f.labels.len();
        self.f.labels.extend(names.iter().map(|&n| (n, is_loop)));
        let body = if self.tok.t == T::Function && !self.f.strict {
            if inside || self.peek()?.t == T::Star {
                return self.unexpected();
            }
            Box::new(self.function_decl(false)?)
        } else {
            self.sub_statement()?
        };
        self.f.labels.truncate(before);
        Ok(Stmt {
            pos,
            st: St::Labeled(names, body),
        })
    }

    fn for_statement(&mut self) -> PResult<St> {
        let n = self.n;
        self.advance()?;
        let mut is_await = false;
        if self.is_word(n.kw_await) && self.f.is_async {
            if self.f.kind == FnKind::Module
                && let Some(m) = &mut self.module
            {
                m.has_await = true;
            }
            self.advance()?;
            is_await = true;
        }
        self.expect(T::LParen)?;
        let pos = self.tok.start;
        let scope = self.f.push_scope(ScopeKind::For);
        let mut init = None;
        let mut target = None;
        let kind = match self.tok.t {
            T::Var => Some(DeclKind::Var),
            T::Const => Some(DeclKind::Const),
            T::Ident if self.is_word(n.kw_let) => {
                let next = self.peek()?;
                // `let` can also be a name here.
                let decl = self.is_let_decl()?
                    && !(next.t == T::Ident && next.atom == n.kw_of && self.let_of()?);
                if decl { Some(DeclKind::Let) } else { None }
            }
            _ => None,
        };
        self.allow_in = false;
        if self.tok.t == T::Semi {
        } else if let Some(kind) = kind {
            self.advance()?;
            let mut list = self.declarations(kind, true)?;
            if list.len() == 1 && (self.tok.t == T::In || self.is_word(n.kw_of)) {
                let (pat, value) = list.remove(0);
                if value.is_some()
                    && (self.tok.t != T::In
                        || self.f.strict
                        || kind != DeclKind::Var
                        || !matches!(pat, Pat::Ident(..)))
                {
                    return error("no value is allowed here", pos);
                }
                target = Some(ForTarget::Declare(kind, pat, value));
            } else {
                init = Some(Box::new(Stmt {
                    pos,
                    st: St::Var(kind, list),
                }));
            }
        } else {
            let starts_with_let = self.is_word(n.kw_let);
            let starts_with_async = self.is_word(n.kw_async);
            let outer = self.cover.take();
            let e = self.sequence()?;
            let is_of = self.is_word(n.kw_of);
            if is_of
                && (starts_with_let
                    || starts_with_async && !is_await && matches!(e.ex, Ex::Ident(_)))
            {
                return self.unexpected();
            }
            if is_of || self.tok.t == T::In {
                let pat = self.to_left_side(e, T::Assign)?;
                if matches!(pat, Pat::Array(..) | Pat::Object(..)) {
                    self.cover = None;
                }
                self.check_cover()?;
                target = Some(ForTarget::Assign(pat));
            } else {
                self.check_cover()?;
                init = Some(Box::new(Stmt {
                    pos,
                    st: St::Expr(e),
                }));
            }
            self.cover = outer;
        }
        self.allow_in = true;
        let st = if let Some(target) = target {
            self.f.busy = true;
            let of = self.tok.t != T::In;
            if is_await && !of {
                return self.unexpected();
            }
            self.advance()?;
            let value = if of {
                self.assign()?
            } else {
                self.expression()?
            };
            // The names exist while the value is worked out, but are not ready.
            if let ForTarget::Declare(DeclKind::Let | DeclKind::Const, pat, _) = &target {
                self.ready(pat);
            }
            self.expect(T::RParen)?;
            let body = self.loop_body()?;
            St::ForEach {
                scope,
                target,
                of,
                is_await,
                value,
                body,
            }
        } else {
            if is_await {
                return self.unexpected();
            }
            self.expect(T::Semi)?;
            let test = if self.tok.t == T::Semi {
                None
            } else {
                Some(self.expression()?)
            };
            self.expect(T::Semi)?;
            let update = if self.tok.t == T::RParen {
                None
            } else {
                Some(self.expression()?)
            };
            self.expect(T::RParen)?;
            let body = self.loop_body()?;
            St::For {
                scope,
                init,
                test,
                update,
                body,
            }
        };
        self.f.pop_scope();
        Ok(st)
    }

    /// After `for (let of`: is `of` the name of a variable?
    fn let_of(&mut self) -> PResult<bool> {
        let s = self.save();
        self.advance()?;
        let next = self.peek()?;
        self.restore(s);
        Ok(!matches!(next.t, T::Assign | T::Semi | T::Comma | T::In)
            && !(next.t == T::Ident && next.atom == self.n.kw_of))
    }

    fn switch(&mut self) -> PResult<St> {
        self.advance()?;
        let value = self.condition()?;
        self.expect(T::LBrace)?;
        let scope = self.f.push_scope(ScopeKind::Switch);
        self.f.breakable += 1;
        let mut cases = Vec::new();
        let mut has_default = false;
        while self.tok.t != T::RBrace {
            let test = if self.eat(T::Default)? {
                if has_default {
                    return self.fail("a switch has only one default");
                }
                has_default = true;
                None
            } else {
                self.expect(T::Case)?;
                Some(self.expression()?)
            };
            self.expect(T::Colon)?;
            let mut body = Vec::new();
            while !matches!(self.tok.t, T::Case | T::Default | T::RBrace) {
                body.push(self.statement_item()?);
            }
            cases.push((test, body));
        }
        self.f.breakable -= 1;
        self.f.pop_scope();
        self.advance()?;
        Ok(St::Switch(scope, value, cases))
    }

    fn try_statement(&mut self) -> PResult<St> {
        self.f.busy = true;
        self.advance()?;
        let block = self.block()?;
        let mut param = None;
        let mut handler = None;
        let mut param_scope = NO_SCOPE;
        if self.eat(T::Catch)? {
            param_scope = self.f.push_scope(ScopeKind::Catch);
            if self.eat(T::LParen)? {
                let simple = !matches!(self.tok.t, T::LBrace | T::LBracket);
                let kind = if simple {
                    DeclKind::CatchParam
                } else {
                    DeclKind::Let
                };
                let pat = self.binding(kind, &mut None)?;
                self.ready(&pat);
                param = Some(pat);
                self.expect(T::RParen)?;
            }
            handler = Some(self.block()?);
            self.f.pop_scope();
        }
        let finally = if self.eat(T::Finally)? {
            Some(self.block()?)
        } else {
            None
        };
        if handler.is_none() && finally.is_none() {
            return self.unexpected();
        }
        Ok(St::Try {
            block,
            param,
            param_scope,
            handler,
            finally,
        })
    }

    // Modules

    fn module_item(&mut self) -> PResult<Stmt> {
        let pos = self.tok.start;
        match self.tok.t {
            T::Import => {
                let next = self.peek()?;
                if matches!(next.t, T::LParen | T::Dot) {
                    return self.statement_item();
                }
                self.import_decl()?;
                Ok(Stmt { pos, st: St::Empty })
            }
            T::Export => self.export_decl(),
            _ => self.statement_item(),
        }
    }

    fn m(&mut self) -> &mut ModuleAst {
        self.module.get_or_insert_default()
    }

    /// `from "x" with {...}`: the place of the request in the list.
    fn from_clause(&mut self) -> PResult<u32> {
        if !self.is_word(self.n.from) {
            return self.unexpected();
        }
        self.advance()?;
        self.request()
    }

    fn request(&mut self) -> PResult<u32> {
        if self.tok.t != T::Str {
            return self.unexpected();
        }
        let name = self.tok.atom;
        self.advance()?;
        let mut kind = StrId::NONE;
        if self.eat(T::With)? {
            self.expect(T::LBrace)?;
            let mut seen = Vec::new();
            while self.tok.t != T::RBrace {
                let key = self.tok.atom;
                if !(self.tok.t == T::Str || self.tok.t == T::Ident || is_reserved(self.tok.t)) {
                    return self.unexpected();
                }
                if seen.contains(&key) {
                    return self.fail("this attribute is already there");
                }
                seen.push(key);
                self.advance()?;
                self.expect(T::Colon)?;
                if self.tok.t != T::Str {
                    return self.unexpected();
                }
                if self.h.text(key).is("type") {
                    kind = self.tok.atom;
                } else {
                    return self.fail("unknown import attribute");
                }
                self.advance()?;
                if self.tok.t != T::RBrace {
                    self.expect(T::Comma)?;
                }
            }
            self.advance()?;
        }
        let m = self.m();
        let found =
            (0..m.requests.len()).find(|&i| m.requests[i] == name && m.attributes[i] == kind);
        Ok(found.unwrap_or_else(|| {
            m.requests.push(name);
            m.attributes.push(kind);
            m.requests.len() - 1
        }) as u32)
    }

    fn import_name(&mut self, request: u32, name: Option<Atom>) -> PResult<()> {
        let pos = self.tok.start;
        let local = self.binding_name()?;
        self.declare(local, DeclKind::Import, pos)?;
        self.m().imports.push(Import {
            request,
            name,
            local,
        });
        Ok(())
    }

    fn import_decl(&mut self) -> PResult<()> {
        self.advance()?;
        if self.tok.t == T::Str {
            self.request()?;
            return self.semicolon();
        }
        // The names come before the module, whose number is filled in afterwards.
        let first = self.m().imports.len();
        let mut more = true;
        if self.tok.t == T::Ident {
            let default = self.n.default;
            self.import_name(0, Some(default))?;
            more = self.eat(T::Comma)?;
        }
        if more {
            if self.eat(T::Star)? {
                if !self.is_word(self.n.kw_as) {
                    return self.unexpected();
                }
                self.advance()?;
                self.import_name(0, None)?;
            } else {
                self.expect(T::LBrace)?;
                while self.tok.t != T::RBrace {
                    let tok = self.tok;
                    let name = self.export_name()?;
                    if self.is_word(self.n.kw_as) {
                        self.advance()?;
                        self.import_name(0, Some(name))?;
                    } else {
                        if tok.t != T::Ident {
                            return error("this needs a name after 'as'", tok.start);
                        }
                        self.check_binding(&tok)?;
                        self.declare(name, DeclKind::Import, tok.start)?;
                        self.m().imports.push(Import {
                            request: 0,
                            name: Some(name),
                            local: name,
                        });
                    }
                    if self.tok.t != T::RBrace {
                        self.expect(T::Comma)?;
                    }
                }
                self.advance()?;
            }
        }
        let request = self.from_clause()?;
        self.m().imports[first..]
            .iter_mut()
            .for_each(|i| i.request = request);
        self.semicolon()
    }

    /// A name in `import {}` or `export {}`: any word, or a string without lone halves.
    fn export_name(&mut self) -> PResult<Atom> {
        let tok = self.tok;
        match tok.t {
            T::Str => {
                let text = self.h.text(tok.atom);
                let mut i = 0;
                while i < text.len() {
                    let (c, n) = text.code_point(i);
                    if (0xD800..0xE000).contains(&c) {
                        return self.fail("wrong characters in the name");
                    }
                    i += n;
                }
            }
            t if t == T::Ident || is_reserved(t) => {}
            _ => return self.unexpected(),
        }
        self.advance()?;
        Ok(tok.atom)
    }

    fn add_export(&mut self, local: Atom, name: Atom, pos: u32) -> PResult<()> {
        self.new_export(name, pos)?;
        self.exported.push((local, pos));
        self.m().exports.push((local, name));
        Ok(())
    }

    fn new_export(&mut self, name: Atom, pos: u32) -> PResult<()> {
        let m = self.m();
        let used = m.exports.iter().any(|e| e.1 == name)
            || m.reexports.iter().any(|r| match r {
                Reexport::Name(_, _, a) | Reexport::Namespace(_, a) => *a == name,
                Reexport::All(_) => false,
            });
        if used {
            return error("this name is already exported", pos);
        }
        Ok(())
    }

    fn export_decl(&mut self) -> PResult<Stmt> {
        let pos = self.tok.start;
        let n = self.n;
        self.advance()?;
        match self.tok.t {
            T::Star => {
                self.advance()?;
                if self.is_word(n.kw_as) {
                    self.advance()?;
                    let at = self.tok.start;
                    let name = self.export_name()?;
                    self.new_export(name, at)?;
                    let r = self.from_clause()?;
                    self.m().reexports.push(Reexport::Namespace(r, name));
                } else {
                    let r = self.from_clause()?;
                    self.m().reexports.push(Reexport::All(r));
                }
                self.semicolon()?;
                Ok(Stmt { pos, st: St::Empty })
            }
            T::LBrace => {
                self.advance()?;
                let mut names = Vec::new();
                while self.tok.t != T::RBrace {
                    let tok = self.tok;
                    let local = self.export_name()?;
                    let mut out = local;
                    if self.is_word(n.kw_as) {
                        self.advance()?;
                        out = self.export_name()?;
                    }
                    names.push((tok, local, out));
                    if self.tok.t != T::RBrace {
                        self.expect(T::Comma)?;
                    }
                }
                self.advance()?;
                if self.is_word(n.from) {
                    let r = self.from_clause()?;
                    for (tok, local, out) in names {
                        self.new_export(out, tok.start)?;
                        self.m().reexports.push(Reexport::Name(r, local, out));
                    }
                } else {
                    for (tok, local, out) in names {
                        self.check_name(&tok)?;
                        self.add_export(local, out, tok.start)?;
                    }
                }
                self.semicolon()?;
                Ok(Stmt { pos, st: St::Empty })
            }
            T::Default => {
                self.advance()?;
                let at = self.tok.start;
                if self.tok.t == T::Function || self.is_async_function()? {
                    let before = self.f.scopes[0].decls.len();
                    let s = self.function_decl(true)?;
                    let name = self.f.scopes[0]
                        .decls
                        .get(before)
                        .map_or(n.default_export, |d| d.name);
                    self.add_export(name, n.default, at)?;
                    return Ok(s);
                }
                if self.tok.t == T::Class {
                    let c = self.class(false, true)?;
                    let name = if c.name.is_none() {
                        n.default_export
                    } else {
                        c.name
                    };
                    if c.name.is_none() {
                        c.ctor.name.set(n.default);
                    }
                    let end = self.prev_end;
                    if let Some(i) = self.f.scopes[0].find(name) {
                        self.f.scopes[0].decls[i].pos = end;
                    }
                    self.add_export(name, n.default, at)?;
                    return Ok(Stmt {
                        pos,
                        st: St::Class(c),
                    });
                }
                let e = self.assign()?;
                self.semicolon()?;
                self.declare(n.default_export, DeclKind::Let, at)?;
                self.add_export(n.default_export, n.default, at)?;
                Ok(Stmt {
                    pos,
                    st: St::ExportDefault(e),
                })
            }
            _ => {
                let before = self.f.scopes[0].decls.len();
                let t = self.tok.t;
                let s = match t {
                    T::Var => self.statement()?,
                    T::Const | T::Class | T::Function => self.statement_item()?,
                    T::Ident if self.is_let_decl()? || self.is_async_function()? => {
                        self.statement_item()?
                    }
                    _ => return self.unexpected(),
                };
                let mut names: Vec<Atom> = self.f.scopes[0].decls[before..]
                    .iter()
                    .map(|d| d.name)
                    .collect();
                if let St::Var(DeclKind::Var, list) = &s.st {
                    // A variable may have been declared before.
                    names.clear();
                    list.iter().for_each(|(p, _)| pattern_names(p, &mut names));
                }
                for name in names {
                    self.add_export(name, name, pos)?;
                }
                Ok(s)
            }
        }
    }
}

fn is_async_call(e: &Expr, name: Atom) -> bool {
    match &e.ex {
        Ex::Chain(base, links) => {
            matches!(base.ex, Ex::Ident(a) if a == name)
                && links.len() == 1
                && !links[0].optional
                && matches!(links[0].kind, LinkKind::Call(_))
        }
        _ => false,
    }
}

pub(crate) fn pattern_names(p: &Pat, out: &mut Vec<Atom>) {
    match p {
        Pat::Ident(a, _) => out.push(*a),
        Pat::Member(_) => {}
        Pat::Array(items, rest, _) => {
            items
                .iter()
                .flatten()
                .for_each(|i| pattern_names(&i.0, out));
            rest.iter().for_each(|r| pattern_names(r, out));
        }
        Pat::Object(items, rest, _) => {
            items.iter().for_each(|i| pattern_names(&i.1, out));
            rest.iter().for_each(|r| pattern_names(r, out));
        }
    }
}
