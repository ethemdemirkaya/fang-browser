//! The heap and its garbage collector.
//!
//! Everything lives in arenas and is named by index, so there is no unsafe code: a mistake
//! can stop the script, but it cannot read memory that was given back. The collector marks
//! what can be reached and frees the rest, so cycles are no problem.
//!
//! Collection runs only between two instructions of the interpreter (see `Vm::safe_point`).
//! Native code can therefore hold ids in local variables without telling anybody, except
//! while it calls back into a script. New objects and results of such calls are kept alive
//! by `Vm::temp` until the native function returns.

use std::rc::Rc;

use crate::builtins::collections::Table;
use crate::code::{Code, FuncInfo, Script, StaticScope};
use crate::object::*;
use crate::string::{Buf, Repr, Str, Text};
use crate::value::*;

const CHUNK: usize = 256;

/// One row of a chunk: a value, or nothing if the place is free.
type Chunk<T> = Option<Box<[Option<T>]>>;

/// Storage for one type. Chunks never move, so growing does not copy, and an empty chunk
/// is given back to the system.
pub(crate) struct Arena<T> {
    chunks: Vec<Chunk<T>>,
    free: Vec<u32>,
    marks: Vec<[u64; CHUNK / 64]>,
    pub live: usize,
}

impl<T> Arena<T> {
    fn empty() -> Arena<T> {
        Arena {
            chunks: Vec::new(),
            free: Vec::new(),
            marks: Vec::new(),
            live: 0,
        }
    }

    fn new() -> Arena<T> {
        let mut a = Arena::empty();
        a.grow();
        // Index 0 means "nothing".
        a.free.pop();
        a
    }

    fn grow(&mut self) {
        let fresh = || Some((0..CHUNK).map(|_| None).collect());
        let c = match self.chunks.iter().position(|c| c.is_none()) {
            Some(c) => c,
            None => {
                self.chunks.push(None);
                self.marks.push([0; CHUNK / 64]);
                self.chunks.len() - 1
            }
        };
        self.chunks[c] = fresh();
        self.free
            .extend((0..CHUNK).rev().map(|i| (c * CHUNK + i) as u32));
    }

    fn add(&mut self, value: T) -> u32 {
        if self.free.is_empty() {
            self.grow();
        }
        let i = self.free.pop().expect("a new chunk has room") as usize;
        if let Some(chunk) = &mut self.chunks[i / CHUNK] {
            chunk[i % CHUNK] = Some(value);
        }
        self.live += 1;
        i as u32
    }

    #[inline]
    pub fn get(&self, i: u32) -> &T {
        let i = i as usize;
        match &self.chunks[i / CHUNK] {
            Some(c) => c[i % CHUNK].as_ref().expect("id of a freed object"),
            None => panic!("id of a freed object"),
        }
    }

    #[inline]
    pub fn get_mut(&mut self, i: u32) -> &mut T {
        let i = i as usize;
        match &mut self.chunks[i / CHUNK] {
            Some(c) => c[i % CHUNK].as_mut().expect("id of a freed object"),
            None => panic!("id of a freed object"),
        }
    }

    /// Marks a place. Gives true the first time.
    fn mark(&mut self, i: u32) -> bool {
        let i = i as usize;
        let word = &mut self.marks[i / CHUNK][i % CHUNK / 64];
        let bit = 1 << (i % 64);
        let new = *word & bit == 0;
        *word |= bit;
        new
    }

    fn marked(&self, i: u32) -> bool {
        let i = i as usize;
        self.marks[i / CHUNK][i % CHUNK / 64] & 1 << (i % 64) != 0
    }

    /// Frees everything that is not marked and clears the marks. `keep` sees each value
    /// that stays, `gone` each one that goes.
    fn sweep(&mut self, mut keep: impl FnMut(&mut T), mut gone: impl FnMut(u32, T)) {
        self.free.clear();
        self.live = 0;
        for c in (0..self.chunks.len()).rev() {
            let marks = std::mem::take(&mut self.marks[c]);
            let Some(chunk) = &mut self.chunks[c] else {
                continue;
            };
            let before = self.free.len();
            for i in (0..CHUNK).rev() {
                if marks[i / 64] & 1 << (i % 64) != 0 {
                    if let Some(v) = &mut chunk[i] {
                        keep(v);
                        self.live += 1;
                    }
                } else {
                    let id = (c * CHUNK + i) as u32;
                    if let Some(v) = chunk[i].take() {
                        gone(id, v);
                    }
                    if id != 0 {
                        self.free.push(id);
                    }
                }
            }
            if c != 0 && marks == [0; CHUNK / 64] {
                self.chunks[c] = None;
                self.free.truncate(before);
            }
        }
        if self.free.capacity() > 4 * (self.free.len() + CHUNK) {
            self.free.shrink_to_fit();
        }
    }
}

/// Captured variables of one scope.
pub(crate) struct Env {
    pub parent: EnvId,
    pub vars: Box<[Value]>,
    /// The object of a `with` statement, or of variables that `eval` added.
    pub object: ObjId,
}

pub(crate) struct Symbol {
    /// The text in `Symbol("text")`, or `EMPTY`.
    pub text: Value,
    pub private: bool,
    /// Made by `Symbol.for`.
    pub shared: bool,
}

/// All interned strings, found by their text.
#[derive(Default)]
struct Atoms {
    /// Open addressing. 0 is free, 1 was removed.
    table: Vec<u32>,
    used: usize,
}

pub struct Heap {
    pub(crate) objects: Arena<Object>,
    pub(crate) strings: Arena<Str>,
    symbols: Arena<Symbol>,
    bigs: Arena<crate::bigint::Big>,
    envs: Arena<Env>,
    pub(crate) shapes: Arena<Shape>,
    atoms: Atoms,
    /// The empty layout for each prototype.
    roots: FastMap<ObjId, ShapeId>,
    /// `Symbol.for`.
    pub(crate) shared: FastMap<StrId, SymId>,
    /// Bytes in use, counted roughly.
    pub(crate) bytes: usize,
    /// Collect when `bytes` gets here.
    pub(crate) next_gc: usize,
    pub(crate) gc_count: u32,
    /// Goes up when the layout of a prototype changes. Remembered places depend on it.
    pub(crate) epoch: u32,
    /// Some prototype has elements, so a new element is not just added.
    pub(crate) proto_elems: bool,
    /// Strings of one unit, made when first needed.
    units: Vec<StrId>,
    pub(crate) empty: StrId,
    /// Ids of host objects that were freed.
    pub(crate) dropped: Vec<(&'static HostClass, u64)>,
}

const OBJ_BYTES: usize = std::mem::size_of::<Object>();
const STR_BYTES: usize = std::mem::size_of::<Str>();
const ENV_BYTES: usize = std::mem::size_of::<Env>();
const SHAPE_BYTES: usize = std::mem::size_of::<Shape>();
/// Below this it is not worth collecting.
const FIRST_GC: usize = 1 << 20;

/// Owners of map cursors from here on are loops of native code, not objects.
pub(crate) const FIRST_NATIVE_LOOP: u32 = u32::MAX - (1 << 20);

/// Layouts with more properties than this belong to one object.
const MAX_SHARED: u32 = 64;

impl Str {
    fn extra(&self) -> usize {
        match &self.repr {
            Repr::Static(_) | Repr::Rope(..) => 0,
            Repr::Latin(b) => b.len() + 8,
            Repr::Wide(w) => w.len() * 2 + 8,
        }
    }
}

impl Shape {
    fn extra(&self) -> usize {
        let dict = self.dict.as_ref().map_or(0, |d| {
            80 + d.entries.capacity() * 8 + d.index.capacity() * 9
        });
        let table = self.table.as_ref().map_or(0, |t| 48 + t.capacity() * 13);
        let next = if let Next::Many(m) = &self.next {
            48 + m.capacity() * 13
        } else {
            0
        };
        dict + table + next
    }
}

impl Heap {
    pub(crate) fn new() -> Heap {
        let mut h = Heap {
            objects: Arena::new(),
            strings: Arena::new(),
            symbols: Arena::new(),
            bigs: Arena::new(),
            envs: Arena::new(),
            shapes: Arena::new(),
            units: vec![StrId::NONE; 256],
            ..Heap::empty()
        };
        h.empty = h.intern("");
        h
    }

    /// A heap without any storage. Stands in for the real one during a collection.
    pub(crate) fn empty() -> Heap {
        Heap {
            objects: Arena::empty(),
            strings: Arena::empty(),
            symbols: Arena::empty(),
            bigs: Arena::empty(),
            envs: Arena::empty(),
            shapes: Arena::empty(),
            atoms: Atoms::default(),
            roots: FastMap::default(),
            shared: FastMap::default(),
            bytes: 0,
            next_gc: FIRST_GC,
            gc_count: 0,
            epoch: 1,
            proto_elems: false,
            units: Vec::new(),
            empty: StrId::NONE,
            dropped: Vec::new(),
        }
    }

    // Strings

    pub(crate) fn add_str(&mut self, repr: Repr) -> StrId {
        let s = Str { repr, atom: false };
        self.bytes += STR_BYTES + s.extra();
        StrId(self.strings.add(s))
    }

    /// A new string.
    pub fn string(&mut self, buf: Buf) -> StrId {
        match buf {
            Buf::Latin(b) if b.is_empty() => self.empty,
            Buf::Latin(b) if b.len() == 1 => self.unit(b[0] as u16),
            Buf::Latin(b) => self.add_str(Repr::Latin(b.into())),
            Buf::Wide(w) => {
                if w.iter().all(|&u| u < 256) {
                    return self.string(Buf::Latin(w.iter().map(|&u| u as u8).collect()));
                }
                self.add_str(Repr::Wide(w.into()))
            }
        }
    }

    pub fn str(&mut self, text: &str) -> StrId {
        let mut b = Buf::new();
        b.str(text);
        self.string(b)
    }

    pub fn text_str(&mut self, text: Text) -> StrId {
        let mut b = Buf::new();
        b.push(text);
        self.string(b)
    }

    /// The string of one unit.
    pub(crate) fn unit(&mut self, u: u16) -> StrId {
        if u > 255 {
            return self.add_str(Repr::Wide(Box::new([u])));
        }
        if self.units[u as usize].is_none() {
            self.units[u as usize] = self.intern_text(Text::Latin(&[u as u8]));
        }
        self.units[u as usize]
    }

    /// The text of a string that was joined before. See `flat`.
    #[inline]
    pub(crate) fn text(&self, id: StrId) -> Text<'_> {
        match &self.strings.get(id.0).repr {
            Repr::Static(s) => Text::Latin(s.as_bytes()),
            Repr::Latin(b) => Text::Latin(b),
            Repr::Wide(w) => Text::Wide(w),
            Repr::Rope(..) => panic!("string was not joined"),
        }
    }

    /// The text of any string. Joins the parts of a rope first.
    pub fn flat(&mut self, id: StrId) -> Text<'_> {
        if let Repr::Rope(_, _, len) = self.strings.get(id.0).repr {
            let mut out = Buf::Latin(Vec::with_capacity(len as usize));
            let mut todo = vec![id];
            while let Some(s) = todo.pop() {
                match &self.strings.get(s.0).repr {
                    Repr::Rope(a, b, _) => todo.extend([*b, *a]),
                    _ => out.push(self.text(s)),
                }
            }
            let repr = match out {
                Buf::Latin(b) => Repr::Latin(b.into()),
                Buf::Wide(w) => Repr::Wide(w.into()),
            };
            let s = self.strings.get_mut(id.0);
            s.repr = repr;
            self.bytes += s.extra();
        }
        self.text(id)
    }

    pub fn str_len(&self, id: StrId) -> usize {
        match &self.strings.get(id.0).repr {
            Repr::Rope(_, _, len) => *len as usize,
            _ => self.text(id).len(),
        }
    }

    /// Adds two strings. The caller has checked the length.
    pub(crate) fn concat(&mut self, a: StrId, b: StrId) -> StrId {
        let (n, m) = (self.str_len(a), self.str_len(b));
        if n == 0 {
            return b;
        }
        if m == 0 {
            return a;
        }
        if n + m < 24 {
            self.flat(a);
            self.flat(b);
            let mut buf = Buf::Latin(Vec::with_capacity(n + m));
            buf.push(self.text(a));
            buf.push(self.text(b));
            return self.string(buf);
        }
        self.add_str(Repr::Rope(a, b, (n + m) as u32))
    }

    /// The interned string with this ASCII text.
    pub(crate) fn intern(&mut self, text: &'static str) -> StrId {
        self.intern_with(Text::Latin(text.as_bytes()), |_| Repr::Static(text))
    }

    pub(crate) fn intern_text(&mut self, text: Text) -> StrId {
        self.intern_with(text, |t| match t {
            Text::Latin(b) => Repr::Latin(b.into()),
            Text::Wide(w) if w.iter().all(|&u| u < 256) => {
                Repr::Latin(w.iter().map(|&u| u as u8).collect())
            }
            Text::Wide(w) => Repr::Wide(w.into()),
        })
    }

    fn intern_with(&mut self, text: Text, make: impl FnOnce(Text) -> Repr) -> StrId {
        match self.find_atom(text) {
            Ok(id) => id,
            Err(_) => {
                let id = self.add_str(make(text));
                self.add_atom(id);
                id
            }
        }
    }

    /// Makes a string interned, or gives the one that already has this text.
    pub(crate) fn atomize(&mut self, id: StrId) -> StrId {
        if self.strings.get(id.0).atom {
            return id;
        }
        self.flat(id);
        match self.find_atom(self.text(id)) {
            Ok(found) => found,
            Err(_) => {
                self.add_atom(id);
                id
            }
        }
    }

    fn find_atom(&self, text: Text) -> Result<StrId, usize> {
        if text.is_empty() && !self.empty.is_none() {
            return Ok(self.empty);
        }
        let table = &self.atoms.table;
        if table.is_empty() {
            return Err(0);
        }
        let mask = table.len() - 1;
        let mut i = text.hash() as usize & mask;
        loop {
            match table[i] {
                0 => return Err(i),
                1 => {}
                id if self.text(StrId(id)).same(text) => return Ok(StrId(id)),
                _ => {}
            }
            i = (i + 1) & mask;
        }
    }

    fn add_atom(&mut self, id: StrId) {
        if (self.atoms.used + 1) * 4 > self.atoms.table.len() * 3 {
            self.rebuild_atoms();
        }
        self.strings.get_mut(id.0).atom = true;
        self.place_atom(id);
    }

    fn place_atom(&mut self, id: StrId) {
        let mask = self.atoms.table.len() - 1;
        let mut i = self.text(id).hash() as usize & mask;
        while self.atoms.table[i] > 1 {
            i = (i + 1) & mask;
        }
        if self.atoms.table[i] == 0 {
            self.atoms.used += 1;
        }
        self.atoms.table[i] = id.0;
    }

    fn rebuild_atoms(&mut self) {
        let old = std::mem::take(&mut self.atoms.table);
        let count = old.iter().filter(|&&x| x > 1).count();
        // The first two places stay out of use by ids: 0 is never given out and 1 is the
        // empty string, which `Heap::new` interns first. So 1 can mean "removed".
        self.atoms.table = vec![0; ((count + 1) * 2).next_power_of_two().max(1024)];
        self.atoms.used = 0;
        for id in old {
            if id > 1 {
                self.place_atom(StrId(id));
            }
        }
    }

    pub(crate) fn key_of(&mut self, id: StrId) -> Key {
        if self.strings.get(id.0).atom {
            // Interned strings may still be indexes, for example "0" as one unit.
            return match self.text(id).array_index() {
                Some(i) => Key::Index(i),
                None => Key::Str(id),
            };
        }
        match self.flat(id).array_index() {
            Some(i) => Key::Index(i),
            None => Key::Str(self.atomize(id)),
        }
    }

    /// The property name for a text.
    pub fn key(&mut self, text: &str) -> Key {
        let mut b = Buf::new();
        b.str(text);
        match b.text().array_index() {
            Some(i) => Key::Index(i),
            None => Key::Str(self.intern_text(b.text())),
        }
    }

    // Symbols, big integers and variables

    pub(crate) fn symbol(&mut self, text: Value, private: bool) -> SymId {
        self.bytes += 24;
        SymId(self.symbols.add(Symbol {
            text,
            private,
            shared: false,
        }))
    }

    pub(crate) fn sym(&self, id: SymId) -> &Symbol {
        self.symbols.get(id.0)
    }

    pub(crate) fn sym_mut(&mut self, id: SymId) -> &mut Symbol {
        self.symbols.get_mut(id.0)
    }

    pub(crate) fn big(&mut self, b: crate::bigint::Big) -> Value {
        self.bytes += 40 + b.bytes();
        Value::big(BigId(self.bigs.add(b)))
    }

    pub(crate) fn get_big(&self, id: BigId) -> &crate::bigint::Big {
        self.bigs.get(id.0)
    }

    pub(crate) fn env(&mut self, parent: EnvId, vars: Box<[Value]>) -> EnvId {
        self.bytes += ENV_BYTES + vars.len() * 8 + 8;
        EnvId(self.envs.add(Env {
            parent,
            vars,
            object: ObjId::NONE,
        }))
    }

    #[inline]
    pub(crate) fn get_env(&self, id: EnvId) -> &Env {
        self.envs.get(id.0)
    }

    #[inline]
    pub(crate) fn env_mut(&mut self, id: EnvId) -> &mut Env {
        self.envs.get_mut(id.0)
    }

    // Objects

    #[inline]
    pub(crate) fn obj(&self, id: ObjId) -> &Object {
        self.objects.get(id.0)
    }

    #[inline]
    pub(crate) fn obj_mut(&mut self, id: ObjId) -> &mut Object {
        self.objects.get_mut(id.0)
    }

    pub(crate) fn add_obj(&mut self, o: Object) -> ObjId {
        self.bytes += OBJ_BYTES + o.extra();
        ObjId(self.objects.add(o))
    }

    #[inline]
    pub(crate) fn shape(&self, id: ShapeId) -> &Shape {
        self.shapes.get(id.0)
    }

    pub(crate) fn proto(&self, id: ObjId) -> ObjId {
        self.shape(self.obj(id).shape).proto
    }

    fn add_shape(&mut self, s: Shape) -> ShapeId {
        self.bytes += SHAPE_BYTES;
        ShapeId(self.shapes.add(s))
    }

    /// The layout of an empty object with this prototype.
    pub(crate) fn root_shape(&mut self, proto: ObjId) -> ShapeId {
        if let Some(&s) = self.roots.get(&proto) {
            return s;
        }
        if !proto.is_none() {
            self.obj_mut(proto).flags |= flag::IS_PROTO;
        }
        let s = self.add_shape(Shape {
            proto,
            parent: ShapeId::NONE,
            key: GONE,
            attrs: 0,
            count: 0,
            next: Next::None,
            table: None,
            dict: None,
        });
        self.roots.insert(proto, s);
        s
    }

    pub(crate) fn find(&mut self, shape: ShapeId, key: Key) -> Option<Place> {
        let key = key.pack();
        let s = self.shapes.get(shape.0);
        if let Some(d) = &s.dict {
            let &slot = d.index.get(&key)?;
            return Some(Place {
                slot,
                attrs: d.entries[slot as usize].1,
            });
        }
        if s.count <= 8 {
            let mut s = s;
            while s.count > 0 {
                if s.key == key {
                    return Some(Place {
                        slot: s.count - 1,
                        attrs: s.attrs,
                    });
                }
                s = self.shapes.get(s.parent.0);
            }
            return None;
        }
        if s.table.is_none() {
            let mut table = FastMap::default();
            let mut s = s;
            while s.count > 0 {
                table.insert(
                    s.key,
                    Place {
                        slot: s.count - 1,
                        attrs: s.attrs,
                    },
                );
                s = self.shapes.get(s.parent.0);
            }
            self.bytes += table.capacity() * 13;
            self.shapes.get_mut(shape.0).table = Some(Box::new(table));
        }
        self.shapes.get(shape.0).table.as_ref()?.get(&key).copied()
    }

    /// Keys and attributes in the order they were added.
    pub(crate) fn layout(&self, shape: ShapeId) -> Vec<(u32, u8)> {
        let mut s = self.shape(shape);
        if let Some(d) = &s.dict {
            return d.entries.clone();
        }
        let mut out = Vec::with_capacity(s.count as usize);
        while s.count > 0 {
            out.push((s.key, s.attrs));
            s = self.shape(s.parent);
        }
        out.reverse();
        out
    }

    /// The layout with one more property.
    pub(crate) fn child_shape(&mut self, shape: ShapeId, key: u32, attrs: u8) -> ShapeId {
        let s = self.shapes.get_mut(shape.0);
        match &s.next {
            Next::One(k, a, id) if (*k, *a) == (key, attrs) => return *id,
            Next::Many(m) => {
                if let Some(&id) = m.get(&(key, attrs)) {
                    return id;
                }
            }
            _ => {}
        }
        let (proto, count) = (s.proto, s.count + 1);
        // The table moves on to the new layout. The old one can make it again.
        let mut table = s.table.take();
        if let Some(t) = &mut table {
            t.insert(
                key,
                Place {
                    slot: count - 1,
                    attrs,
                },
            );
        }
        let id = self.add_shape(Shape {
            proto,
            parent: shape,
            key,
            attrs,
            count,
            next: Next::None,
            table,
            dict: None,
        });
        let s = self.shapes.get_mut(shape.0);
        s.next = match std::mem::replace(&mut s.next, Next::None) {
            Next::None => Next::One(key, attrs, id),
            Next::One(k, a, old) => Next::Many(Box::new(
                [((k, a), old), ((key, attrs), id)].into_iter().collect(),
            )),
            Next::Many(mut m) => {
                m.insert((key, attrs), id);
                Next::Many(m)
            }
        };
        id
    }

    /// Announces that the layout of an object changes, if anybody may have remembered it.
    pub(crate) fn touch(&mut self, id: ObjId) {
        if self.obj(id).has(flag::IS_PROTO) {
            self.epoch += 1;
        }
    }

    /// Gives an object a layout of its own.
    pub(crate) fn to_dict(&mut self, id: ObjId, proto: ObjId) {
        self.touch(id);
        let old = self.obj(id).shape;
        if self.shape(old).dict.is_some() {
            self.shapes.get_mut(old.0).proto = proto;
        } else {
            let entries = self.layout(old);
            let index = entries
                .iter()
                .enumerate()
                .map(|(i, e)| (e.0, i as u32))
                .collect();
            let count = entries.len() as u32;
            let dict = Some(Box::new(Dict { entries, index }));
            let s = Shape {
                proto,
                parent: ShapeId::NONE,
                key: GONE,
                attrs: 0,
                count,
                next: Next::None,
                table: None,
                dict,
            };
            self.bytes += s.extra();
            let s = self.add_shape(s);
            self.obj_mut(id).shape = s;
        }
        if !proto.is_none() {
            self.obj_mut(proto).flags |= flag::IS_PROTO;
        }
    }

    /// Adds a property that the object does not have yet.
    pub(crate) fn add_prop(&mut self, id: ObjId, key: Key, value: Value, attrs: u8) {
        let packed = key.pack();
        let shape = self.obj(id).shape;
        let s = self.shape(shape);
        let slot = s.count as usize;
        if s.dict.is_none() && s.count >= MAX_SHARED {
            let proto = s.proto;
            self.to_dict(id, proto);
        } else {
            self.touch(id);
        }
        let shape = self.obj(id).shape;
        let s = self.shapes.get_mut(shape.0);
        if let Some(d) = &mut s.dict {
            d.entries.push((packed, attrs));
            d.index.insert(packed, slot as u32);
            s.count += 1;
            self.bytes += 17;
        } else {
            let next = self.child_shape(shape, packed, attrs);
            self.obj_mut(id).shape = next;
        }
        self.put_slot(id, slot, value);
    }

    /// Writes a slot and makes room for it if needed.
    pub(crate) fn put_slot(&mut self, id: ObjId, slot: usize, value: Value) {
        let o = self.objects.get_mut(id.0);
        if slot >= o.slots.len() {
            let old = o.slots.len();
            let cap = match old {
                0 => 2.max(slot + 1),
                _ => (old + old / 2 + 1).max(slot + 1),
            };
            let mut v = std::mem::take(&mut o.slots).into_vec();
            v.reserve_exact(cap - old);
            v.resize(cap, Value::EMPTY);
            o.slots = v.into_boxed_slice();
            self.bytes += (cap - old) * 8;
        }
        o.slots[slot] = value;
    }

    pub(crate) fn remove_prop(&mut self, id: ObjId, key: Key, place: Place) {
        let proto = self.proto(id);
        self.to_dict(id, proto);
        let shape = self.obj(id).shape;
        self.obj_mut(id).slots[place.slot as usize] = Value::EMPTY;
        let s = self.shapes.get_mut(shape.0);
        let count = s.count as usize;
        let Some(d) = &mut s.dict else { return };
        d.index.remove(&key.pack());
        d.entries[place.slot as usize].0 = GONE;
        // An object used as a map would grow forever without this.
        if count > 16 && d.index.len() * 2 < count {
            let o = self.objects.get_mut(id.0);
            let mut slots = Vec::with_capacity(d.index.len() + 4);
            let mut entries = Vec::with_capacity(d.index.len() + 4);
            for (i, e) in d.entries.iter().enumerate() {
                if e.0 != GONE {
                    d.index.insert(e.0, entries.len() as u32);
                    entries.push(*e);
                    slots.push(o.slots[i]);
                }
            }
            s.count = entries.len() as u32;
            d.entries = entries;
            slots.resize(slots.capacity(), Value::EMPTY);
            o.slots = slots.into_boxed_slice();
        }
    }

    pub(crate) fn set_attrs(&mut self, id: ObjId, key: Key, attrs: u8) {
        let proto = self.proto(id);
        self.to_dict(id, proto);
        let shape = self.obj(id).shape;
        if let Some(d) = &mut self.shapes.get_mut(shape.0).dict
            && let Some(&i) = d.index.get(&key.pack())
        {
            d.entries[i as usize].1 = attrs;
        }
    }

    // Garbage collection

    /// Frees everything that `roots` does not lead to.
    pub(crate) fn collect(
        &mut self,
        roots: impl FnOnce(&mut Marker),
        groups: &[crate::Group],
    ) -> Vec<bool> {
        self.gc_count += 1;
        let mut m = Marker {
            round: self.gc_count,
            heap: self,
            grey: Vec::new(),
            envs: Vec::new(),
            shapes: Vec::new(),
            weak: Vec::new(),
            hosts: Vec::new(),
        };
        roots(&mut m);
        let units = std::mem::take(&mut m.heap.units);
        for &u in &units {
            if !u.is_none() {
                m.value(Value::str(u));
            }
        }
        m.heap.units = units;
        m.value(Value::str(m.heap.empty));
        let shared: Vec<_> = m.heap.shared.iter().map(|(&k, &v)| (k, v)).collect();
        for (k, v) in shared {
            m.value(Value::str(k));
            m.value(Value::sym(v));
        }
        m.drain();
        let alive = m.outside(groups);
        let weak = std::mem::take(&mut m.weak);
        self.clear_weak(&weak);
        self.sweep();
        alive
    }

    /// Whether a script could notice that an object of the host was made again.
    pub(crate) fn is_special(&self, id: ObjId) -> bool {
        let o = self.obj(id);
        !o.slots.is_empty() || o.elems.is_some() || o.has(flag::NO_NEW)
    }

    pub(crate) fn alive(&self, v: Value) -> bool {
        match v.unpack() {
            Unpacked::Obj(o) => self.objects.marked(o.0),
            Unpacked::Sym(s) => self.symbols.marked(s.0),
            Unpacked::Str(s) => self.strings.marked(s.0),
            _ => true,
        }
    }

    /// Removes dead keys before their ids can be used again.
    fn clear_weak(&mut self, weak: &[ObjId]) {
        for &id in weak {
            let mut kind = std::mem::replace(&mut self.obj_mut(id).kind, Kind::Ordinary);
            match &mut kind {
                Kind::WeakMap(m) | Kind::WeakSet(m) => {
                    m.retain(|&k, _| self.alive(weak_key(k)));
                    if m.capacity() > 64 && m.len() * 4 < m.capacity() {
                        m.shrink_to_fit();
                    }
                }
                Kind::WeakRef(v) if !self.alive(*v) => *v = Value::UNDEFINED,
                Kind::Registry(r) => {
                    let cells = std::mem::take(&mut r.cells);
                    for c in cells {
                        if self.alive(c.target) {
                            let token = if self.alive(c.token) {
                                c.token
                            } else {
                                Value::EMPTY
                            };
                            r.cells
                                .push(crate::builtins::collections::Cell { token, ..c });
                        } else {
                            r.ready.push(c.held);
                        }
                    }
                }
                Kind::Map(t) | Kind::Set(t) => {
                    t.cursors.retain(|c| {
                        c.owner.0 >= FIRST_NATIVE_LOOP || self.objects.marked(c.owner.0)
                    });
                }
                _ => {}
            }
            self.obj_mut(id).kind = kind;
        }
    }

    fn sweep(&mut self) {
        // Layouts that no object uses go away. Their parents forget them.
        let shapes = &self.shapes;
        self.roots.retain(|_, s| shapes.marked(s.0));
        let dead: Vec<(u32, u8, ShapeId)> = shapes
            .chunks
            .iter()
            .enumerate()
            .flat_map(|(c, chunk)| {
                chunk
                    .iter()
                    .flat_map(move |v| v.iter().enumerate().map(move |(i, s)| (c * CHUNK + i, s)))
            })
            .filter_map(|(i, s)| s.as_ref().filter(|_| !shapes.marked(i as u32)))
            .filter(|s| !s.parent.is_none() && shapes.marked(s.parent.0))
            .map(|s| (s.key, s.attrs, s.parent))
            .collect();
        for (key, attrs, parent) in dead {
            let p = self.shapes.get_mut(parent.0);
            match &mut p.next {
                Next::Many(m) => {
                    m.remove(&(key, attrs));
                }
                Next::One(k, a, _) if (*k, *a) == (key, attrs) => p.next = Next::None,
                _ => {}
            }
        }
        let mut removed = false;
        let strings = &self.strings;
        for id in self.atoms.table.iter_mut() {
            if *id > 1 && !strings.marked(*id) {
                *id = 1;
                removed = true;
            }
        }
        let mut bytes = 0;
        let dropped = &mut self.dropped;
        self.objects.sweep(
            |o| bytes += OBJ_BYTES + o.extra(),
            |_, o| {
                if let Kind::Host(h) = &o.kind
                    && h.class.drop.is_some()
                {
                    dropped.push((h.class, h.id));
                }
            },
        );
        self.strings
            .sweep(|s| bytes += STR_BYTES + s.extra(), |_, _| {});
        self.symbols.sweep(|_| bytes += 24, |_, _| {});
        self.bigs.sweep(|b| bytes += 40 + b.bytes(), |_, _| {});
        self.envs
            .sweep(|e| bytes += ENV_BYTES + 8 + e.vars.len() * 8, |_, _| {});
        self.shapes
            .sweep(|s| bytes += SHAPE_BYTES + s.extra(), |_, _| {});
        if removed {
            self.rebuild_atoms();
        }
        self.bytes = bytes;
        self.next_gc = FIRST_GC.max(bytes + bytes / 2);
    }
}

pub(crate) fn weak_key(bits: u64) -> Value {
    // Only objects and symbols are used as weak keys, and both have the top bit set.
    crate::value::from_bits(bits)
}

/// Finds everything that is still in use.
pub(crate) struct Marker<'a> {
    pub heap: &'a mut Heap,
    round: u32,
    grey: Vec<Value>,
    envs: Vec<EnvId>,
    shapes: Vec<ShapeId>,
    /// Marked objects with weak contents.
    pub weak: Vec<ObjId>,
    /// Marked objects of the host that nobody has looked at yet.
    pub hosts: Vec<ObjId>,
}

impl Marker<'_> {
    pub fn is_done(&self) -> bool {
        let open = self.grey.len() + self.envs.len() + self.shapes.len();
        open + self.hosts.len() == 0
    }

    #[inline]
    pub fn value(&mut self, v: Value) {
        match v.unpack() {
            Unpacked::Obj(o) => self.obj(o),
            Unpacked::Str(s) => {
                if self.heap.strings.mark(s.0)
                    && matches!(self.heap.strings.get(s.0).repr, Repr::Rope(..))
                {
                    self.grey.push(v);
                }
            }
            Unpacked::Sym(s) => {
                if self.heap.symbols.mark(s.0) {
                    self.grey.push(v);
                }
            }
            Unpacked::Big(b) => {
                self.heap.bigs.mark(b.0);
            }
            _ => {}
        }
    }

    pub fn values(&mut self, all: &[Value]) {
        all.iter().for_each(|&v| self.value(v));
    }

    pub fn obj(&mut self, o: ObjId) {
        if !o.is_none() && self.heap.objects.mark(o.0) {
            self.grey.push(Value::obj(o));
        }
    }

    pub fn str(&mut self, s: StrId) {
        if !s.is_none() {
            self.value(Value::str(s));
        }
    }

    pub fn key(&mut self, k: Key) {
        match k {
            Key::Index(_) => {}
            Key::Str(s) => self.str(s),
            Key::Sym(s) => self.value(Value::sym(s)),
        }
    }

    pub fn env(&mut self, e: EnvId) {
        if !e.is_none() && self.heap.envs.mark(e.0) {
            self.envs.push(e);
        }
    }

    pub fn shape(&mut self, s: ShapeId) {
        if !s.is_none() && self.heap.shapes.mark(s.0) {
            self.shapes.push(s);
        }
    }

    pub fn info(&mut self, info: &Rc<FuncInfo>) {
        if info.mark.replace(self.round) == self.round {
            return;
        }
        self.str(info.name.get());
        self.script(&info.script);
        for &a in info.pre.free.iter() {
            self.str(a);
        }
        if let Some(s) = info.scope.borrow().as_ref() {
            self.scope(s);
        }
        if let Some(c) = info.code.borrow().as_ref() {
            self.code(c);
        }
    }

    pub fn script(&mut self, s: &Rc<Script>) {
        if s.mark.replace(self.round) == self.round {
            return;
        }
        for pre in s.known.borrow().values() {
            for &a in pre.free.iter() {
                self.str(a);
            }
            self.str(pre.name);
        }
    }

    pub fn scope(&mut self, s: &Rc<StaticScope>) {
        let mut s = Some(s);
        while let Some(scope) = s {
            if scope.mark.replace(self.round) == self.round {
                return;
            }
            for v in &scope.vars {
                self.str(v.name);
            }
            s = scope.parent.as_ref();
        }
    }

    pub fn code(&mut self, c: &Rc<Code>) {
        if c.mark.replace(self.round) == self.round {
            return;
        }
        // Remembered layouts may be freed now and their ids used again.
        c.forget();
        self.values(&c.consts);
        for f in &c.funcs {
            self.info(f);
        }
        for t in &c.templates {
            self.obj(t.get());
        }
        for s in &c.scopes {
            self.scope(s);
        }
    }

    fn table(&mut self, t: &Table) {
        for (k, v) in &t.entries {
            self.value(*k);
            self.value(*v);
        }
    }

    pub fn drain(&mut self) {
        loop {
            if let Some(v) = self.grey.pop() {
                match v.unpack() {
                    Unpacked::Obj(o) => self.object(o),
                    Unpacked::Str(s) => {
                        if let Repr::Rope(a, b, _) = self.heap.strings.get(s.0).repr {
                            self.value(Value::str(a));
                            self.value(Value::str(b));
                        }
                    }
                    Unpacked::Sym(s) => {
                        let text = self.heap.sym(s).text;
                        self.value(text);
                    }
                    _ => {}
                }
            } else if let Some(e) = self.envs.pop() {
                let env = self.heap.env_mut(e);
                let (parent, object) = (env.parent, env.object);
                let vars = std::mem::take(&mut env.vars);
                self.values(&vars);
                self.heap.env_mut(e).vars = vars;
                self.env(parent);
                self.obj(object);
            } else if let Some(s) = self.shapes.pop() {
                let shape = self.heap.shape(s);
                let (proto, parent, key) = (shape.proto, shape.parent, shape.key);
                let dict = self.heap.shapes.get_mut(s.0).dict.take();
                if let Some(d) = &dict {
                    for e in &d.entries {
                        if e.0 != GONE {
                            self.key(Key::unpack(e.0));
                        }
                    }
                }
                self.heap.shapes.get_mut(s.0).dict = dict;
                self.obj(proto);
                self.shape(parent);
                if key != GONE {
                    self.key(Key::unpack(key));
                }
            } else {
                return;
            }
        }
    }

    fn object(&mut self, id: ObjId) {
        // Taken out while it is read, because marking needs the heap.
        let o = self.heap.obj_mut(id);
        let shape = o.shape;
        let slots = std::mem::take(&mut o.slots);
        let elems = o.elems.take();
        let kind = std::mem::replace(&mut o.kind, Kind::Ordinary);
        self.shape(shape);
        self.values(&slots);
        match elems.as_deref() {
            Some(Elems::Dense(v)) => self.values(v),
            Some(Elems::Sparse(m)) => m.values().for_each(|v| self.value(v.0)),
            None => {}
        }
        self.kind(id, &kind);
        let o = self.heap.obj_mut(id);
        o.slots = slots;
        o.elems = elems;
        o.kind = kind;
    }

    fn kind(&mut self, id: ObjId, kind: &Kind) {
        match kind {
            Kind::Ordinary
            | Kind::Array
            | Kind::Native(_)
            | Kind::Arguments
            | Kind::Vars
            | Kind::Date(_)
            | Kind::Buffer(_)
            | Kind::Namespace(_) => {}
            Kind::Host(_) => self.hosts.push(id),
            Kind::Function { env, info } => {
                self.env(*env);
                self.info(info);
            }
            Kind::Closure(c) => {
                self.str(c.name);
                self.values(&c.data);
            }
            Kind::Bound(b) => {
                self.obj(b.target);
                self.value(b.this);
                self.values(&b.args);
            }
            Kind::Proxy(p) => {
                self.obj(p.target);
                self.obj(p.handler);
            }
            Kind::Accessor(p) => {
                self.value(p.0);
                self.value(p.1);
            }
            Kind::Error(t) => t.iter().for_each(|t| self.info(&t.info)),
            Kind::Prim(v) => self.value(*v),
            Kind::Mapped(m) => self.env(m.0),
            Kind::RegExp(r) => {
                self.str(r.source);
                self.str(r.flags);
            }
            Kind::Map(t) | Kind::Set(t) => {
                self.table(t);
                if !t.cursors.is_empty() {
                    self.weak.push(id);
                }
            }
            Kind::WeakMap(_) | Kind::WeakSet(_) | Kind::WeakRef(_) => self.weak.push(id),
            Kind::Registry(r) => {
                self.weak.push(id);
                self.value(r.callback);
                r.cells.iter().for_each(|c| self.value(c.held));
                self.values(&r.ready);
            }
            Kind::Promise(p) => p.trace(self),
            Kind::Generator(c) => c.trace(self),
            Kind::Typed(v) | Kind::DataView(v) => self.obj(v.buffer),
            Kind::Iter(i) => i.trace(self),
            Kind::Binding(env, _) => self.env(*env),
            Kind::Fields(f) => {
                for f in f.iter() {
                    match f.key {
                        FieldKey::Public(k) => self.key(k),
                        FieldKey::Private(s) => self.value(Value::sym(s)),
                        // A static block has no name.
                        FieldKey::PrivateMethod(SymId::NONE, ..) => {}
                        FieldKey::PrivateMethod(s, v, _) => {
                            self.value(Value::sym(s));
                            self.value(v);
                        }
                    }
                    self.value(f.init);
                }
            }
        }
    }

    /// The value of a weak map entry stays only while both the map and the key are in use.
    /// A value may lead to the key of another entry, so this repeats until nothing changes.
    pub fn ephemerons(&mut self) {
        loop {
            let mut found = false;
            let mut i = 0;
            while i < self.weak.len() {
                let id = self.weak[i];
                i += 1;
                let Kind::WeakMap(m) = &self.heap.obj(id).kind else {
                    continue;
                };
                let live: Vec<Value> = m
                    .iter()
                    .filter(|(k, v)| self.heap.alive(weak_key(**k)) && !self.heap.alive(**v))
                    .map(|(_, v)| *v)
                    .collect();
                found |= !live.is_empty();
                self.values(&live);
            }
            self.drain();
            if !found {
                return;
            }
        }
    }
}
