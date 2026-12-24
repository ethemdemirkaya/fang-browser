//! `Map`, `Set`, their weak forms, `WeakRef` and `FinalizationRegistry`.

use super::*;
use crate::heap::FIRST_NATIVE_LOOP;
use crate::vm::{Args, Res};

/// The entries of a map or set in the order they were added.
#[derive(Default)]
pub(crate) struct Table {
    /// Removed entries have the key `EMPTY` until there are too many of them.
    pub entries: Vec<(Value, Value)>,
    index: FastMap<u64, u32>,
    /// Loops that are under way. They are told when entries move.
    pub cursors: Vec<Cursor>,
    has_big: bool,
}

pub(crate) struct Cursor {
    /// The iterator object, or nothing for a native loop.
    pub owner: ObjId,
    pub at: usize,
}

impl Table {
    pub fn bytes(&self) -> usize {
        100 + self.entries.capacity() * 16 + self.index.capacity() * 17
    }

    pub fn len(&self) -> usize {
        self.index.len()
    }

    fn remove(&mut self, bits: u64) -> bool {
        let Some(i) = self.index.remove(&bits) else {
            return false;
        };
        self.entries[i as usize] = (Value::EMPTY, Value::EMPTY);
        if self.entries.len() > 16 && self.index.len() * 2 < self.entries.len() {
            self.compact();
        }
        true
    }

    fn compact(&mut self) {
        let mut kept = 0;
        let mut moved = Vec::with_capacity(self.entries.len() + 1);
        for e in &self.entries {
            moved.push(kept);
            if !e.0.is_empty() {
                kept += 1;
            }
        }
        moved.push(kept);
        for c in &mut self.cursors {
            c.at = moved[c.at.min(self.entries.len())];
        }
        self.entries.retain(|e| !e.0.is_empty());
        self.entries.shrink_to_fit();
        for i in self.index.values_mut() {
            *i = moved[*i as usize] as u32;
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.entries.shrink_to_fit();
        self.index = FastMap::default();
        self.cursors.iter_mut().for_each(|c| c.at = 0);
    }

    /// The next entry at or after a place, and the place after it.
    fn from(&self, mut at: usize) -> Option<(Value, Value, usize)> {
        while let Some(&(k, v)) = self.entries.get(at) {
            at += 1;
            if !k.is_empty() {
                return Some((k, v, at));
            }
        }
        None
    }
}

fn table(vm: &Vm, o: ObjId) -> &Table {
    match &vm.heap.obj(o).kind {
        Kind::Map(t) | Kind::Set(t) => t,
        _ => panic!("not a map or set"),
    }
}

fn table_mut(vm: &mut Vm, o: ObjId) -> &mut Table {
    match &mut vm.heap.obj_mut(o).kind {
        Kind::Map(t) | Kind::Set(t) => t,
        _ => panic!("not a map or set"),
    }
}

/// Equal keys get the same value here: strings are interned and -0 is 0.
fn canonical(vm: &mut Vm, o: ObjId, k: Value) -> Value {
    match k.unpack() {
        Unpacked::Str(s) => Value::str(vm.heap.atomize(s)),
        Unpacked::Double(0.0) => Value::int(0),
        Unpacked::Big(b) => {
            let t = table(vm, o);
            if !t.has_big {
                return k;
            }
            let b = vm.heap.get_big(b);
            let same = |e: &&(Value, Value)| {
                e.0.as_big()
                    .is_some_and(|x| vm.heap.get_big(x).cmp(b).is_eq())
            };
            t.entries.iter().find(same).map_or(k, |e| e.0)
        }
        _ => k,
    }
}

pub(crate) fn map_get(vm: &mut Vm, o: ObjId, k: Value) -> Value {
    let k = canonical(vm, o, k);
    let t = table(vm, o);
    t.index
        .get(&k.bits())
        .map_or(Value::UNDEFINED, |&i| t.entries[i as usize].1)
}

pub(crate) fn map_has(vm: &mut Vm, o: ObjId, k: Value) -> bool {
    let k = canonical(vm, o, k);
    table(vm, o).index.contains_key(&k.bits())
}

pub(crate) fn map_set(vm: &mut Vm, o: ObjId, k: Value, v: Value) {
    let k = canonical(vm, o, k);
    let t = table_mut(vm, o);
    if let Some(&i) = t.index.get(&k.bits()) {
        t.entries[i as usize].1 = v;
        return;
    }
    let before = t.bytes();
    t.has_big |= k.as_big().is_some();
    t.index.insert(k.bits(), t.entries.len() as u32);
    t.entries.push((k, v));
    let more = t.bytes() - before;
    vm.heap.bytes += more;
}

pub(crate) fn map_delete(vm: &mut Vm, o: ObjId, k: Value) -> bool {
    let k = canonical(vm, o, k);
    table_mut(vm, o).remove(k.bits())
}

pub(crate) fn entries(vm: &Vm, o: ObjId) -> Vec<(Value, Value)> {
    table(vm, o)
        .entries
        .iter()
        .filter(|e| !e.0.is_empty())
        .copied()
        .collect()
}

/// Remembers where an iterator is.
pub(crate) fn add_cursor(vm: &mut Vm, o: ObjId, owner: ObjId) {
    table_mut(vm, o).cursors.push(Cursor { owner, at: 0 });
}

/// The next entry for an iterator.
pub(crate) fn step(vm: &mut Vm, o: ObjId, owner: ObjId) -> Option<(Value, Value)> {
    let t = table_mut(vm, o);
    let c = t.cursors.iter().rposition(|c| c.owner == owner)?;
    match t.from(t.cursors[c].at) {
        Some((k, v, at)) => {
            t.cursors[c].at = at;
            Some((k, v))
        }
        None => {
            t.cursors.swap_remove(c);
            None
        }
    }
}

/// Calls `f` for each entry, also for those added meanwhile.
fn each(vm: &mut Vm, o: ObjId, mut f: impl FnMut(&mut Vm, Value, Value) -> Res<bool>) -> Res<()> {
    // A loop of native code has no iterator object, so it gets a number that no object has.
    let t = table_mut(vm, o);
    let inner = t.cursors.iter().map(|c| c.owner.0).max();
    let owner = ObjId(inner.map_or(0, |i| i + 1).max(FIRST_NATIVE_LOOP));
    t.cursors.push(Cursor { owner, at: 0 });
    let r = loop {
        let t = table_mut(vm, o);
        let Some(c) = t.cursors.iter().rposition(|c| c.owner == owner) else {
            break Ok(());
        };
        let Some((k, v, at)) = t.from(t.cursors[c].at) else {
            break Ok(());
        };
        t.cursors[c].at = at;
        match f(vm, k, v) {
            Ok(true) => {}
            Ok(false) => break Ok(()),
            Err(e) => break Err(e),
        }
        if let Err(e) = vm.tick(1) {
            break Err(e);
        }
    };
    let t = table_mut(vm, o);
    if let Some(c) = t.cursors.iter().rposition(|c| c.owner == owner) {
        t.cursors.swap_remove(c);
    }
    r
}

fn is_map(vm: &Vm, v: Value) -> Option<ObjId> {
    v.as_obj()
        .filter(|&o| matches!(vm.heap.obj(o).kind, Kind::Map(_)))
}

fn is_set(vm: &Vm, v: Value) -> Option<ObjId> {
    v.as_obj()
        .filter(|&o| matches!(vm.heap.obj(o).kind, Kind::Set(_)))
}

fn this_map(vm: &mut Vm, a: &Args) -> Res<ObjId> {
    match is_map(vm, a.this) {
        Some(o) => Ok(o),
        None => vm.type_error("this is not a Map"),
    }
}

fn this_set(vm: &mut Vm, a: &Args) -> Res<ObjId> {
    match is_set(vm, a.this) {
        Some(o) => Ok(o),
        None => vm.type_error("this is not a Set"),
    }
}

pub(crate) const MAP: NativeDef = ctor("Map", 0, |vm, a| {
    build(
        vm,
        a,
        "Map",
        |i| i.map_proto,
        || Kind::Map(Box::default()),
        true,
        |vm, o, k, v| {
            map_set(vm, o, k, v);
            Ok(())
        },
    )
});
pub(crate) const SET: NativeDef = ctor("Set", 0, |vm, a| {
    build(
        vm,
        a,
        "Set",
        |i| i.set_proto,
        || Kind::Set(Box::default()),
        false,
        |vm, o, k, v| {
            map_set(vm, o, k, v);
            Ok(())
        },
    )
});
pub(crate) const WEAK_MAP: NativeDef = ctor("WeakMap", 0, |vm, a| {
    build(
        vm,
        a,
        "WeakMap",
        |i| i.weak_map_proto,
        || Kind::WeakMap(Box::default()),
        true,
        weak_set,
    )
});
pub(crate) const WEAK_SET: NativeDef = ctor("WeakSet", 0, |vm, a| {
    build(
        vm,
        a,
        "WeakSet",
        |i| i.weak_set_proto,
        || Kind::WeakSet(Box::default()),
        false,
        weak_set,
    )
});

fn build(
    vm: &mut Vm,
    a: &Args,
    name: &str,
    proto: ObjRef,
    kind: fn() -> Kind,
    pairs: bool,
    add: fn(&mut Vm, ObjId, Value, Value) -> Res<()>,
) -> Res<Value> {
    if a.new_target.is_undefined() {
        return vm.type_error(&format!("{name} needs new"));
    }
    let p = vm.proto_for(a.new_target, proto)?;
    let o = vm.object_of(p, kind());
    let from = vm.arg(a, 0);
    if from.is_nullish() {
        return Ok(Value::obj(o));
    }
    let key = Key::Str(if pairs { vm.names.set } else { vm.names.add });
    let adder = vm.get(o, key)?;
    if !vm.is_callable(adder) {
        return vm.type_error("the method that adds entries is not a function");
    }
    // Nobody has replaced `add` or `set` in most cases, so there is no need to call it.
    let own = proto(&vm.intr);
    let wanted = if pairs { "set" } else { "add" };
    let native = p == own
        && adder
            .as_obj()
            .is_some_and(|f| matches!(vm.heap.obj(f).kind, Kind::Native(d) if d.name == wanted));
    vm.for_each_of(from, |vm, e| {
        let (k, v) = if pairs {
            let Some(e) = e.as_obj() else {
                return vm.type_error("an entry is not an object");
            };
            (vm.get(e, Key::Index(0))?, vm.get(e, Key::Index(1))?)
        } else {
            (e, e)
        };
        if native {
            return add(vm, o, k, v);
        }
        let both = [k, v];
        vm.call(adder, Value::obj(o), if pairs { &both } else { &both[..1] })?;
        Ok(())
    })?;
    Ok(Value::obj(o))
}

pub(crate) const MAP_STATICS: &[Item] = &[
    prototype(|i| i.map_proto),
    SPECIES,
    m("groupBy", 2, |vm, a| {
        let all = object::groups(vm, a, false)?;
        let o = vm.object_of(vm.intr.map_proto, Kind::Map(Box::default()));
        for (k, v) in all {
            map_set(vm, o, k, Value::obj(v));
        }
        Ok(Value::obj(o))
    }),
];

pub(crate) const MAP_PROTO: &[Item] = &[
    constructor(|i| i.map_ctor),
    m("get", 1, |vm, a| {
        let o = this_map(vm, a)?;
        let k = vm.arg(a, 0);
        Ok(map_get(vm, o, k))
    }),
    m("set", 2, |vm, a| {
        let o = this_map(vm, a)?;
        let (k, v) = (vm.arg(a, 0), vm.arg(a, 1));
        map_set(vm, o, k, v);
        Ok(a.this)
    }),
    m("has", 1, |vm, a| {
        let o = this_map(vm, a)?;
        let k = vm.arg(a, 0);
        Ok(Value::bool(map_has(vm, o, k)))
    }),
    m("delete", 1, |vm, a| {
        let o = this_map(vm, a)?;
        let k = vm.arg(a, 0);
        Ok(Value::bool(map_delete(vm, o, k)))
    }),
    m("clear", 0, |vm, a| {
        let o = this_map(vm, a)?;
        table_mut(vm, o).clear();
        Ok(Value::UNDEFINED)
    }),
    m("entries", 0, |vm, a| {
        let o = this_map(vm, a)?;
        Ok(iterator::over_table(vm, o, 2))
    }),
    m("forEach", 1, |vm, a| {
        let o = this_map(vm, a)?;
        for_each(vm, a, o)
    }),
    m("keys", 0, |vm, a| {
        let o = this_map(vm, a)?;
        Ok(iterator::over_table(vm, o, 0))
    }),
    getter("size", "get size", |vm, a| {
        let o = this_map(vm, a)?;
        Ok(Value::num(table(vm, o).len() as f64))
    }),
    m("values", 0, |vm, a| {
        let o = this_map(vm, a)?;
        Ok(iterator::over_table(vm, o, 1))
    }),
    m("getOrInsert", 2, |vm, a| {
        let o = this_map(vm, a)?;
        let k = vm.arg(a, 0);
        if map_has(vm, o, k) {
            return Ok(map_get(vm, o, k));
        }
        let v = vm.arg(a, 1);
        map_set(vm, o, k, v);
        Ok(v)
    }),
    m("getOrInsertComputed", 2, |vm, a| {
        let o = this_map(vm, a)?;
        let f = vm.arg(a, 1);
        if !vm.is_callable(f) {
            return vm.type_error("the second argument is not a function");
        }
        let k = vm.arg(a, 0);
        if map_has(vm, o, k) {
            return Ok(map_get(vm, o, k));
        }
        let k = canonical(vm, o, k);
        let v = vm.call(f, Value::UNDEFINED, &[k])?;
        map_set(vm, o, k, v);
        Ok(v)
    }),
    tag("Map"),
    Item::Alias(Name::Sym(|s| s.iterator), "entries"),
];

fn for_each(vm: &mut Vm, a: &Args, o: ObjId) -> Res<Value> {
    let (f, this) = (vm.arg(a, 0), vm.arg(a, 1));
    if !vm.is_callable(f) {
        return vm.type_error("the argument of forEach is not a function");
    }
    each(vm, o, |vm, k, v| {
        let held = vm.temp.len();
        vm.call(f, this, &[v, k, Value::obj(o)])?;
        vm.temp.truncate(held);
        Ok(true)
    })?;
    Ok(Value::UNDEFINED)
}

pub(crate) const SET_PROTO: &[Item] = &[
    constructor(|i| i.set_ctor),
    m("has", 1, |vm, a| {
        let o = this_set(vm, a)?;
        let k = vm.arg(a, 0);
        Ok(Value::bool(map_has(vm, o, k)))
    }),
    m("add", 1, |vm, a| {
        let o = this_set(vm, a)?;
        let k = canonical(vm, o, vm.arg(a, 0));
        map_set(vm, o, k, k);
        Ok(a.this)
    }),
    m("delete", 1, |vm, a| {
        let o = this_set(vm, a)?;
        let k = vm.arg(a, 0);
        Ok(Value::bool(map_delete(vm, o, k)))
    }),
    m("clear", 0, |vm, a| {
        let o = this_set(vm, a)?;
        table_mut(vm, o).clear();
        Ok(Value::UNDEFINED)
    }),
    m("entries", 0, |vm, a| {
        let o = this_set(vm, a)?;
        Ok(iterator::over_table(vm, o, 2))
    }),
    m("forEach", 1, |vm, a| {
        let o = this_set(vm, a)?;
        for_each(vm, a, o)
    }),
    getter("size", "get size", |vm, a| {
        let o = this_set(vm, a)?;
        Ok(Value::num(table(vm, o).len() as f64))
    }),
    m("values", 0, |vm, a| {
        let o = this_set(vm, a)?;
        Ok(iterator::over_table(vm, o, 0))
    }),
    Item::Alias(Name::Text("keys"), "values"),
    Item::Alias(Name::Sym(|s| s.iterator), "values"),
    m("union", 1, union),
    m("intersection", 1, |vm, a| pick(vm, a, true)),
    m("difference", 1, |vm, a| pick(vm, a, false)),
    m("symmetricDifference", 1, symmetric),
    m("isSubsetOf", 1, is_subset),
    m("isSupersetOf", 1, |vm, a| test_other(vm, a, true)),
    m("isDisjointFrom", 1, is_disjoint),
    tag("Set"),
];

/// Something like a set: `GetSetRecord`.
struct Like {
    object: Value,
    size: f64,
    has: Value,
    keys: Value,
}

fn like(vm: &mut Vm, a: &Args) -> Res<Like> {
    let object = vm.arg(a, 0);
    let Some(o) = object.as_obj() else {
        return vm.type_error("the argument is not like a set");
    };
    let size = vm.get(o, Key::Str(vm.names.size))?;
    let n = vm.to_number(size)?;
    if n.is_nan() {
        return vm.type_error("the size is not a number");
    }
    let size = vm.to_integer(Value::num(n))?;
    if size < 0.0 {
        return vm.range_error("the size is negative");
    }
    let has = vm.get(o, Key::Str(vm.names.has))?;
    if !vm.is_callable(has) {
        return vm.type_error("has is not a function");
    }
    let keys = vm.get(o, Key::Str(vm.names.keys))?;
    if !vm.is_callable(keys) {
        return vm.type_error("keys is not a function");
    }
    Ok(Like {
        object,
        size,
        has,
        keys,
    })
}

impl Like {
    fn has(&self, vm: &mut Vm, k: Value) -> Res<bool> {
        let r = vm.call(self.has, self.object, &[k])?;
        Ok(vm.to_bool(r))
    }

    /// Goes through the keys until `f` gives false.
    fn each(&self, vm: &mut Vm, f: impl FnMut(&mut Vm, Value) -> Res<bool>) -> Res<()> {
        self.each_after(vm, |_| (), f)
    }

    /// The same, but does something before the first value.
    fn each_after(
        &self,
        vm: &mut Vm,
        ready: impl FnOnce(&mut Vm),
        mut f: impl FnMut(&mut Vm, Value) -> Res<bool>,
    ) -> Res<()> {
        let iter = vm.call(self.keys, self.object, &[])?;
        let Some(i) = iter.as_obj() else {
            return vm.type_error("keys did not give an iterator");
        };
        let next = vm.get(i, Key::Str(vm.names.next))?;
        ready(vm);
        loop {
            let v = vm.iter_next(iter, next)?;
            if v.is_empty() {
                return Ok(());
            }
            if !f(vm, v)? {
                return vm.iter_return(iter);
            }
        }
    }
}

fn copy(vm: &mut Vm, o: ObjId) -> ObjId {
    let new = vm.object_of(vm.intr.set_proto, Kind::Set(Box::default()));
    fill_from(vm, new, o);
    new
}

fn fill_from(vm: &mut Vm, new: ObjId, o: ObjId) {
    for (k, _) in entries(vm, o) {
        map_set(vm, new, k, k);
    }
}

fn union(vm: &mut Vm, a: &Args) -> Res<Value> {
    let o = this_set(vm, a)?;
    let other = like(vm, a)?;
    let mut extra = Vec::new();
    let new = vm.object_of(vm.intr.set_proto, Kind::Set(Box::default()));
    other.each_after(
        vm,
        |vm| fill_from(vm, new, o),
        |vm, v| {
            vm.hold(v);
            extra.push(v);
            Ok(true)
        },
    )?;
    for k in extra {
        let k = canonical(vm, new, k);
        map_set(vm, new, k, k);
    }
    Ok(Value::obj(new))
}

/// `intersection` and `difference`: entries that are, or are not, in the other set.
fn pick(vm: &mut Vm, a: &Args, both: bool) -> Res<Value> {
    let o = this_set(vm, a)?;
    let other = like(vm, a)?;
    let small = table(vm, o).len() as f64 <= other.size;
    if both {
        let new = vm.object_of(vm.intr.set_proto, Kind::Set(Box::default()));
        if small {
            each(vm, o, |vm, k, _| {
                if other.has(vm, k)? {
                    map_set(vm, new, k, k);
                }
                Ok(true)
            })?;
        } else {
            other.each(vm, |vm, k| {
                if map_has(vm, o, k) {
                    let k = canonical(vm, new, k);
                    map_set(vm, new, k, k);
                }
                Ok(true)
            })?;
        }
        return Ok(Value::obj(new));
    }
    let new = copy(vm, o);
    if small {
        // What `has` does to this set does not matter any more.
        let all = entries(vm, o);
        vm.temp.extend(all.iter().map(|e| e.0));
        for (k, _) in all {
            if other.has(vm, k)? {
                map_delete(vm, new, k);
            }
            vm.tick(1)?;
        }
    } else {
        other.each(vm, |vm, k| {
            map_delete(vm, new, k);
            Ok(true)
        })?;
    }
    Ok(Value::obj(new))
}

fn symmetric(vm: &mut Vm, a: &Args) -> Res<Value> {
    let o = this_set(vm, a)?;
    let other = like(vm, a)?;
    let new = vm.object_of(vm.intr.set_proto, Kind::Set(Box::default()));
    other.each_after(
        vm,
        |vm| fill_from(vm, new, o),
        |vm, k| {
            let k = canonical(vm, new, k);
            if map_has(vm, o, k) {
                map_delete(vm, new, k);
            } else {
                map_set(vm, new, k, k);
            }
            Ok(true)
        },
    )?;
    Ok(Value::obj(new))
}

fn is_subset(vm: &mut Vm, a: &Args) -> Res<Value> {
    let o = this_set(vm, a)?;
    let other = like(vm, a)?;
    if table(vm, o).len() as f64 > other.size {
        return Ok(Value::FALSE);
    }
    let mut ok = true;
    each(vm, o, |vm, k, _| {
        ok = other.has(vm, k)?;
        Ok(ok)
    })?;
    Ok(Value::bool(ok))
}

/// Is every key of the other set in this one (`wanted`), or none?
fn test_other(vm: &mut Vm, a: &Args, wanted: bool) -> Res<Value> {
    let o = this_set(vm, a)?;
    let other = like(vm, a)?;
    if wanted && (table(vm, o).len() as f64) < other.size {
        return Ok(Value::FALSE);
    }
    let mut ok = true;
    other.each(vm, |vm, k| {
        ok = map_has(vm, o, k) == wanted;
        Ok(ok)
    })?;
    Ok(Value::bool(ok))
}

fn is_disjoint(vm: &mut Vm, a: &Args) -> Res<Value> {
    let o = this_set(vm, a)?;
    let other = like(vm, a)?;
    let mut ok = true;
    if table(vm, o).len() as f64 <= other.size {
        each(vm, o, |vm, k, _| {
            ok = !other.has(vm, k)?;
            Ok(ok)
        })?;
    } else {
        other.each(vm, |vm, k| {
            ok = !map_has(vm, o, k);
            Ok(ok)
        })?;
    }
    Ok(Value::bool(ok))
}

// Weak collections

/// Objects and symbols that are not registered can be held weakly.
fn can_be_weak(vm: &Vm, v: Value) -> bool {
    v.is_obj() || v.as_sym().is_some_and(|s| !vm.heap.sym(s).shared)
}

fn weak(vm: &mut Vm, a: &Args, map: bool) -> Res<ObjId> {
    let ok = a.this.as_obj().filter(|&o| match vm.heap.obj(o).kind {
        Kind::WeakMap(_) => map,
        Kind::WeakSet(_) => !map,
        _ => false,
    });
    match ok {
        Some(o) => Ok(o),
        None => vm.type_error("this is not a weak collection of the right kind"),
    }
}

fn weak_table(vm: &mut Vm, o: ObjId) -> &mut FastMap<u64, Value> {
    match &mut vm.heap.obj_mut(o).kind {
        Kind::WeakMap(t) | Kind::WeakSet(t) => t,
        _ => panic!("not a weak collection"),
    }
}

fn weak_set(vm: &mut Vm, o: ObjId, k: Value, v: Value) -> Res<()> {
    if !can_be_weak(vm, k) {
        return vm.type_error("this value cannot be held weakly");
    }
    let is_set = matches!(vm.heap.obj(o).kind, Kind::WeakSet(_));
    let t = weak_table(vm, o);
    let before = t.capacity();
    t.insert(k.bits(), if is_set { Value::TRUE } else { v });
    let more = (t.capacity() - before) * 17;
    vm.heap.bytes += more;
    Ok(())
}

fn weak_has(vm: &mut Vm, a: &Args, map: bool) -> Res<Value> {
    let o = weak(vm, a, map)?;
    let k = vm.arg(a, 0);
    Ok(Value::bool(weak_table(vm, o).contains_key(&k.bits())))
}

fn weak_delete(vm: &mut Vm, a: &Args, map: bool) -> Res<Value> {
    let o = weak(vm, a, map)?;
    let k = vm.arg(a, 0);
    Ok(Value::bool(weak_table(vm, o).remove(&k.bits()).is_some()))
}

pub(crate) const WEAK_MAP_PROTO: &[Item] = &[
    constructor(|i| i.weak_map_ctor),
    m("delete", 1, |vm, a| weak_delete(vm, a, true)),
    m("get", 1, |vm, a| {
        let o = weak(vm, a, true)?;
        let k = vm.arg(a, 0);
        Ok(weak_table(vm, o)
            .get(&k.bits())
            .copied()
            .unwrap_or(Value::UNDEFINED))
    }),
    m("set", 2, |vm, a| {
        let o = weak(vm, a, true)?;
        let (k, v) = (vm.arg(a, 0), vm.arg(a, 1));
        weak_set(vm, o, k, v)?;
        Ok(a.this)
    }),
    m("has", 1, |vm, a| weak_has(vm, a, true)),
    m("getOrInsert", 2, |vm, a| {
        let o = weak(vm, a, true)?;
        let (k, v) = (vm.arg(a, 0), vm.arg(a, 1));
        if let Some(&old) = weak_table(vm, o).get(&k.bits()) {
            return Ok(old);
        }
        weak_set(vm, o, k, v)?;
        Ok(v)
    }),
    m("getOrInsertComputed", 2, |vm, a| {
        let o = weak(vm, a, true)?;
        let (k, f) = (vm.arg(a, 0), vm.arg(a, 1));
        if !can_be_weak(vm, k) {
            return vm.type_error("this value cannot be held weakly");
        }
        if !vm.is_callable(f) {
            return vm.type_error("the second argument is not a function");
        }
        if let Some(&old) = weak_table(vm, o).get(&k.bits()) {
            return Ok(old);
        }
        let v = vm.call(f, Value::UNDEFINED, &[k])?;
        weak_set(vm, o, k, v)?;
        Ok(v)
    }),
    tag("WeakMap"),
];

pub(crate) const WEAK_SET_PROTO: &[Item] = &[
    constructor(|i| i.weak_set_ctor),
    m("delete", 1, |vm, a| weak_delete(vm, a, false)),
    m("has", 1, |vm, a| weak_has(vm, a, false)),
    m("add", 1, |vm, a| {
        let o = weak(vm, a, false)?;
        let k = vm.arg(a, 0);
        weak_set(vm, o, k, k)?;
        Ok(a.this)
    }),
    tag("WeakSet"),
];

pub(crate) const WEAK_REF: NativeDef = ctor("WeakRef", 1, |vm, a| {
    if a.new_target.is_undefined() {
        return vm.type_error("WeakRef needs new");
    }
    let v = vm.arg(a, 0);
    if !can_be_weak(vm, v) {
        return vm.type_error("this value cannot be held weakly");
    }
    let p = vm.proto_for(a.new_target, |i| i.weak_ref_proto)?;
    Ok(Value::obj(vm.object_of(p, Kind::WeakRef(v))))
});

pub(crate) const WEAK_REF_PROTO: &[Item] = &[
    constructor(|i| i.weak_ref_ctor),
    m("deref", 0, |vm, a| {
        match a.this.as_obj().map(|o| &vm.heap.obj(o).kind) {
            // The value is held by the caller from now on. The next collection comes only
            // between two instructions, and then the script has it on its stack.
            Some(Kind::WeakRef(v)) => Ok(*v),
            _ => vm.type_error("this is not a WeakRef"),
        }
    }),
    tag("WeakRef"),
];

pub(crate) struct Registry {
    pub callback: Value,
    pub cells: Vec<Cell>,
    /// What the callback has to be told.
    pub ready: Vec<Value>,
}

pub(crate) struct Cell {
    pub target: Value,
    pub held: Value,
    /// `EMPTY` if there is none.
    pub token: Value,
}

pub(crate) const REGISTRY: NativeDef = ctor("FinalizationRegistry", 1, |vm, a| {
    if a.new_target.is_undefined() {
        return vm.type_error("FinalizationRegistry needs new");
    }
    let callback = vm.arg(a, 0);
    if !vm.is_callable(callback) {
        return vm.type_error("the callback is not a function");
    }
    let p = vm.proto_for(a.new_target, |i| i.registry_proto)?;
    let r = Registry {
        callback,
        cells: Vec::new(),
        ready: Vec::new(),
    };
    Ok(Value::obj(vm.object_of(p, Kind::Registry(Box::new(r)))))
});

fn registry<'a>(vm: &'a mut Vm, a: &Args) -> Res<&'a mut Registry> {
    let ok = a
        .this
        .as_obj()
        .filter(|&o| matches!(vm.heap.obj(o).kind, Kind::Registry(_)));
    let Some(o) = ok else {
        return vm.type_error("this is not a FinalizationRegistry");
    };
    match &mut vm.heap.obj_mut(o).kind {
        Kind::Registry(r) => Ok(r),
        _ => unreachable!(),
    }
}

pub(crate) const REGISTRY_PROTO: &[Item] = &[
    constructor(|i| i.registry_ctor),
    m("register", 2, |vm, a| {
        registry(vm, a)?;
        let (target, held, token) = (vm.arg(a, 0), vm.arg(a, 1), vm.arg(a, 2));
        if !can_be_weak(vm, target) {
            return vm.type_error("the target cannot be held weakly");
        }
        if vm.same_value(target, held) {
            return vm.type_error("the target and the held value are the same");
        }
        let token = if can_be_weak(vm, token) {
            token
        } else if token.is_undefined() {
            Value::EMPTY
        } else {
            return vm.type_error("the token cannot be held weakly");
        };
        registry(vm, a)?.cells.push(Cell {
            target,
            held,
            token,
        });
        vm.heap.bytes += 24;
        Ok(Value::UNDEFINED)
    }),
    m("unregister", 1, |vm, a| {
        registry(vm, a)?;
        let token = vm.arg(a, 0);
        if !can_be_weak(vm, token) {
            return vm.type_error("the token cannot be held weakly");
        }
        let r = registry(vm, a)?;
        let before = r.cells.len();
        r.cells.retain(|c| c.token != token);
        Ok(Value::bool(r.cells.len() != before))
    }),
    tag("FinalizationRegistry"),
];
