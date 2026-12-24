//! Functions as the engine keeps them: a note about where the source is, and the bytecode
//! once the function was called.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::ast::DeclKind;
use crate::object::FastMap;
use crate::value::*;

/// A piece of source text that was given to the engine.
pub(crate) struct Script {
    pub name: String,
    /// For the text of an `eval`: the script it stands in.
    pub base: RefCell<Option<String>>,
    /// UTF-8, but lone halves of UTF-16 pairs are allowed.
    pub source: Box<[u8]>,
    /// Functions that were read once but whose code was not made, by the place where their
    /// parameters start. When the function around them is read again they are skipped.
    pub known: RefCell<FastMap<u32, Rc<PreFunc>>>,
    pub is_module: bool,
    /// Index of the module, if it is one.
    pub module: Cell<Option<u32>>,
    pub mark: Cell<u32>,
}

impl Script {
    /// Line and column of a place, both from 1.
    pub fn line_column(&self, pos: u32) -> (u32, u32) {
        let before = &self.source[..(pos as usize).min(self.source.len())];
        let line = before.iter().filter(|&&b| b == b'\n').count();
        let start = before
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |i| i + 1);
        // Count characters, not the bytes that continue one.
        let column = before[start..]
            .iter()
            .filter(|&&b| b & 0xC0 != 0x80)
            .count();
        (line as u32 + 1, column as u32 + 1)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum FnKind {
    Normal,
    Arrow,
    Method,
    Getter,
    Setter,
    /// A constructor of a class without and with a parent.
    Ctor,
    DerivedCtor,
    /// The start value of a class field.
    Field,
    StaticBlock,
    Script,
    Module,
    Eval,
}

/// What the code around a function allows inside it.
pub(crate) mod ctx {
    pub const SUPER_PROP: u8 = 1;
    pub const SUPER_CALL: u8 = 2;
    pub const NEW_TARGET: u8 = 4;
    /// `super` means the parent class itself and not its prototype.
    pub const STATIC: u8 = 8;
    /// The name `arguments` is not allowed.
    pub const NO_ARGUMENTS: u8 = 16;
    /// The name `await` is not allowed.
    pub const NO_AWAIT: u8 = 32;
    /// A constructor of a class with fields.
    pub const FIELDS: u8 = 64;
    /// Only for `eval`: it stands in the parameters of a function.
    pub const IN_PARAMS: u8 = 128;
}

/// What reading a function once tells about it.
#[derive(Debug)]
pub(crate) struct PreFunc {
    pub kind: FnKind,
    /// The text that `toString` gives.
    pub start: u32,
    pub end: u32,
    /// Where the parameters start and where the body ends.
    pub entry: u32,
    pub body_end: u32,
    pub length: u32,
    pub is_async: bool,
    pub is_gen: bool,
    pub strict: bool,
    /// Has a direct `eval`, here or in a function inside.
    pub has_eval: bool,
    /// Made by the engine for a class without a constructor.
    pub synthetic: bool,
    /// What is allowed inside, see `ctx`.
    pub ctx: u8,
    pub name: StrId,
    /// Names used here and declared further out.
    pub free: Box<[StrId]>,
}

impl PreFunc {
    /// For code that is not a function: a script, a module or `eval`.
    pub fn for_script(kind: FnKind, end: u32) -> PreFunc {
        PreFunc {
            kind,
            start: 0,
            end,
            entry: 0,
            body_end: end,
            length: 0,
            is_async: false,
            is_gen: false,
            strict: false,
            has_eval: false,
            synthetic: false,
            ctx: 0,
            name: StrId::NONE,
            free: Box::default(),
        }
    }
}

pub(crate) struct FuncInfo {
    pub script: Rc<Script>,
    pub pre: Rc<PreFunc>,
    pub name: Cell<StrId>,
    /// The variables around the function. Set when the code around it is made.
    pub scope: RefCell<Option<Rc<StaticScope>>>,
    pub code: RefCell<Option<Rc<Code>>>,
    pub mark: Cell<u32>,
}

impl FuncInfo {
    pub fn new(script: Rc<Script>, pre: Rc<PreFunc>) -> Rc<FuncInfo> {
        Rc::new(FuncInfo {
            script,
            name: Cell::new(pre.name),
            pre,
            scope: RefCell::new(None),
            code: RefCell::new(None),
            mark: Cell::new(0),
        })
    }

    pub fn is_ctor(&self) -> bool {
        match self.pre.kind {
            FnKind::Normal => !self.pre.is_async && !self.pre.is_gen,
            FnKind::Ctor | FnKind::DerivedCtor => true,
            _ => false,
        }
    }

    pub fn is_class(&self) -> bool {
        matches!(self.pre.kind, FnKind::Ctor | FnKind::DerivedCtor)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum StaticKind {
    Plain,
    With,
    /// Where `var` inside a direct `eval` goes.
    VarObject,
}

/// Names of captured variables, in the order of their places in the `Env`. Needed to make
/// the code of inner functions later.
pub(crate) struct StaticScope {
    pub parent: Option<Rc<StaticScope>>,
    pub kind: StaticKind,
    pub vars: Vec<StaticVar>,
    pub mark: Cell<u32>,
}

#[derive(Clone, Copy)]
pub(crate) struct StaticVar {
    pub name: StrId,
    pub kind: DeclKind,
}

/// Remembers where a property was found the last time.
#[derive(Clone, Copy, Default)]
pub(crate) struct Ic {
    pub shape: u32,
    /// The object that has it, or 0 for the object itself. When a property was added, the
    /// layout after that.
    pub holder: u32,
    pub slot: u32,
    /// The state of prototypes when this was found.
    pub epoch: u32,
}

/// Bytecode of one function.
pub(crate) struct Code {
    pub info: Rc<FuncInfo>,
    pub code: Box<[u8]>,
    pub consts: Box<[Value]>,
    pub funcs: Box<[Rc<FuncInfo>]>,
    /// Objects given to tagged templates, made once.
    pub templates: Box<[Cell<ObjId>]>,
    /// The scopes that a direct `eval` can see.
    pub scopes: Box<[Rc<StaticScope>]>,
    pub ics: Box<[Cell<Ic>]>,
    /// Pairs of steps: bytes of code, then characters of source.
    pub lines: Box<[u8]>,
    pub params: u32,
    /// Variables on the stack after the parameters.
    pub locals: u32,
    pub flags: u8,
    pub mark: Cell<u32>,
}

pub(crate) mod code_flag {
    pub const STRICT: u8 = 1;
    /// Uses `arguments`; the object goes into the first variable after the parameters.
    pub const ARGUMENTS: u8 = 2;
    /// The last parameter takes the rest.
    pub const REST: u8 = 4;
    /// Uses `this`.
    pub const THIS: u8 = 8;
    /// A generator, an async function or both: does not run on the stack of the caller.
    pub const COROUTINE: u8 = 16;
    /// `arguments` and the parameters are the same variables.
    pub const MAPPED: u8 = 32;
    /// `arguments` has the property `callee`.
    pub const HAS_CALLEE: u8 = 64;
    /// The value of a field is a function without a name.
    pub const UNNAMED: u8 = 128;
}

impl Code {
    pub fn has(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }

    pub fn forget(&self) {
        self.ics.iter().for_each(|c| c.set(Ic::default()));
    }

    /// The place in the source of an instruction.
    pub fn pos_at(&self, pc: usize) -> u32 {
        let (mut at, mut pos, mut i) = (0usize, self.info.pre.entry as i64, 0);
        let mut found = pos;
        while i < self.lines.len() {
            at += read_leb(&self.lines, &mut i) as usize;
            if at > pc {
                break;
            }
            let step = read_leb(&self.lines, &mut i);
            pos += (step >> 1) as i64 ^ -((step & 1) as i64);
            found = pos;
        }
        found.max(0) as u32
    }

    /// Bytes this takes, roughly.
    pub fn bytes(&self) -> usize {
        200 + self.code.len()
            + self.consts.len() * 8
            + self.funcs.len() * 100
            + self.ics.len() * 16
            + self.lines.len()
    }
}

/// Small numbers take one byte.
pub(crate) fn write_leb(out: &mut Vec<u8>, mut n: u32) {
    while n >= 128 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

#[inline]
pub(crate) fn read_leb(b: &[u8], i: &mut usize) -> u32 {
    let first = b[*i];
    *i += 1;
    if first < 128 {
        return first as u32;
    }
    let mut n = first as u32 & 127;
    let mut shift = 7;
    loop {
        let x = b[*i];
        *i += 1;
        n |= (x as u32 & 127) << shift;
        if x < 128 {
            return n;
        }
        shift += 7;
    }
}
