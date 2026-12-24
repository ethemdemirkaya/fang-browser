//! `RegExp`

use std::rc::Rc;

use super::iterator::{Iter, make, wrap};
use super::string::{Match, append, give, substitute};
use super::*;
use crate::regexp::{Matcher, Program, Status, compile, flag as rf};
use crate::string::{Buf, Text};
use crate::vm::{Args, Res};

pub(crate) struct RegExpData {
    pub source: StrId,
    pub flags: StrId,
    prog: Rc<Program>,
}

const NONE: u32 = u32::MAX;

/// Compiled patterns that were used lately. A literal in a loop makes a new object each
/// time, but the pattern is compiled only once.
#[derive(Default)]
pub(crate) struct Cache(std::collections::HashMap<(Vec<u16>, u8), Rc<Program>>);

fn program(vm: &mut Vm, source: StrId, flags: StrId) -> Res<Rc<Program>> {
    vm.heap.flat(source);
    vm.heap.flat(flags);
    let bits = crate::regexp::parse_flags(vm.heap.text(flags)).unwrap_or(0);
    let key = (vm.heap.text(source).to_units(), bits);
    if (bits != 0 || vm.heap.str_len(flags) == 0)
        && let Some(p) = vm.patterns.0.get(&key)
    {
        return Ok(p.clone());
    }
    vm.tick(key.0.len())?;
    match compile(vm.heap.text(source), vm.heap.text(flags), vm.native_stack) {
        Ok(p) => {
            let p = Rc::new(p);
            if vm.patterns.0.len() >= 64 {
                vm.patterns.0.clear();
            }
            vm.patterns.0.insert(key, p.clone());
            Ok(p)
        }
        Err(e) => vm.syntax_error(&e),
    }
}

/// A new object for a pattern.
pub(crate) fn object(vm: &mut Vm, source: StrId, flags: StrId) -> Res<ObjId> {
    let prog = program(vm, source, flags)?;
    Ok(with_proto(vm, vm.intr.regexp_proto, source, flags, prog))
}

fn with_proto(vm: &mut Vm, proto: ObjId, source: StrId, flags: StrId, prog: Rc<Program>) -> ObjId {
    let o = vm.object_of(
        proto,
        Kind::RegExp(Box::new(RegExpData {
            source,
            flags,
            prog,
        })),
    );
    let key = Key::Str(vm.names.last_index);
    vm.heap.add_prop(o, key, Value::int(0), attr::W);
    o
}

fn data(vm: &Vm, v: Value) -> Option<&RegExpData> {
    match &vm.heap.obj(v.as_obj()?).kind {
        Kind::RegExp(d) => Some(d),
        _ => None,
    }
}

pub(crate) const CTOR: NativeDef = ctor("RegExp", 2, |vm, a| {
    let (v, f) = (vm.arg(a, 0), vm.arg(a, 1));
    let is = string::is_regexp(vm, v)?;
    let mut nt = a.new_target;
    if nt.is_undefined() {
        nt = Value::obj(a.callee);
        if let (true, true, Some(o)) = (is, f.is_undefined(), v.as_obj())
            && vm.get(o, Key::Str(vm.names.constructor))? == nt
        {
            return Ok(v);
        }
    }
    let (source, flags) = if let Some(d) = data(vm, v) {
        let old = Value::str(d.flags);
        (Value::str(d.source), if f.is_undefined() { old } else { f })
    } else if let (true, Some(o)) = (is, v.as_obj()) {
        let s = vm.get(o, Key::Str(vm.names.source))?;
        let f = if f.is_undefined() {
            vm.get(o, Key::Str(vm.names.flags))?
        } else {
            f
        };
        (s, f)
    } else {
        (v, f)
    };
    let p = vm.proto_for(nt, |i| i.regexp_proto)?;
    let (source, flags) = texts(vm, source, flags)?;
    let prog = program(vm, source, flags)?;
    Ok(Value::obj(with_proto(vm, p, source, flags, prog)))
});

fn texts(vm: &mut Vm, source: Value, flags: Value) -> Res<(StrId, StrId)> {
    let empty = Value::str(vm.heap.empty);
    let source = vm.to_string(if source.is_undefined() { empty } else { source })?;
    let flags = vm.to_string(if flags.is_undefined() { empty } else { flags })?;
    Ok((source, flags))
}

/// One of the old properties like `RegExp.$1`.
const fn old(name: &'static str, full: &'static str, f: crate::vm::NativeFn) -> Item {
    Item::Get(Name::Text(name), def(full, 0, f), None)
}

const fn input(name: &'static str, get: &'static str, set: &'static str) -> Item {
    Item::Get(
        Name::Text(name),
        def(get, 0, |vm, a| {
            check_old(vm, a)?;
            if vm.regexp_input.is_undefined() {
                return Ok(Value::str(vm.heap.empty));
            }
            Ok(vm.regexp_input)
        }),
        Some(def(set, 1, |vm, a| {
            check_old(vm, a)?;
            let v = vm.arg(a, 0);
            let s = vm.to_string(v)?;
            vm.regexp_input = Value::str(s);
            Ok(Value::UNDEFINED)
        })),
    )
}

/// Old properties work only on `RegExp` itself.
fn check_old(vm: &mut Vm, a: &Args) -> Res<()> {
    if a.this != Value::obj(vm.intr.regexp_ctor) {
        return vm.type_error("this is not RegExp");
    }
    Ok(())
}

/// The text before or after the last match.
fn around(vm: &mut Vm, a: &Args, after: bool) -> Res<Value> {
    check_old(vm, a)?;
    let found = vm
        .last_match
        .as_ref()
        .and_then(|m| Some((m.0, m.1.first().copied().flatten()?)));
    let Some((text, (from, to))) = found else {
        return Ok(Value::str(vm.heap.empty));
    };
    let len = vm.heap.str_len(text) as u32;
    if after {
        part(vm, text, to, len)
    } else {
        part(vm, text, 0, from)
    }
}

fn last_group(vm: &mut Vm, a: &Args) -> Res<Value> {
    let n = vm.last_match.as_ref().map_or(0, |m| m.1.len() - 1);
    if n == 0 {
        check_old(vm, a)?;
        return Ok(Value::str(vm.heap.empty));
    }
    last(vm, a, n)
}

fn last(vm: &mut Vm, a: &Args, n: usize) -> Res<Value> {
    check_old(vm, a)?;
    let Some(m) = &vm.last_match else {
        return Ok(Value::str(vm.heap.empty));
    };
    let (text, range) = (m.0, m.1.get(n).copied().flatten());
    match range {
        Some((x, y)) => part(vm, text, x, y),
        None => Ok(Value::str(vm.heap.empty)),
    }
}

pub(crate) const STATICS: &[Item] = &[
    prototype(|i| i.regexp_proto),
    SPECIES,
    m("escape", 1, |vm, a| {
        let Some(s) = vm.arg(a, 0).as_str() else {
            return vm.type_error("RegExp.escape needs a string");
        };
        let t = vm.heap.flat(s);
        let mut b = Buf::new();
        let mut i = 0;
        while i < t.len() {
            let (c, n) = t.code_point(i);
            let ch = char::from_u32(c);
            let ascii = if c < 128 { c as u8 } else { 0 };
            if i == 0 && ascii.is_ascii_alphanumeric() {
                b.str(&format!("\\x{c:02x}"));
            } else if ascii != 0 && b"^$\\.*+?()[]{}|/".contains(&ascii) {
                b.str("\\");
                b.unit(ascii as u16);
            } else if let Some(k) = [(9, "t"), (10, "n"), (11, "v"), (12, "f"), (13, "r")]
                .iter()
                .find(|k| k.0 == c)
            {
                b.str("\\");
                b.str(k.1);
            } else if ascii != 0 && b",-=<>#&!%:;@~'`\"".contains(&ascii)
                || crate::string::is_space(c)
                || crate::string::is_line_end(c)
                || ch.is_none()
            {
                b.str(&if c < 256 {
                    format!("\\x{c:02x}")
                } else {
                    format!("\\u{c:04x}")
                });
            } else {
                b.code_point(c);
            }
            i += n;
        }
        give(vm, b)
    }),
    old("$1", "get $1", |vm, a| last(vm, a, 1)),
    old("$2", "get $2", |vm, a| last(vm, a, 2)),
    old("$3", "get $3", |vm, a| last(vm, a, 3)),
    old("$4", "get $4", |vm, a| last(vm, a, 4)),
    old("$5", "get $5", |vm, a| last(vm, a, 5)),
    old("$6", "get $6", |vm, a| last(vm, a, 6)),
    old("$7", "get $7", |vm, a| last(vm, a, 7)),
    old("$8", "get $8", |vm, a| last(vm, a, 8)),
    old("$9", "get $9", |vm, a| last(vm, a, 9)),
    old("lastMatch", "get lastMatch", |vm, a| last(vm, a, 0)),
    old("$&", "get $&", |vm, a| last(vm, a, 0)),
    old("lastParen", "get lastParen", last_group),
    old("$+", "get $+", last_group),
    old("leftContext", "get leftContext", |vm, a| {
        around(vm, a, false)
    }),
    old("$`", "get $`", |vm, a| around(vm, a, false)),
    old("rightContext", "get rightContext", |vm, a| {
        around(vm, a, true)
    }),
    old("$'", "get $'", |vm, a| around(vm, a, true)),
    input("input", "get input", "set input"),
    input("$_", "get $_", "set $_"),
];

fn part(vm: &mut Vm, s: StrId, from: u32, to: u32) -> Res<Value> {
    if from == 0 && to as usize == vm.heap.str_len(s) {
        return Ok(Value::str(s));
    }
    let mut b = Buf::new();
    b.push(vm.heap.flat(s).slice(from as usize, to as usize));
    give(vm, b)
}

/// Runs a pattern on a text from a place on. Gives the pairs of places of all groups.
fn run(vm: &mut Vm, p: &Program, s: StrId, from: usize, sticky: bool) -> Res<Option<Vec<u32>>> {
    let mut m = Matcher::new(p, from);
    loop {
        // The text is asked for again each time, because a tick may use the heap.
        let t = vm.heap.flat(s);
        const STEPS: usize = 50_000;
        match m.run(p, t, sticky, STEPS) {
            Status::Found => {
                vm.tick(20)?;
                m.regs.truncate(p.groups as usize * 2);
                return Ok(Some(m.regs));
            }
            Status::NotFound => {
                vm.tick(20)?;
                return Ok(None);
            }
            Status::More => vm.tick(STEPS)?,
            Status::TooBig => {
                return vm.range_error("the regular expression needs too much memory");
            }
        }
    }
}

/// `RegExpBuiltinExec` without the result object.
fn exec_raw(vm: &mut Vm, r: ObjId, s: StrId) -> Res<Option<Vec<u32>>> {
    let key = Key::Str(vm.names.last_index);
    let at = vm.get(r, key)?;
    let at = vm.to_length(at)?;
    let Some(d) = data(vm, Value::obj(r)) else {
        return vm.type_error("this is not a regular expression");
    };
    let p = d.prog.clone();
    let (global, sticky) = (p.has(rf::GLOBAL), p.has(rf::STICKY));
    let from = if global || sticky { at } else { 0.0 };
    let mut found = None;
    if from <= vm.heap.str_len(s) as f64 {
        let mut from = from as usize;
        if p.unicode() {
            from = vm.heap.flat(s).pair_start(from);
        }
        found = run(vm, &p, s, from, sticky)?;
    }
    match &found {
        Some(regs) => {
            if global || sticky {
                vm.put(r, key, Value::num(regs[1] as f64))?;
            }
            let all = regs
                .chunks(2)
                .take(10)
                .map(|c| (c[0] != NONE && c[1] != NONE).then_some((c[0], c[1])))
                .collect();
            vm.last_match = Some(Box::new((s, all)));
            vm.regexp_input = Value::str(s);
        }
        None => {
            if global || sticky {
                vm.put(r, key, Value::int(0))?;
            }
        }
    }
    Ok(found)
}

fn group(vm: &mut Vm, s: StrId, regs: &[u32], i: usize) -> Res<Value> {
    let (a, b) = (regs[i * 2], regs[i * 2 + 1]);
    if a == NONE || b == NONE {
        return Ok(Value::UNDEFINED);
    }
    part(vm, s, a, b)
}

/// The object with the groups that have names, or undefined.
fn named(vm: &mut Vm, p: &Program, all: &[Value], regs: &[u32]) -> Value {
    if p.names.is_empty() {
        return Value::UNDEFINED;
    }
    let o = vm.object_of(ObjId::NONE, Kind::Ordinary);
    for (name, groups) in &p.names {
        let hit = groups
            .iter()
            .find(|&&g| regs[g as usize * 2] != NONE)
            .unwrap_or(&groups[0]);
        let key = vm.text_key(Text::Wide(name));
        vm.add(o, key, all[*hit as usize], attr::ALL);
    }
    Value::obj(o)
}

/// The array that `exec` gives.
fn result(vm: &mut Vm, p: &Program, s: StrId, regs: &[u32]) -> Res<Value> {
    let mut all = Vec::with_capacity(p.groups as usize);
    for i in 0..p.groups as usize {
        all.push(group(vm, s, regs, i)?);
    }
    let groups = named(vm, p, &all, regs);
    let o = vm.array(all);
    let n = vm.names;
    vm.heap
        .add_prop(o, Key::Str(n.index), Value::num(regs[0] as f64), attr::ALL);
    vm.heap
        .add_prop(o, Key::Str(n.input), Value::str(s), attr::ALL);
    vm.heap.add_prop(o, Key::Str(n.groups), groups, attr::ALL);
    if p.has(rf::INDICES) {
        let mut pairs = Vec::new();
        for c in regs.chunks(2) {
            pairs.push(if c[0] == NONE || c[1] == NONE {
                Value::UNDEFINED
            } else {
                Value::obj(vm.array(vec![Value::num(c[0] as f64), Value::num(c[1] as f64)]))
            });
        }
        let groups = named(vm, p, &pairs, regs);
        let list = vm.array(pairs);
        vm.heap
            .add_prop(list, Key::Str(n.groups), groups, attr::ALL);
        vm.heap
            .add_prop(o, Key::Str(n.indices), Value::obj(list), attr::ALL);
    }
    Ok(Value::obj(o))
}

pub(crate) static EXEC: NativeDef = def("exec", 1, |vm, a| {
    let Some(r) = a.this.as_obj().filter(|_| data(vm, a.this).is_some()) else {
        return vm.type_error("this is not a regular expression");
    };
    let v = vm.arg(a, 0);
    let s = vm.to_string(v)?;
    exec_object(vm, r, s)
});

fn exec_object(vm: &mut Vm, r: ObjId, s: StrId) -> Res<Value> {
    // `lastIndex` can run a script that compiles the object anew.
    match exec_raw(vm, r, s)? {
        Some(regs) => {
            let Some(p) = data(vm, Value::obj(r)).map(|d| d.prog.clone()) else {
                return Ok(Value::NULL);
            };
            result(vm, &p, s, &regs)
        }
        None => Ok(Value::NULL),
    }
}

/// A match, either as places or as an object from an `exec` that a script wrote.
enum Found {
    Places(Rc<Program>, Vec<u32>),
    Object(ObjId),
}

/// `RegExpExec`
fn exec(vm: &mut Vm, r: ObjId, s: StrId) -> Res<Option<Found>> {
    let f = vm.get(r, Key::Str(vm.names.exec))?;
    let native = data(vm, Value::obj(r)).is_some();
    if f == vm.intr.regexp_exec && native || !vm.is_callable(f) {
        if !native {
            return vm.type_error("this is not a regular expression");
        }
        let regs = exec_raw(vm, r, s)?;
        let Some(p) = data(vm, Value::obj(r)).map(|d| d.prog.clone()) else {
            return Ok(None);
        };
        return Ok(regs.map(|r| Found::Places(p, r)));
    }
    let v = vm.call(f, Value::obj(r), &[Value::str(s)])?;
    match v.as_obj() {
        Some(o) => Ok(Some(Found::Object(o))),
        None if v.is_null() => Ok(None),
        None => vm.type_error("exec must give an object or null"),
    }
}

/// The matched text.
fn text_of(vm: &mut Vm, f: &Found, s: StrId) -> Res<StrId> {
    let v = match f {
        Found::Places(_, regs) => part(vm, s, regs[0], regs[1])?,
        Found::Object(o) => vm.get(*o, Key::Index(0))?,
    };
    vm.to_string(v)
}

/// Moves on after an empty match, so that the search ends.
fn advance(vm: &mut Vm, r: ObjId, s: StrId, unicode: bool) -> Res<()> {
    let key = Key::Str(vm.names.last_index);
    let at = vm.get(r, key)?;
    let at = vm.to_length(at)?;
    let next = after(vm, s, at, unicode);
    vm.put(r, key, Value::num(next))
}

fn after(vm: &mut Vm, s: StrId, at: f64, unicode: bool) -> f64 {
    let t = vm.heap.flat(s);
    if unicode && at < t.len() as f64 {
        at + t.code_point(at as usize).1 as f64
    } else {
        at + 1.0
    }
}

fn this(vm: &mut Vm, a: &Args) -> Res<ObjId> {
    match a.this.as_obj() {
        Some(o) => Ok(o),
        None => vm.type_error("this is not an object"),
    }
}

/// The text given to a method, and the pattern.
fn both(vm: &mut Vm, a: &Args) -> Res<(ObjId, StrId)> {
    let r = this(vm, a)?;
    let v = vm.arg(a, 0);
    Ok((r, vm.to_string(v)?))
}

fn flags_of(vm: &mut Vm, r: ObjId) -> Res<String> {
    let f = vm.get(r, Key::Str(vm.names.flags))?;
    vm.to_text(f)
}

/// One flag as a property.
fn has_flag(vm: &mut Vm, a: &Args, bit: u8) -> Res<Value> {
    if let Some(d) = data(vm, a.this) {
        return Ok(Value::bool(d.prog.has(bit)));
    }
    if a.this == Value::obj(vm.intr.regexp_proto) {
        return Ok(Value::UNDEFINED);
    }
    vm.type_error("this is not a regular expression")
}

pub(crate) const PROTO: &[Item] = &[
    constructor(|i| i.regexp_ctor),
    Item::Known(Name::Text("exec"), |i| i.regexp_exec, attr::HIDDEN),
    m("compile", 2, |vm, a| {
        let plain = a
            .this
            .as_obj()
            .is_some_and(|o| vm.heap.proto(o) == vm.intr.regexp_proto);
        if data(vm, a.this).is_none() || !plain {
            return vm.type_error("this is not a plain regular expression");
        }
        let (v, f) = (vm.arg(a, 0), vm.arg(a, 1));
        let (source, flags) = match data(vm, v) {
            Some(_) if !f.is_undefined() => {
                return vm.type_error("flags cannot be given with a regular expression");
            }
            Some(d) => (d.source, d.flags),
            None => texts(vm, v, f)?,
        };
        let prog = program(vm, source, flags)?;
        let r = this(vm, a)?;
        if let Kind::RegExp(d) = &mut vm.heap.obj_mut(r).kind {
            **d = RegExpData {
                source,
                flags,
                prog,
            };
        }
        let key = Key::Str(vm.names.last_index);
        vm.put(r, key, Value::int(0))?;
        Ok(a.this)
    }),
    getter("dotAll", "get dotAll", |vm, a| has_flag(vm, a, rf::DOT_ALL)),
    getter("flags", "get flags", |vm, a| {
        let r = this(vm, a)?;
        let n = vm.names;
        let mut out = String::new();
        for (name, c) in [
            (n.has_indices, 'd'),
            (n.global, 'g'),
            (n.ignore_case, 'i'),
            (n.multiline, 'm'),
            (n.dot_all, 's'),
            (n.unicode, 'u'),
            (n.unicode_sets, 'v'),
            (n.sticky, 'y'),
        ] {
            let v = vm.get(r, Key::Str(name))?;
            if vm.to_bool(v) {
                out.push(c);
            }
        }
        Ok(vm.string(&out))
    }),
    getter("global", "get global", |vm, a| has_flag(vm, a, rf::GLOBAL)),
    getter("hasIndices", "get hasIndices", |vm, a| {
        has_flag(vm, a, rf::INDICES)
    }),
    getter("ignoreCase", "get ignoreCase", |vm, a| {
        has_flag(vm, a, rf::IGNORE_CASE)
    }),
    getter("multiline", "get multiline", |vm, a| {
        has_flag(vm, a, rf::MULTILINE)
    }),
    getter("source", "get source", |vm, a| {
        let Some(d) = data(vm, a.this) else {
            if a.this == Value::obj(vm.intr.regexp_proto) {
                return Ok(vm.string("(?:)"));
            }
            return vm.type_error("this is not a regular expression");
        };
        let s = d.source;
        let t = vm.heap.flat(s);
        if t.is_empty() {
            return Ok(vm.string("(?:)"));
        }
        // It must be possible to write the text between two slashes.
        let mut b = Buf::new();
        let (mut class, mut i) = (false, 0);
        while i < t.len() {
            let u = t.at(i);
            match u {
                92 => {
                    b.unit(92);
                    i += 1;
                    match t.get(i) {
                        Some(10) => b.str("n"),
                        Some(13) => b.str("r"),
                        Some(0x2028) => b.str("u2028"),
                        Some(0x2029) => b.str("u2029"),
                        Some(u) => b.unit(u),
                        None => {}
                    }
                    i += 1;
                    continue;
                }
                47 if !class => b.str("\\/"),
                10 => b.str("\\n"),
                13 => b.str("\\r"),
                0x2028 => b.str("\\u2028"),
                0x2029 => b.str("\\u2029"),
                _ => {
                    class = u == 91 || class && u != 93;
                    b.unit(u);
                }
            }
            i += 1;
        }
        give(vm, b)
    }),
    getter("sticky", "get sticky", |vm, a| has_flag(vm, a, rf::STICKY)),
    m("test", 1, |vm, a| {
        let (r, s) = both(vm, a)?;
        Ok(Value::bool(exec(vm, r, s)?.is_some()))
    }),
    m("toString", 0, |vm, a| {
        let r = this(vm, a)?;
        let source = vm.get(r, Key::Str(vm.names.source))?;
        let source = vm.to_string(source)?;
        let flags = vm.get(r, Key::Str(vm.names.flags))?;
        let flags = vm.to_string(flags)?;
        let mut b = Buf::new();
        b.str("/");
        b.push(vm.heap.flat(source));
        b.str("/");
        b.push(vm.heap.flat(flags));
        give(vm, b)
    }),
    getter("unicode", "get unicode", |vm, a| {
        has_flag(vm, a, rf::UNICODE)
    }),
    getter("unicodeSets", "get unicodeSets", |vm, a| {
        has_flag(vm, a, rf::SETS)
    }),
    sym_m(
        |s| s.match_,
        "[Symbol.match]",
        1,
        |vm, a| {
            let (r, s) = both(vm, a)?;
            let flags = flags_of(vm, r)?;
            if !flags.contains('g') {
                return match exec(vm, r, s)? {
                    Some(Found::Places(p, regs)) => result(vm, &p, s, &regs),
                    Some(Found::Object(o)) => Ok(Value::obj(o)),
                    None => Ok(Value::NULL),
                };
            }
            let unicode = flags.contains(['u', 'v']);
            let key = Key::Str(vm.names.last_index);
            vm.put(r, key, Value::int(0))?;
            let out = vm.array(Vec::new());
            while let Some(f) = exec(vm, r, s)? {
                let m = text_of(vm, &f, s)?;
                vm.push_elem(Value::obj(out), Value::str(m));
                if vm.heap.str_len(m) == 0 {
                    advance(vm, r, s, unicode)?;
                }
                vm.reserve(0)?;
            }
            Ok(if vm.heap.obj(out).length == 0 {
                Value::NULL
            } else {
                Value::obj(out)
            })
        },
    ),
    sym_m(
        |s| s.match_all,
        "[Symbol.matchAll]",
        1,
        |vm, a| {
            let (r, s) = both(vm, a)?;
            let class = promise::species(vm, r, vm.intr.regexp_ctor)?;
            let flags = vm.get(r, Key::Str(vm.names.flags))?;
            let flags = Value::str(vm.to_string(flags)?);
            let regexp = vm.construct(class, &[a.this, flags], class)?;
            let key = Key::Str(vm.names.last_index);
            let at = vm.get(r, key)?;
            let at = vm.to_length(at)?;
            vm.put_v(regexp, key, Value::num(at), true)?;
            let f = vm.to_text(flags)?;
            let i = Iter::Match {
                regexp,
                text: s,
                global: f.contains('g'),
                unicode: f.contains(['u', 'v']),
            };
            Ok(make(vm, vm.intr.regexp_iter_proto, i))
        },
    ),
    sym_m(|s| s.replace, "[Symbol.replace]", 2, replace),
    sym_m(
        |s| s.search,
        "[Symbol.search]",
        1,
        |vm, a| {
            let (r, s) = both(vm, a)?;
            let key = Key::Str(vm.names.last_index);
            let old = vm.get(r, key)?;
            if !vm.same_value(old, Value::int(0)) {
                vm.put(r, key, Value::int(0))?;
            }
            let f = exec(vm, r, s)?;
            let now = vm.get(r, key)?;
            if !vm.same_value(now, old) {
                vm.put(r, key, old)?;
            }
            match f {
                None => Ok(Value::int(-1)),
                Some(Found::Places(_, regs)) => Ok(Value::num(regs[0] as f64)),
                Some(Found::Object(o)) => vm.get(o, Key::Str(vm.names.index)),
            }
        },
    ),
    sym_m(|s| s.split, "[Symbol.split]", 2, split),
];

fn replace(vm: &mut Vm, a: &Args) -> Res<Value> {
    let (r, s) = both(vm, a)?;
    let mut with = vm.arg(a, 1);
    let call = vm.is_callable(with);
    if !call {
        with = Value::str(vm.to_string(with)?);
    }
    let flags = flags_of(vm, r)?;
    let global = flags.contains('g');
    let unicode = flags.contains(['u', 'v']);
    if global {
        let key = Key::Str(vm.names.last_index);
        vm.put(r, key, Value::int(0))?;
    }
    let mut found = Vec::new();
    while let Some(f) = exec(vm, r, s)? {
        let empty = match &f {
            Found::Places(_, regs) => regs[0] == regs[1],
            Found::Object(o) => {
                vm.temp.push(Value::obj(*o));
                global && {
                    let m = text_of(vm, &f, s)?;
                    vm.heap.str_len(m) == 0
                }
            }
        };
        found.push(f);
        if !global {
            break;
        }
        if empty {
            advance(vm, r, s, unicode)?;
        }
        vm.reserve(found.len() * 64)?;
    }
    let len = vm.heap.str_len(s);
    let mut out = Buf::new();
    let mut next = 0;
    for f in found {
        // The groups, where the match is and the names.
        let (groups, from, matched, names) = match &f {
            Found::Places(p, regs) => {
                let mut all = Vec::with_capacity(p.groups as usize);
                for i in 0..p.groups as usize {
                    all.push(group(vm, s, regs, i)?);
                }
                let names = named(vm, p, &all, regs);
                let first = all.remove(0);
                (all, regs[0] as usize, first, names)
            }
            Found::Object(o) => {
                let n = vm.length_of(*o)?;
                let m = vm.get(*o, Key::Index(0))?;
                let m = Value::str(vm.to_string(m)?);
                let at = vm.get(*o, Key::Str(vm.names.index))?;
                let at = vm.to_integer(at)?.clamp(0.0, len as f64);
                let mut all = Vec::new();
                for i in 1..n as u32 {
                    let mut c = vm.get(*o, Key::Index(i))?;
                    if !c.is_undefined() {
                        c = Value::str(vm.to_string(c)?);
                    }
                    all.push(c);
                }
                (all, at as usize, m, vm.get(*o, Key::Str(vm.names.groups))?)
            }
        };
        let size = matched.as_str().map_or(0, |m| vm.heap.str_len(m));
        let mut new = Buf::new();
        if call {
            let mut args = vec![matched];
            args.extend(&groups);
            args.extend([Value::num(from as f64), Value::str(s)]);
            if !names.is_undefined() {
                args.push(names);
            }
            let v = vm.call(with, Value::UNDEFINED, &args)?;
            let v = vm.to_string(v)?;
            append(vm, &mut new, v)?;
        } else if let Some(w) = with.as_str() {
            let named = if names.is_undefined() {
                names
            } else {
                Value::obj(vm.to_object(names)?)
            };
            let m = Match {
                text: s,
                from,
                to: from + size,
                matched: matched.as_str(),
                groups,
                named,
            };
            substitute(vm, &mut new, w, &m)?;
        }
        if from >= next {
            out.push(vm.heap.flat(s).slice(next, from));
            out.push(new.text());
            next = (from + size).min(len);
            vm.reserve(out.len())?;
        }
    }
    if next == 0 && out.is_empty() {
        return Ok(Value::str(s));
    }
    out.push(vm.heap.flat(s).slice(next, len));
    give(vm, out)
}

fn split(vm: &mut Vm, a: &Args) -> Res<Value> {
    let (r, s) = both(vm, a)?;
    let class = promise::species(vm, r, vm.intr.regexp_ctor)?;
    let flags = flags_of(vm, r)?;
    let unicode = flags.contains(['u', 'v']);
    let flags = if flags.contains('y') {
        flags
    } else {
        flags + "y"
    };
    let flags = vm.string(&flags);
    let sp = vm.construct(class, &[a.this, flags], class)?;
    let sp = vm.this_obj(sp)?;
    let limit = vm.arg(a, 1);
    let limit = if limit.is_undefined() {
        u32::MAX
    } else {
        vm.to_uint32(limit)?
    };
    let out = vm.array(Vec::new());
    if limit == 0 {
        return Ok(Value::obj(out));
    }
    let len = vm.heap.str_len(s);
    if len == 0 {
        if exec(vm, sp, s)?.is_none() {
            vm.push_elem(Value::obj(out), Value::str(s));
        }
        return Ok(Value::obj(out));
    }
    let key = Key::Str(vm.names.last_index);
    // A pattern that nobody changed can look for the next place itself.
    let quick = class == Value::obj(vm.intr.regexp_ctor)
        && vm.get(sp, Key::Str(vm.names.exec))? == vm.intr.regexp_exec
        && data(vm, Value::obj(sp)).is_some();
    let (mut from, mut at) = (0usize, 0usize);
    let mut count = 0;
    while at < len {
        let (f, end, start) = if quick {
            let Some(p) = data(vm, Value::obj(sp)).map(|d| d.prog.clone()) else {
                break;
            };
            match run(vm, &p, s, at, false)? {
                Some(regs) if (regs[0] as usize) < len => {
                    let (x, y) = (regs[0] as usize, regs[1] as usize);
                    (Found::Places(p, regs), y, x)
                }
                _ => break,
            }
        } else {
            vm.put(sp, key, Value::num(at as f64))?;
            let Some(f) = exec(vm, sp, s)? else {
                at = after(vm, s, at as f64, unicode) as usize;
                continue;
            };
            if let Found::Object(o) = f {
                vm.temp.push(Value::obj(o));
            }
            let e = vm.get(sp, key)?;
            (f, vm.to_length(e)?.min(len as f64) as usize, at)
        };
        if end == from {
            at = after(vm, s, start.max(at) as f64, unicode) as usize;
            continue;
        }
        let v = part(vm, s, from as u32, start as u32)?;
        vm.push_elem(Value::obj(out), v);
        count += 1;
        if count == limit {
            return Ok(Value::obj(out));
        }
        from = end;
        let n = match &f {
            Found::Places(p, _) => p.groups as usize,
            Found::Object(o) => vm.length_of(*o)?.max(1.0) as usize,
        };
        for i in 1..n {
            let v = match &f {
                Found::Places(_, regs) => group(vm, s, regs, i)?,
                Found::Object(o) => vm.get(*o, Key::Index(i as u32))?,
            };
            vm.push_elem(Value::obj(out), v);
            count += 1;
            if count == limit {
                return Ok(Value::obj(out));
            }
        }
        // An empty match right here would be found again.
        at = if end == start {
            after(vm, s, end as f64, unicode) as usize
        } else {
            end
        };
        if !quick {
            at = end;
        }
        vm.reserve(0)?;
    }
    let v = part(vm, s, from as u32, len as u32)?;
    vm.push_elem(Value::obj(out), v);
    Ok(Value::obj(out))
}

pub(crate) const ITER_PROTO: &[Item] = &[
    m("next", 0, |vm, a| {
        let state = a.this.as_obj().and_then(|o| match &vm.heap.obj(o).kind {
            Kind::Iter(i) => match **i {
                Iter::Match {
                    regexp,
                    text,
                    global,
                    unicode,
                } => Some((o, Some((regexp, text, global, unicode)))),
                Iter::Done => Some((o, None)),
                _ => None,
            },
            _ => None,
        });
        let Some((o, state)) = state else {
            return vm.type_error("this is not an iterator over matches");
        };
        let Some((regexp, s, global, unicode)) = state else {
            return Ok(wrap(vm, Value::EMPTY));
        };
        let r = vm.this_obj(regexp)?;
        let f = exec(vm, r, s)?;
        if (f.is_none() || !global)
            && let Kind::Iter(i) = &mut vm.heap.obj_mut(o).kind
        {
            **i = Iter::Done;
        }
        let Some(f) = f else {
            return Ok(wrap(vm, Value::EMPTY));
        };
        let v = match &f {
            Found::Places(p, regs) => result(vm, p, s, regs)?,
            Found::Object(o) => vm.hold(Value::obj(*o)),
        };
        if global {
            let t = text_of(vm, &f, s)?;
            if vm.heap.str_len(t) == 0 {
                advance(vm, r, s, unicode)?;
            }
        }
        Ok(wrap(vm, v))
    }),
    tag("RegExp String Iterator"),
];
