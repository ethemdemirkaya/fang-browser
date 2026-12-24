//! `JSON`

use super::object::is_array;
use super::*;
use crate::number;
use crate::string::{Buf, Text};
use crate::vm::{Args, Res};

pub(crate) const ITEMS: &[Item] = &[
    m("parse", 2, |vm, a| {
        let text = vm.arg(a, 0);
        let text = Value::str(vm.to_string(text)?);
        let f = vm.arg(a, 1);
        let call = vm.is_callable(f);
        let mut notes = Vec::new();
        let v = parse(vm, text, if call { Some(&mut notes) } else { None })?;
        if !call {
            return Ok(v);
        }
        let holder = vm.object();
        let key = Key::Str(vm.heap.empty);
        vm.heap.add_prop(holder, key, v, attr::ALL);
        let mut r = Reviver { f, text, notes };
        let note = r.notes.len().checked_sub(1);
        r.walk(vm, holder, key, note)
    }),
    m("stringify", 3, stringify),
    m("rawJSON", 1, |vm, a| {
        let v = vm.arg(a, 0);
        let s = vm.to_string(v)?;
        let t = vm.heap.flat(s);
        let bad = |u: Option<u16>| u.is_none_or(|u| matches!(u, 9 | 10 | 13 | 32));
        if bad(t.get(0))
            || bad(t.len().checked_sub(1).and_then(|i| t.get(i)))
            || matches!(t.at(0), 0x5B | 0x7B)
        {
            return vm.syntax_error("the text is not a JSON value");
        }
        parse(vm, Value::str(s), None)?;
        let o = vm.object_of(ObjId::NONE, Kind::Ordinary);
        let key = vm.heap.key("rawJSON");
        vm.heap.add_prop(o, key, Value::str(s), attr::ALL);
        // A mark that scripts cannot see.
        let mark = Key::Sym(vm.syms.raw_json);
        vm.heap.add_prop(o, mark, Value::TRUE, attr::ALL);
        vm.seal(o, true)?;
        Ok(Value::obj(o))
    }),
    m("isRawJSON", 1, |vm, a| {
        Ok(Value::bool(raw(vm, vm.arg(a, 0)).is_some()))
    }),
    tag("JSON"),
];

fn raw(vm: &mut Vm, v: Value) -> Option<StrId> {
    let o = v.as_obj()?;
    if matches!(vm.heap.obj(o).kind, Kind::Proxy(_)) {
        return None;
    }
    let mark = Key::Sym(vm.syms.raw_json);
    vm.own_stored(o, mark)?;
    let key = vm.heap.key("rawJSON");
    vm.own_stored(o, key)?.value.as_str()
}

/// A JSON text as a value. Also used for modules with JSON.
pub(crate) fn parse_value(vm: &mut Vm, text: Value) -> Res<Value> {
    parse(vm, text, None)
}

/// What a reviver is told about a value: the text of simple ones, and notes of children.
struct Note {
    from: usize,
    to: usize,
    value: Value,
    /// Key and index of the note.
    children: Vec<(Key, usize)>,
}

struct Reader<'a> {
    vm: &'a mut Vm,
    text: StrId,
    at: usize,
    len: usize,
    notes: Option<&'a mut Vec<Note>>,
}

fn parse(vm: &mut Vm, text: Value, notes: Option<&mut Vec<Note>>) -> Res<Value> {
    let Some(text) = text.as_str() else {
        return Ok(Value::UNDEFINED);
    };
    vm.temp.push(Value::str(text));
    let len = vm.heap.flat(text).len();
    let mut r = Reader {
        vm,
        text,
        at: 0,
        len,
        notes,
    };
    let v = r.value()?;
    r.space();
    if r.at < r.len {
        return r.fail();
    }
    Ok(v)
}

impl Reader<'_> {
    fn t(&self) -> Text<'_> {
        self.vm.heap.text(self.text)
    }

    fn peek(&self) -> Option<u16> {
        self.t().get(self.at)
    }

    fn space(&mut self) {
        while let Some(9 | 10 | 13 | 32) = self.peek() {
            self.at += 1;
        }
    }

    fn fail<T>(&mut self) -> Res<T> {
        let what = match self.peek() {
            Some(u) => format!(
                "unexpected character '{}'",
                char::from_u32(u as u32).unwrap_or('?')
            ),
            None => "unexpected end".into(),
        };
        let at = self.at;
        self.vm
            .syntax_error(&format!("{what} in JSON at position {at}"))
    }

    fn word(&mut self, w: &str, v: Value) -> Res<Value> {
        for b in w.bytes() {
            if self.peek() != Some(b as u16) {
                return self.fail();
            }
            self.at += 1;
        }
        Ok(v)
    }

    fn value(&mut self) -> Res<Value> {
        if !self.vm.native_stack.ok() {
            return self.vm.range_error("too deeply nested");
        }
        self.vm.tick(1)?;
        self.space();
        let from = self.at;
        let mut children = Vec::new();
        let v = match self
            .peek()
            .map(|u| u as u8 as char)
            .filter(|_| self.peek().is_some_and(|u| u < 128))
        {
            Some('{') => {
                self.at += 1;
                let o = self.vm.object();
                self.space();
                if self.peek() == Some(b'}' as u16) {
                    self.at += 1;
                } else {
                    loop {
                        self.space();
                        if self.peek() != Some(b'"' as u16) {
                            return self.fail();
                        }
                        let k = self.string()?;
                        let k = self.vm.heap.key_of(k);
                        self.space();
                        if self.peek() != Some(b':' as u16) {
                            return self.fail();
                        }
                        self.at += 1;
                        let v = self.value()?;
                        self.child(&mut children, k);
                        self.vm.create(o, k, v)?;
                        self.space();
                        match self.peek() {
                            Some(44) => self.at += 1,
                            Some(125) => {
                                self.at += 1;
                                break;
                            }
                            _ => return self.fail(),
                        }
                    }
                }
                Value::obj(o)
            }
            Some('[') => {
                self.at += 1;
                let mut items = Vec::new();
                self.space();
                if self.peek() == Some(b']' as u16) {
                    self.at += 1;
                } else {
                    loop {
                        let v = self.value()?;
                        self.child(&mut children, Key::Index(items.len() as u32));
                        items.push(v);
                        self.space();
                        match self.peek() {
                            Some(44) => self.at += 1,
                            Some(93) => {
                                self.at += 1;
                                break;
                            }
                            _ => return self.fail(),
                        }
                    }
                }
                items.shrink_to_fit();
                Value::obj(self.vm.array(items))
            }
            Some('"') => Value::str(self.string()?),
            Some('t') => self.word("true", Value::TRUE)?,
            Some('f') => self.word("false", Value::FALSE)?,
            Some('n') => self.word("null", Value::NULL)?,
            Some('-' | '0'..='9') => self.number()?,
            _ => return self.fail(),
        };
        let to = self.at;
        if let Some(n) = &mut self.notes {
            n.push(Note {
                from,
                to,
                value: v,
                children,
            });
        }
        Ok(v)
    }

    /// Remembers the note that was made last as a child.
    fn child(&mut self, children: &mut Vec<(Key, usize)>, k: Key) {
        if let Some(n) = &self.notes {
            children.push((k, n.len() - 1));
        }
    }

    fn digits(&mut self) -> bool {
        let from = self.at;
        while self.peek().is_some_and(|u| (48..58).contains(&u)) {
            self.at += 1;
        }
        self.at > from
    }

    fn number(&mut self) -> Res<Value> {
        let from = self.at;
        if self.peek() == Some(b'-' as u16) {
            self.at += 1;
        }
        if self.peek() == Some(b'0' as u16) {
            self.at += 1;
        } else if !self.digits() {
            return self.fail();
        }
        if self.peek() == Some(b'.' as u16) {
            self.at += 1;
            if !self.digits() {
                return self.fail();
            }
        }
        if let Some(b'e' | b'E') = self.peek().map(|u| u.min(255) as u8) {
            self.at += 1;
            if let Some(b'+' | b'-') = self.peek().map(|u| u.min(255) as u8) {
                self.at += 1;
            }
            if !self.digits() {
                return self.fail();
            }
        }
        Ok(Value::num(number::parse(self.t().slice(from, self.at))))
    }

    /// A string, with the place at its first quote.
    fn string(&mut self) -> Res<StrId> {
        self.at += 1;
        let from = self.at;
        // Most strings have no escapes and can be taken as they are.
        while let Some(u) = self.peek()
            && u != 34
            && u != 92
            && u >= 32
        {
            self.at += 1;
        }
        let mut b = Buf::new();
        b.push(self.t().slice(from, self.at));
        loop {
            let Some(u) = self.peek() else {
                return self.fail();
            };
            match u {
                34 => {
                    self.at += 1;
                    break;
                }
                92 => {
                    self.at += 1;
                    let Some(e) = self.peek() else {
                        return self.fail();
                    };
                    let c = match e.min(255) as u8 {
                        c @ (b'"' | b'\\' | b'/') => c as u16,
                        b'b' => 8,
                        b'f' => 12,
                        b'n' => 10,
                        b'r' => 13,
                        b't' => 9,
                        b'u' => {
                            let mut n = 0;
                            for _ in 0..4 {
                                self.at += 1;
                                let d = self
                                    .peek()
                                    .and_then(|u| char::from_u32(u as u32))
                                    .and_then(|c| c.to_digit(16));
                                let Some(d) = d else { return self.fail() };
                                n = n * 16 + d;
                            }
                            n as u16
                        }
                        _ => return self.fail(),
                    };
                    self.at += 1;
                    b.unit(c);
                }
                0..32 => return self.fail(),
                _ => {
                    b.unit(u);
                    self.at += 1;
                }
            }
        }
        self.vm.tick((self.at - from) / 16)?;
        let s = self.vm.heap.string(b);
        self.vm.temp.push(Value::str(s));
        Ok(s)
    }
}

struct Reviver {
    f: Value,
    text: Value,
    notes: Vec<Note>,
}

impl Reviver {
    /// `InternalizeJSONProperty`
    fn walk(&mut self, vm: &mut Vm, holder: ObjId, key: Key, note: Option<usize>) -> Res<Value> {
        if !vm.native_stack.ok() {
            return vm.range_error("too deeply nested");
        }
        let v = vm.get(holder, key)?;
        // The notes are of no use if an earlier call changed the value.
        let note = note
            .filter(|&n| self.notes[n].value == v || v.is_str() && self.notes[n].value.is_str());
        let context = vm.object();
        if let Some(o) = v.as_obj() {
            if is_array(vm, v)? {
                let n = vm.length_of(o)?;
                for i in 0..n as u32 {
                    self.child(vm, o, Key::Index(i), note)?;
                }
            } else {
                for k in vm.listed_keys(o)? {
                    self.child(vm, o, k, note)?;
                }
            }
        } else if let (Some(n), Some(t)) = (note, self.text.as_str()) {
            let (from, to) = (self.notes[n].from, self.notes[n].to);
            let units = vm.heap.flat(t).slice(from, to).to_units();
            let s = vm.heap.text_str(Text::Wide(&units));
            let source = Key::Str(vm.names.source);
            vm.heap.add_prop(context, source, Value::str(s), attr::ALL);
        }
        let k = vm.key_value(key);
        vm.call(self.f, Value::obj(holder), &[k, v, Value::obj(context)])
    }

    fn child(&mut self, vm: &mut Vm, o: ObjId, k: Key, note: Option<usize>) -> Res<()> {
        let child = note.and_then(|n| {
            self.notes[n]
                .children
                .iter()
                .rev()
                .find(|c| c.0 == k)
                .map(|c| c.1)
        });
        let v = self.walk(vm, o, k, child)?;
        if v.is_undefined() {
            vm.delete(o, k)?;
        } else {
            vm.create_data(o, k, v)?;
        }
        Ok(())
    }
}

struct Writer {
    out: Buf,
    gap: Buf,
    indent: usize,
    f: Value,
    /// Only these keys are written.
    list: Option<Vec<Key>>,
    /// Objects around the one that is written now.
    stack: Vec<ObjId>,
}

fn stringify(vm: &mut Vm, a: &Args) -> Res<Value> {
    let (v, f, space) = (vm.arg(a, 0), vm.arg(a, 1), vm.arg(a, 2));
    let mut w = Writer {
        out: Buf::new(),
        gap: Buf::new(),
        indent: 0,
        f: Value::UNDEFINED,
        list: None,
        stack: Vec::new(),
    };
    if vm.is_callable(f) {
        w.f = f;
    } else if is_array(vm, f)?
        && let Some(o) = f.as_obj()
    {
        let mut list = Vec::new();
        for i in 0..vm.length_of(o)? as u32 {
            let mut k = vm.get(o, Key::Index(i))?;
            if let Some(o) = k.as_obj()
                && let Kind::Prim(p) = vm.heap.obj(o).kind
                && (p.is_str() || p.is_number())
            {
                k = Value::str(vm.to_string(k)?);
            }
            if k.is_str() || k.is_number() {
                let k = Value::str(vm.to_string(k)?);
                let k = vm.to_key(k)?;
                if let Key::Str(s) = k {
                    vm.temp.push(Value::str(s));
                }
                if !list.contains(&k) {
                    list.push(k);
                }
            }
        }
        w.list = Some(list);
    }
    let mut space = space;
    if let Some(o) = space.as_obj()
        && let Kind::Prim(p) = vm.heap.obj(o).kind
    {
        if p.is_number() {
            space = Value::num(vm.to_number(space)?);
        } else if p.is_str() {
            space = Value::str(vm.to_string(space)?);
        }
    }
    if space.is_number() {
        let n = vm.to_integer(space)?.clamp(0.0, 10.0);
        w.gap.str(&" ".repeat(n as usize));
    } else if let Some(s) = space.as_str() {
        let t = vm.heap.flat(s);
        w.gap.push(t.slice(0, t.len().min(10)));
    }
    let holder = vm.object();
    let key = Key::Str(vm.heap.empty);
    vm.heap.add_prop(holder, key, v, attr::ALL);
    if !w.property(vm, holder, key, v)? {
        return Ok(Value::UNDEFINED);
    }
    if w.out.len() > crate::convert::MAX_STRING {
        return vm.range_error("the text is too long");
    }
    vm.reserve(w.out.len())?;
    let s = vm.heap.string(w.out);
    Ok(Value::str(s))
}

/// Writes a string with quotes.
pub(crate) fn quote(out: &mut Buf, t: Text) {
    out.unit(34);
    for i in 0..t.len() {
        let u = t.at(i);
        match u {
            8 => out.str("\\b"),
            9 => out.str("\\t"),
            10 => out.str("\\n"),
            12 => out.str("\\f"),
            13 => out.str("\\r"),
            34 => out.str("\\\""),
            92 => out.str("\\\\"),
            0..32 => out.str(&format!("\\u{u:04x}")),
            0xD800..0xE000 => {
                // Halves of pairs are written as escapes, unless both are there.
                let pair = if u < 0xDC00 {
                    t.get(i + 1).is_some_and(|v| (0xDC00..0xE000).contains(&v))
                } else {
                    i > 0 && (0xD800..0xDC00).contains(&t.at(i - 1))
                };
                if pair {
                    out.unit(u)
                } else {
                    out.str(&format!("\\u{u:04x}"))
                }
            }
            _ => out.unit(u),
        }
    }
    out.unit(34);
}

impl Writer {
    /// Writes a value. Gives false if there is nothing to write for it.
    fn property(&mut self, vm: &mut Vm, holder: ObjId, key: Key, mut v: Value) -> Res<bool> {
        vm.tick(1)?;
        if v.is_obj() || v.as_big().is_some() {
            let f = vm.get_v(v, Key::Str(vm.names.to_json))?;
            if vm.is_callable(f) {
                let k = vm.key_value(key);
                v = vm.call(f, v, &[k])?;
            }
        }
        if !self.f.is_undefined() {
            let k = vm.key_value(key);
            v = vm.call(self.f, Value::obj(holder), &[k, v])?;
        }
        if let Some(o) = v.as_obj() {
            if let Some(s) = raw(vm, v) {
                self.out.push(vm.heap.flat(s));
                return Ok(true);
            }
            if let Kind::Prim(p) = vm.heap.obj(o).kind {
                v = match p.unpack() {
                    Unpacked::Str(_) => Value::str(vm.to_string(v)?),
                    Unpacked::Int(_) | Unpacked::Double(_) => Value::num(vm.to_number(v)?),
                    Unpacked::Bool(_) | Unpacked::Big(_) => p,
                    _ => v,
                };
            }
        }
        match v.unpack() {
            Unpacked::Null => self.out.str("null"),
            Unpacked::Bool(b) => self.out.str(if b { "true" } else { "false" }),
            Unpacked::Int(_) | Unpacked::Double(_) => {
                let n = v.as_num().unwrap_or(0.0);
                if n.is_finite() {
                    self.out.str(&number::to_string(n));
                } else {
                    self.out.str("null");
                }
            }
            Unpacked::Str(s) => {
                let t = vm.heap.flat(s);
                quote(&mut self.out, t);
            }
            Unpacked::Big(_) => return vm.type_error("a BigInt cannot be written as JSON"),
            Unpacked::Obj(o) if !vm.is_callable(v) => self.object(vm, o)?,
            _ => return Ok(false),
        }
        if self.out.len() > vm.limits.memory / 2 {
            return vm.range_error("out of memory");
        }
        Ok(true)
    }

    fn line(&mut self) {
        if !self.gap.is_empty() {
            self.out.unit(10);
            for _ in 0..self.indent {
                self.out.push(self.gap.text());
            }
        }
    }

    fn object(&mut self, vm: &mut Vm, o: ObjId) -> Res<()> {
        if self.stack.contains(&o) {
            return vm.type_error("a cyclic structure cannot be written as JSON");
        }
        if !vm.native_stack.ok() {
            return vm.range_error("too deeply nested");
        }
        self.stack.push(o);
        self.indent += 1;
        let list = is_array(vm, Value::obj(o))?;
        self.out.unit(if list { 91 } else { 123 });
        let mut first = true;
        if list {
            let n = vm.length_of(o)?;
            let mut i = 0.0;
            while i < n {
                if !first {
                    self.out.unit(44);
                }
                first = false;
                self.line();
                let k = vm.index_key(i);
                let v = vm.get(o, k)?;
                if !self.property(vm, o, k, v)? {
                    self.out.str("null");
                }
                i += 1.0;
            }
        } else {
            let keys = match &self.list {
                Some(l) => l.clone(),
                None => vm.listed_keys(o)?,
            };
            for k in keys {
                let v = vm.get(o, k)?;
                let before = self.out.len();
                if !first {
                    self.out.unit(44);
                }
                self.line();
                match k {
                    Key::Str(s) => quote(&mut self.out, vm.heap.text(s)),
                    _ => self.out.str(&format!("\"{}\"", vm.key_text(k))),
                }
                self.out.unit(58);
                if !self.gap.is_empty() {
                    self.out.unit(32);
                }
                if self.property(vm, o, k, v)? {
                    first = false;
                } else {
                    // Nothing to write, so the key goes away again.
                    match &mut self.out {
                        Buf::Latin(b) => b.truncate(before),
                        Buf::Wide(w) => w.truncate(before),
                    }
                }
            }
        }
        self.indent -= 1;
        self.stack.pop();
        if !first {
            self.line();
        }
        self.out.unit(if list { 93 } else { 125 });
        Ok(())
    }
}
