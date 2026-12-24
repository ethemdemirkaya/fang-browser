//! The syntax tree of one function. Functions inside it are only noted, not kept: their
//! code is made when they are called for the first time.

use std::rc::Rc;

use crate::code::FuncInfo;
use crate::lexer::T;
use crate::object::FastMap;
use crate::value::StrId;

pub(crate) type Atom = StrId;

pub(crate) struct Expr {
    pub pos: u32,
    pub ex: Ex,
}

pub(crate) enum Ex {
    Num(f64),
    BigInt(Atom),
    Str(Atom),
    Template(Vec<Atom>, Vec<Expr>),
    /// The parts with escapes replaced (or nothing), as written, and the values.
    Tagged(Box<Expr>, Vec<(Atom, Atom)>, Vec<Expr>),
    Regexp(Atom, Atom),
    Ident(Atom),
    This,
    NewTarget,
    ImportMeta,
    /// `import(a, b)`. The flag says that it is `import.defer` or `import.source`.
    Import(Box<Expr>, Option<Box<Expr>>),
    Null,
    Bool(bool),
    Array(Vec<Option<Expr>>),
    /// The scope holds what methods need for `super`, if there are methods.
    Object(Vec<Prop>, u32),
    Func(Rc<FuncInfo>),
    Class(Box<Class>),
    Unary(T, Box<Expr>),
    /// Prefix, by how much.
    Update(bool, i32, Box<Expr>),
    /// `a + b - c`: operators of the same rank, from left to right.
    Binary(Box<Expr>, Vec<(T, Expr)>),
    /// `a && b && c`, always the same operator.
    Logical(T, Vec<Expr>),
    PrivateIn(Atom, Box<Expr>),
    Assign(T, Box<Pat>, Box<Expr>),
    Cond(Box<Expr>, Box<Expr>, Box<Expr>),
    /// `a.b(c)[d]`: a value and what is done with it, one after the other.
    Chain(Box<Expr>, Vec<Link>),
    New(Box<Expr>, Vec<Expr>),
    /// Only as the start of a chain, followed by a member or a call.
    Super,
    Seq(Vec<Expr>),
    /// The flag says that a comma follows, which a pattern does not allow.
    Spread(Box<Expr>, bool),
    Yield(Option<Box<Expr>>, bool),
    Await(Box<Expr>),
    Paren(Box<Expr>),
    /// `{a = 1}`, which is only good as a pattern.
    CoverInit(Box<Expr>),
}

pub(crate) struct Link {
    pub pos: u32,
    /// After `?.`: the rest of the chain is skipped if there is nothing before it.
    pub optional: bool,
    pub kind: LinkKind,
}

pub(crate) enum LinkKind {
    Member(Atom),
    Private(Atom),
    Index(Expr),
    Call(Vec<Expr>),
}

pub(crate) enum PropName {
    Name(Atom),
    Private(Atom),
    Computed(Expr),
}

pub(crate) enum Prop {
    Value(PropName, Expr),
    /// `{a}`
    Short(Atom, Expr),
    Method(PropName, Rc<FuncInfo>),
    Get(PropName, Rc<FuncInfo>),
    Set(PropName, Rc<FuncInfo>),
    Spread(Expr, bool),
    /// `{__proto__: a}`
    Proto(Expr),
}

/// What gets a value: a name, a member, or a pattern of them.
pub(crate) enum Pat {
    Ident(Atom, u32),
    Member(Expr),
    Array(Vec<Option<(Pat, Option<Expr>)>>, Option<Box<Pat>>, u32),
    Object(Vec<(PropName, Pat, Option<Expr>)>, Option<Box<Pat>>, u32),
}

pub(crate) struct Class {
    pub name: Atom,
    /// Holds the name, private names and what the compiler adds.
    pub scope: u32,
    pub parent: Option<Expr>,
    pub ctor: Rc<FuncInfo>,
    pub members: Vec<Member>,
    pub has_fields: bool,
}

pub(crate) struct Member {
    pub is_static: bool,
    pub kind: MemberKind,
}

pub(crate) enum MemberKind {
    Method(PropName, Rc<FuncInfo>),
    Get(PropName, Rc<FuncInfo>),
    Set(PropName, Rc<FuncInfo>),
    Field(PropName, Option<Rc<FuncInfo>>),
    /// `accessor x = 1`: the hidden private name that holds the value.
    Accessor(PropName, Atom, Option<Rc<FuncInfo>>),
    Block(Rc<FuncInfo>),
}

pub(crate) struct Stmt {
    pub pos: u32,
    pub st: St,
}

pub(crate) enum St {
    Empty,
    Expr(Expr),
    Var(DeclKind, Vec<(Pat, Option<Expr>)>),
    /// A function in a block that also sets the variable of the whole function.
    CopyFunc(Atom),
    Class(Box<Class>),
    Return(Option<Expr>),
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    For {
        scope: u32,
        init: Option<Box<Stmt>>,
        test: Option<Expr>,
        update: Option<Expr>,
        body: Box<Stmt>,
    },
    /// `for (x in y)` and `for (x of y)`.
    ForEach {
        scope: u32,
        target: ForTarget,
        of: bool,
        is_await: bool,
        value: Expr,
        body: Box<Stmt>,
    },
    While(Expr, Box<Stmt>),
    DoWhile(Box<Stmt>, Expr),
    Break(Atom),
    Continue(Atom),
    Throw(Expr),
    Try {
        block: Block,
        param: Option<Pat>,
        param_scope: u32,
        handler: Option<Block>,
        finally: Option<Block>,
    },
    Switch(u32, Expr, Vec<(Option<Expr>, Vec<Stmt>)>),
    Labeled(Vec<Atom>, Box<Stmt>),
    Block(Block),
    With(u32, Expr, Box<Stmt>),
    /// `export default expression`
    ExportDefault(Expr),
}

pub(crate) enum ForTarget {
    Declare(DeclKind, Pat, Option<Expr>),
    Assign(Pat),
}

pub(crate) struct Block {
    pub scope: u32,
    pub body: Vec<Stmt>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum DeclKind {
    Var,
    Param,
    /// A function at the top of a function or block.
    Func,
    Let,
    Const,
    Class,
    CatchParam,
    /// The name of a function expression inside itself. Writing to it does nothing.
    SelfName,
    /// `this`, `arguments` and others that nobody declares.
    Hidden,
    /// A name from another module.
    Import,
}

impl DeclKind {
    pub fn lexical(self) -> bool {
        matches!(
            self,
            DeclKind::Let | DeclKind::Const | DeclKind::Class | DeclKind::Import
        )
    }
}

pub(crate) struct Decl {
    pub name: Atom,
    pub kind: DeclKind,
    /// A function inside uses it, so it cannot live on the stack.
    pub captured: bool,
    /// The place after which it is ready.
    pub pos: u32,
    /// Used in a place where it may not be ready.
    pub early: bool,
    pub func: Option<Rc<FuncInfo>>,
    /// Private names: which kinds of member were declared.
    pub private: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ScopeKind {
    /// Parameters, and the variables too unless there is a `Body`.
    Function,
    /// Variables of a function whose parameters contain expressions.
    Body,
    Block,
    Switch,
    Catch,
    For,
    With,
    Class,
}

pub(crate) struct Scope {
    pub parent: u32,
    pub kind: ScopeKind,
    pub decls: Vec<Decl>,
    /// Finds names when there are many.
    pub index: Option<FastMap<Atom, u32>>,
}

impl Scope {
    pub fn find(&self, name: Atom) -> Option<usize> {
        match &self.index {
            Some(m) => m.get(&name).map(|&i| i as usize),
            None => self.decls.iter().position(|d| d.name == name),
        }
    }

    pub fn add(&mut self, d: Decl) -> usize {
        let i = self.decls.len();
        if let Some(m) = &mut self.index {
            m.insert(d.name, i as u32);
        }
        self.decls.push(d);
        if self.index.is_none() && self.decls.len() > 12 {
            self.index = Some(
                self.decls
                    .iter()
                    .enumerate()
                    .map(|(i, d)| (d.name, i as u32))
                    .collect(),
            );
        }
        i
    }
}

pub(crate) const NO_SCOPE: u32 = u32::MAX;

pub(crate) struct Param {
    pub pat: Pat,
    pub default: Option<Expr>,
    pub rest: bool,
}

/// A whole function, script or module.
pub(crate) struct FuncAst {
    pub params: Vec<Param>,
    pub body: Vec<Stmt>,
    /// The value of an arrow function or field without braces.
    pub value: Option<Expr>,
    pub scopes: Vec<Scope>,
    pub body_scope: u32,
    pub has_eval: bool,
    /// Has something that a `return` may have to close first.
    pub busy: bool,
    pub strict: bool,
    /// Only plain names as parameters, no default values.
    pub simple: bool,
    /// Functions in blocks that also set a variable of the whole function.
    pub copies: Vec<(u32, Atom)>,
    pub ctx: u8,
    pub module: Option<Box<ModuleAst>>,
}

impl FuncAst {
    /// For a constructor that the class does not have.
    pub fn empty() -> FuncAst {
        let top = Scope {
            parent: NO_SCOPE,
            kind: ScopeKind::Function,
            decls: Vec::new(),
            index: None,
        };
        FuncAst {
            params: Vec::new(),
            body: Vec::new(),
            value: None,
            scopes: vec![top],
            body_scope: 0,
            has_eval: false,
            busy: false,
            strict: true,
            simple: true,
            copies: Vec::new(),
            ctx: 0,
            module: None,
        }
    }
}

/// What a module takes from others and gives to them.
#[derive(Default)]
pub(crate) struct ModuleAst {
    pub requests: Vec<Atom>,
    /// Kind of the import, such as `type: "json"`, for each request.
    pub attributes: Vec<Atom>,
    pub imports: Vec<Import>,
    /// Local name, name outside.
    pub exports: Vec<(Atom, Atom)>,
    pub reexports: Vec<Reexport>,
    pub has_await: bool,
}

pub(crate) struct Import {
    pub request: u32,
    /// Nothing for `import * as x`.
    pub name: Option<Atom>,
    pub local: Atom,
}

pub(crate) enum Reexport {
    /// `export {a as b} from "m"`
    Name(u32, Atom, Atom),
    /// `export * as a from "m"`
    Namespace(u32, Atom),
    /// `export * from "m"`
    All(u32),
}
