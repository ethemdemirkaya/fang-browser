//! Reading, writing and defining properties, with the rules of special objects.

use crate::builtins::function::THROWER;
use crate::builtins::{proxy, typed};
use crate::code::{FnKind, Ic};
use crate::module;
use crate::object::*;
use crate::string::Text;
use crate::value::*;
use crate::vm::{Res, Vm};

/// A property an object has itself. With `ACCESSOR` the value is the pair of functions.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Own {
    pub value: Value,
    pub attrs: u8,
}

/// What `defineProperty` was asked to do. Missing parts stay as they are.
#[derive(Clone, Copy, Default)]
pub(crate) struct Desc {
    pub value: Option<Value>,
    pub get: Option<Value>,
    pub set: Option<Value>,
    /// Which attributes are given, and their values.
    pub mask: u8,
    pub attrs: u8,
}

impl Desc {
    pub fn data(value: Value, attrs: u8) -> Desc {
        Desc {
            value: Some(value),
            get: None,
            set: None,
            mask: attr::ALL,
            attrs,
        }
    }

    pub fn is_accessor(&self) -> bool {
        self.get.is_some() || self.set.is_some()
    }

    pub fn is_data(&self) -> bool {
        self.value.is_some() || self.mask & attr::W != 0
    }
}

/// Holes up to this size are kept in a dense array.
const MAX_GAP: usize = 1024;

/// Layout numbers for remembered places on strings and numbers.
pub(crate) const STRING_SHAPE: u32 = u32::MAX;
pub(crate) const NUMBER_SHAPE: u32 = u32::MAX - 1;

impl Vm {
    // Keys

    /// `ToPropertyKey`.
    pub fn to_key(&mut self, v: Value) -> Res<Key> {
        match v.unpack() {
            Unpacked::Int(i) if i >= 0 => Ok(Key::Index(i as u32)),
            Unpacked::Str(s) => {
                let key = self.heap.key_of(s);
                Ok(if key == Key::Str(s) {
                    key
                } else {
                    self.hold_key(key)
                })
            }
            Unpacked::Sym(s) => Ok(Key::Sym(s)),
            Unpacked::Obj(_) => {
                let p = self.to_primitive(v, crate::convert::Hint::String)?;
                self.to_key(p)
            }
            _ => {
                let s = self.to_string(v)?;
                let key = self.heap.key_of(s);
                Ok(self.hold_key(key))
            }
        }
    }

    /// Keeps the text of a new key until the native function ends. The first thing that is
    /// done with it can be a trap of a proxy, which can run long enough for a collection.
    pub(crate) fn hold_key(&mut self, k: Key) -> Key {
        if let Key::Str(s) = k {
            self.temp.push(Value::str(s));
        }
        k
    }

    /// The value of a key: a string or a symbol.
    pub fn key_value(&mut self, k: Key) -> Value {
        match k {
            Key::Index(i) => {
                let s = self.heap.str(&i.to_string());
                self.hold(Value::str(s))
            }
            Key::Str(s) => Value::str(s),
            Key::Sym(s) => Value::sym(s),
        }
    }

    pub fn key_text(&mut self, k: Key) -> String {
        match k {
            Key::Index(i) => i.to_string(),
            Key::Str(s) => self.heap.text(s).to_rust(),
            Key::Sym(s) => {
                let t = self.heap.sym(s).text;
                let t = t
                    .as_str()
                    .map_or(String::new(), |t| self.heap.flat(t).to_rust());
                format!("Symbol({t})")
            }
        }
    }

    // Own properties

    pub(crate) fn accessor(&self, v: Value) -> (Value, Value) {
        match v.as_obj().map(|o| &self.heap.obj(o).kind) {
            Some(Kind::Accessor(p)) => **p,
            _ => (Value::UNDEFINED, Value::UNDEFINED),
        }
    }

    pub(crate) fn make_accessor(&mut self, get: Value, set: Value) -> Value {
        Value::obj(self.object_of(ObjId::NONE, Kind::Accessor(Box::new((get, set)))))
    }

    /// Makes `name`, `length` and `prototype` of a function.
    #[inline(never)]
    fn materialize(&mut self, id: ObjId) {
        let o = self.heap.obj_mut(id);
        o.flags &= !flag::LAZY;
        let n = self.names;
        let (len, name, ctor, is_gen) = match &o.kind {
            Kind::Function { info, .. } => {
                let kind = info.pre.kind;
                let (len, name) = (info.pre.length, info.name.get());
                let prefix = match kind {
                    FnKind::Getter => "get ",
                    FnKind::Setter => "set ",
                    _ => "",
                };
                let ctor = if info.is_ctor() {
                    if info.is_class() { 2 } else { 1 }
                } else {
                    0
                };
                let is_gen = info.pre.is_gen as u8 + (info.pre.is_gen && info.pre.is_async) as u8;
                let name = if name.is_none() {
                    self.heap.empty
                } else {
                    name
                };
                let name = if prefix.is_empty() {
                    name
                } else {
                    let text = format!("{prefix}{}", self.heap.text(name).to_rust());
                    self.heap.str(&text)
                };
                (len, name, ctor, is_gen)
            }
            Kind::Native(d) => {
                let d = *d;
                (d.len as u32, self.heap.intern(d.name), 0, 0)
            }
            Kind::Closure(c) => (c.def.len as u32, c.name, 0, 0),
            _ => return crate::builtins::fill(self, id),
        };
        self.temp.push(Value::str(name));
        // The function that only throws must be the same for all time.
        let is_thrower =
            matches!(self.heap.obj(id).kind, Kind::Native(d) if std::ptr::eq(d, &THROWER));
        let attrs = if is_thrower { 0 } else { attr::C };
        self.heap
            .add_prop(id, Key::Str(n.length), Value::num(len as f64), attrs);
        self.heap
            .add_prop(id, Key::Str(n.name), Value::str(name), attrs);
        if is_gen > 0 {
            let p = if is_gen == 1 {
                self.intr.generator_proto
            } else {
                self.intr.async_generator_proto
            };
            let p = self.object_of(p, Kind::Ordinary);
            self.heap
                .add_prop(id, Key::Str(n.prototype), Value::obj(p), attr::W);
        } else if ctor > 0 {
            let p = self.object();
            self.heap
                .add_prop(p, Key::Str(n.constructor), Value::obj(id), attr::HIDDEN);
            self.heap.add_prop(
                id,
                Key::Str(n.prototype),
                Value::obj(p),
                if ctor == 1 { attr::W } else { 0 },
            );
        }
        crate::builtins::fill(self, id);
    }

    /// Attributes of the elements of a dense array.
    fn elem_attrs(o: &Object) -> u8 {
        if o.has(flag::FROZEN) {
            attr::E
        } else if o.has(flag::SEALED) {
            attr::E | attr::W
        } else {
            attr::ALL
        }
    }

    /// An own property of any object but a proxy. Nothing can go wrong, except for the
    /// exports of a module that are not ready.
    pub(crate) fn own_plain(&mut self, id: ObjId, key: Key) -> Res<Option<Own>> {
        if self.heap.obj(id).has(flag::LAZY) {
            self.materialize(id);
        }
        let o = self.heap.obj(id);
        match (&o.kind, key) {
            (Kind::Typed(_), Key::Index(i)) => {
                return Ok(typed::get_elem(self, id, i as usize).map(|value| Own {
                    value,
                    attrs: attr::ALL,
                }));
            }
            (Kind::Typed(_), Key::Str(s)) if typed::is_numeric(self.heap.text(s)) => {
                return Ok(None);
            }
            (Kind::Mapped(m), Key::Index(i)) => {
                if let Some(Some(slot)) = m.1.get(i as usize) {
                    let value = self.heap.get_env(m.0).vars[*slot as usize];
                    if let Some(mut own) = self.elem(id, i) {
                        own.value = value;
                        return Ok(Some(own));
                    }
                }
            }
            (Kind::Prim(v), _) => {
                if let Some(s) = v.as_str()
                    && let Some(value) = self.string_prop(s, key)
                {
                    return Ok(Some(value));
                }
            }
            (Kind::Array, Key::Str(s)) if s == self.names.length => {
                let attrs = if o.has(flag::FIXED_LENGTH) {
                    0
                } else {
                    attr::W
                };
                return Ok(Some(Own {
                    value: Value::num(o.length as f64),
                    attrs,
                }));
            }
            (Kind::Namespace(m), Key::Str(_) | Key::Index(_)) => {
                let m = *m;
                return module::namespace_get(self, m, key);
            }
            (Kind::Host(h), _) => {
                let (class, host_id) = (h.class, h.id);
                if let Some(f) = class.get
                    && let Some(value) = f(self, host_id, key)?
                {
                    return Ok(Some(Own {
                        value,
                        attrs: attr::ALL,
                    }));
                }
            }
            _ => {}
        }
        Ok(self.own_stored(id, key))
    }

    /// A property that is really stored in the object.
    #[inline]
    pub(crate) fn own_stored(&mut self, id: ObjId, key: Key) -> Option<Own> {
        if let Key::Index(i) = key {
            return self.elem(id, i);
        }
        let shape = self.heap.obj(id).shape;
        let p = self.heap.find(shape, key)?;
        Some(Own {
            value: self.heap.obj(id).slots[p.slot as usize],
            attrs: p.attrs,
        })
    }

    pub(crate) fn elem(&self, id: ObjId, i: u32) -> Option<Own> {
        let o = self.heap.obj(id);
        match o.elems.as_deref()? {
            Elems::Dense(v) => {
                let value = *v.get(i as usize)?;
                if value.is_empty() {
                    None
                } else {
                    Some(Own {
                        value,
                        attrs: Vm::elem_attrs(o),
                    })
                }
            }
            Elems::Sparse(m) => m.get(&i).map(|&(value, attrs)| Own { value, attrs }),
        }
    }

    pub(crate) fn string_prop(&mut self, s: StrId, key: Key) -> Option<Own> {
        match key {
            Key::Index(i) => {
                if i as usize >= self.heap.str_len(s) {
                    return None;
                }
                let u = self.heap.flat(s).at(i as usize);
                let value = Value::str(self.heap.unit(u));
                Some(Own {
                    value,
                    attrs: attr::E,
                })
            }
            Key::Str(k) if k == self.names.length => Some(Own {
                value: Value::num(self.heap.str_len(s) as f64),
                attrs: 0,
            }),
            _ => None,
        }
    }

    pub(crate) fn get_own(&mut self, id: ObjId, key: Key) -> Res<Option<Own>> {
        if let Kind::Proxy(_) = self.heap.obj(id).kind {
            return proxy::get_own(self, id, key);
        }
        self.own_plain(id, key)
    }

    pub(crate) fn proto_of(&mut self, id: ObjId) -> Res<ObjId> {
        if let Kind::Proxy(_) = self.heap.obj(id).kind {
            return proxy::get_proto(self, id);
        }
        Ok(self.heap.proto(id))
    }

    /// Changes the prototype. Gives false if that is not allowed.
    pub(crate) fn set_proto_of(&mut self, id: ObjId, proto: ObjId) -> Res<bool> {
        if let Kind::Proxy(_) = self.heap.obj(id).kind {
            return proxy::set_proto(self, id, proto);
        }
        if self.heap.proto(id) == proto {
            return Ok(true);
        }
        if self.heap.obj(id).has(flag::NO_NEW) || id == self.intr.object_proto {
            return Ok(false);
        }
        let mut p = proto;
        while !p.is_none() {
            if p == id {
                return Ok(false);
            }
            if let Kind::Proxy(_) = self.heap.obj(p).kind {
                break;
            }
            p = self.heap.proto(p);
        }
        let shape = self.heap.shape(self.heap.obj(id).shape);
        if shape.count == 0 && shape.dict.is_none() {
            self.heap.touch(id);
            let root = self.heap.root_shape(proto);
            self.heap.obj_mut(id).shape = root;
        } else {
            self.heap.to_dict(id, proto);
        }
        self.note_proto_elems(proto);
        Ok(true)
    }

    fn note_proto_elems(&mut self, proto: ObjId) {
        if !proto.is_none() && self.heap.obj(proto).elems.is_some() {
            self.heap.proto_elems = true;
        }
    }

    pub(crate) fn is_extensible(&mut self, id: ObjId) -> Res<bool> {
        if let Kind::Proxy(_) = self.heap.obj(id).kind {
            return proxy::is_extensible(self, id);
        }
        Ok(!self.heap.obj(id).has(flag::NO_NEW))
    }

    pub(crate) fn prevent_extensions(&mut self, id: ObjId) -> Res<bool> {
        if let Kind::Proxy(_) = self.heap.obj(id).kind {
            return proxy::prevent_extensions(self, id);
        }
        if let Kind::Typed(_) = self.heap.obj(id).kind
            && !typed::fixed_length(self, id)
        {
            return Ok(false);
        }
        if self.heap.obj(id).has(flag::LAZY) {
            self.materialize(id);
        }
        self.heap.obj_mut(id).flags |= flag::NO_NEW;
        // Places where a property was added are remembered by layout, so it must change.
        let proto = self.heap.proto(id);
        self.heap.to_dict(id, proto);
        Ok(true)
    }

    // Reading

    /// Reads a property of an object. `receiver` is `this` for a getter.
    pub fn get_with(&mut self, id: ObjId, key: Key, receiver: Value) -> Res<Value> {
        let mut cur = id;
        loop {
            match self.heap.obj(cur).kind {
                Kind::Proxy(_) => return proxy::get(self, cur, key, receiver),
                Kind::Typed(_) if typed::owns(self, key) => {
                    return Ok(self
                        .own_plain(cur, key)?
                        .map_or(Value::UNDEFINED, |o| o.value));
                }
                _ => {}
            }
            if let Some(own) = self.own_plain(cur, key)? {
                if own.attrs & attr::ACCESSOR == 0 {
                    return Ok(own.value);
                }
                let (get, _) = self.accessor(own.value);
                if get.is_undefined() {
                    return Ok(get);
                }
                return self.call(get, receiver, &[]);
            }
            cur = self.heap.proto(cur);
            if cur.is_none() {
                return Ok(Value::UNDEFINED);
            }
        }
    }

    /// Reads a property. The value stays alive until the native function returns.
    pub fn get(&mut self, id: ObjId, key: Key) -> Res<Value> {
        let v = self.get_with(id, key, Value::obj(id))?;
        self.temp.push(v);
        Ok(v)
    }

    pub fn get_name(&mut self, id: ObjId, name: &str) -> Res<Value> {
        let key = self.key(name);
        self.get(id, key)
    }

    /// Reads a property of any value.
    pub fn get_v(&mut self, v: Value, key: Key) -> Res<Value> {
        if let Some(o) = v.as_obj() {
            return self.get(o, key);
        }
        if let Some(s) = v.as_str()
            && let Some(own) = self.string_prop(s, key)
        {
            return Ok(self.hold(own.value));
        }
        let proto = self.proto_of_primitive(v, key)?;
        let r = self.get_with(proto, key, v)?;
        self.temp.push(r);
        Ok(r)
    }

    fn proto_of_primitive(&mut self, v: Value, key: Key) -> Res<ObjId> {
        let i = &self.intr;
        Ok(match v.unpack() {
            Unpacked::Str(_) => i.string_proto,
            Unpacked::Int(_) | Unpacked::Double(_) => i.number_proto,
            Unpacked::Bool(_) => i.boolean_proto,
            Unpacked::Sym(_) => i.symbol_proto,
            Unpacked::Big(_) => i.bigint_proto,
            _ => {
                let what = if v.is_null() { "null" } else { "undefined" };
                let name = self.key_text(key);
                return self.type_error(&format!("cannot read property '{name}' of {what}"));
            }
        })
    }

    /// A method, or undefined if there is none.
    pub(crate) fn get_method(&mut self, v: Value, key: Key) -> Res<Value> {
        let f = self.get_v(v, key)?;
        if f.is_nullish() {
            return Ok(Value::UNDEFINED);
        }
        if !self.is_callable(f) {
            let name = self.key_text(key);
            return self.type_error(&format!("{name} is not a function"));
        }
        Ok(f)
    }

    /// Calls the method with this name.
    pub fn invoke_method(&mut self, v: Value, key: Key, args: &[Value]) -> Res<Value> {
        let f = self.get_v(v, key)?;
        if !self.is_callable(f) {
            let name = self.key_text(key);
            return self.type_error(&format!("{name} is not a function"));
        }
        self.call(f, v, args)
    }

    pub fn has(&mut self, id: ObjId, key: Key) -> Res<bool> {
        let mut cur = id;
        loop {
            match self.heap.obj(cur).kind {
                Kind::Proxy(_) => return proxy::has(self, cur, key),
                Kind::Typed(_) if typed::owns(self, key) => {
                    return Ok(self.own_plain(cur, key)?.is_some());
                }
                Kind::Namespace(m) => {
                    if module::namespace_has(self, m, key) {
                        return Ok(true);
                    }
                }
                _ => {
                    if self.own_plain(cur, key)?.is_some() {
                        return Ok(true);
                    }
                }
            }
            cur = self.heap.proto(cur);
            if cur.is_none() {
                return Ok(false);
            }
        }
    }

    pub(crate) fn has_own(&mut self, id: ObjId, key: Key) -> Res<bool> {
        Ok(self.get_own(id, key)?.is_some())
    }

    /// Where the interpreter can find a property the next time without looking.
    pub(crate) fn remember(&mut self, start: ObjId, shape: u32, own: bool, key: Key) -> Option<Ic> {
        let mut cur = start;
        loop {
            let o = self.heap.obj(cur);
            if o.has(flag::LAZY) {
                return None;
            }
            match &o.kind {
                Kind::Proxy(_) | Kind::Typed(_) | Kind::Namespace(_) => return None,
                Kind::Host(h) if h.class.get.is_some() => return None,
                Kind::Array if key == Key::Str(self.names.length) => return None,
                Kind::Prim(v) if v.is_str() => return None,
                _ => {}
            }
            let (cur_shape, is_proto) = (o.shape, o.has(flag::IS_PROTO));
            let is_dict = self.heap.shape(cur_shape).dict.is_some();
            // A layout of its own can change without getting a new number. That is only
            // announced for prototypes.
            if is_dict && !is_proto {
                return None;
            }
            if let Some(p) = self.heap.find(cur_shape, key) {
                if p.attrs & attr::ACCESSOR != 0 {
                    return None;
                }
                let holder = if cur == start && own && !is_dict {
                    0
                } else {
                    cur.0
                };
                return Some(Ic {
                    shape,
                    holder,
                    slot: p.slot,
                    epoch: self.heap.epoch,
                });
            }
            cur = self.heap.proto(cur);
            if cur.is_none() {
                return None;
            }
        }
    }

    // Writing

    /// Writes a property. Gives false if that is not allowed.
    pub fn set_with(&mut self, id: ObjId, key: Key, value: Value, receiver: Value) -> Res<bool> {
        let mut cur = id;
        loop {
            match &self.heap.obj(cur).kind {
                Kind::Proxy(_) => return proxy::set(self, cur, key, value, receiver),
                Kind::Typed(_) if typed::owns(self, key) => {
                    if receiver == Value::obj(cur) {
                        typed::set_elem(self, cur, key, value)?;
                        return Ok(true);
                    }
                    if self.own_plain(cur, key)?.is_none() {
                        return Ok(true);
                    }
                }
                Kind::Namespace(_) => return Ok(false),
                Kind::Host(h) if receiver == Value::obj(cur) => {
                    let (class, host_id) = (h.class, h.id);
                    if let Some(f) = class.set
                        && f(self, host_id, key, value)?
                    {
                        return Ok(true);
                    }
                }
                _ => {}
            }
            if let Some(own) = self.own_plain(cur, key)? {
                if own.attrs & attr::ACCESSOR != 0 {
                    let (_, set) = self.accessor(own.value);
                    if set.is_undefined() {
                        return Ok(false);
                    }
                    self.call(set, receiver, &[value])?;
                    return Ok(true);
                }
                if own.attrs & attr::W == 0 {
                    return Ok(false);
                }
                if receiver == Value::obj(cur) {
                    return self.overwrite(cur, key, value);
                }
                break;
            }
            let proto = self.heap.proto(cur);
            if proto.is_none() {
                break;
            }
            // Most objects have no elements in their prototypes.
            if let Key::Index(_) = key
                && !self.heap.proto_elems
                && matches!(self.heap.obj(cur).kind, Kind::Array | Kind::Ordinary)
                && receiver == Value::obj(cur)
                && matches!(self.heap.obj(proto).kind, Kind::Array | Kind::Ordinary)
            {
                break;
            }
            cur = proto;
        }
        let Some(r) = receiver.as_obj() else {
            return Ok(false);
        };
        if r == cur && !matches!(self.heap.obj(r).kind, Kind::Proxy(_))
            || self.get_own_for_set(r, key)?.is_none()
        {
            return self.create_data(r, key, value);
        }
        let Some(own) = self.get_own(r, key)? else {
            return self.create_data(r, key, value);
        };
        if own.attrs & attr::ACCESSOR != 0 || own.attrs & attr::W == 0 {
            return Ok(false);
        }
        self.define_own(
            r,
            key,
            Desc {
                value: Some(value),
                ..Desc::default()
            },
        )
    }

    /// Avoids asking a proxy twice.
    fn get_own_for_set(&mut self, r: ObjId, key: Key) -> Res<Option<Own>> {
        if let Kind::Proxy(_) = self.heap.obj(r).kind {
            return Ok(Some(Own {
                value: Value::UNDEFINED,
                attrs: 0,
            }));
        }
        self.own_plain(r, key)
    }

    /// Gives a new value to a property that exists and can be written.
    fn overwrite(&mut self, id: ObjId, key: Key, value: Value) -> Res<bool> {
        match key {
            Key::Index(i) => {
                if let Kind::Mapped(m) = &self.heap.obj(id).kind
                    && let Some(Some(slot)) = m.1.get(i as usize)
                {
                    let (env, slot) = (m.0, *slot as usize);
                    self.heap.env_mut(env).vars[slot] = value;
                }
                match self.heap.obj_mut(id).elems.as_deref_mut() {
                    Some(Elems::Dense(v)) => v[i as usize] = value,
                    Some(Elems::Sparse(m)) => {
                        if let Some(e) = m.get_mut(&i) {
                            e.0 = value;
                        }
                    }
                    None => {}
                }
            }
            _ => {
                if key == Key::Str(self.names.length)
                    && matches!(self.heap.obj(id).kind, Kind::Array)
                {
                    return self.set_length(
                        id,
                        Desc {
                            value: Some(value),
                            ..Desc::default()
                        },
                    );
                }
                let shape = self.heap.obj(id).shape;
                if let Some(p) = self.heap.find(shape, key) {
                    self.heap.obj_mut(id).slots[p.slot as usize] = value;
                }
            }
        }
        Ok(true)
    }

    /// Writes a property like a script does in strict mode.
    pub fn put(&mut self, id: ObjId, key: Key, value: Value) -> Res<()> {
        self.put_v(Value::obj(id), key, value, true)
    }

    pub fn put_name(&mut self, id: ObjId, name: &str, value: Value) -> Res<()> {
        let key = self.key(name);
        self.put(id, key, value)
    }

    /// Writes a property of any value.
    pub(crate) fn put_v(&mut self, target: Value, key: Key, value: Value, strict: bool) -> Res<()> {
        let ok = match target.as_obj() {
            Some(o) => self.set_with(o, key, value, target)?,
            None => {
                if target.is_nullish() {
                    let what = if target.is_null() {
                        "null"
                    } else {
                        "undefined"
                    };
                    let name = self.key_text(key);
                    return self.type_error(&format!("cannot set property '{name}' of {what}"));
                }
                if let Some(s) = target.as_str()
                    && self.string_prop(s, key).is_some()
                {
                    false
                } else {
                    let proto = self.proto_of_primitive(target, key)?;
                    self.set_with(proto, key, value, target)?
                }
            }
        };
        if !ok && strict {
            let name = self.key_text(key);
            return self.type_error(&format!("cannot assign to read only property '{name}'"));
        }
        Ok(())
    }

    // Defining

    pub(crate) fn create_data(&mut self, id: ObjId, key: Key, value: Value) -> Res<bool> {
        self.define_own(id, key, Desc::data(value, attr::ALL))
    }

    /// `CreateDataPropertyOrThrow`
    pub(crate) fn create(&mut self, id: ObjId, key: Key, value: Value) -> Res<()> {
        self.define(id, key, Desc::data(value, attr::ALL))
    }

    pub(crate) fn define(&mut self, id: ObjId, key: Key, d: Desc) -> Res<()> {
        if !self.define_own(id, key, d)? {
            let name = self.key_text(key);
            return self.type_error(&format!("cannot define property '{name}'"));
        }
        Ok(())
    }

    /// `[[DefineOwnProperty]]`
    pub(crate) fn define_own(&mut self, id: ObjId, key: Key, d: Desc) -> Res<bool> {
        match &self.heap.obj(id).kind {
            Kind::Proxy(_) => return proxy::define(self, id, key, d),
            Kind::Array => {
                if key == Key::Str(self.names.length) {
                    return self.set_length(id, d);
                }
                if let Key::Index(i) = key {
                    let o = self.heap.obj(id);
                    if i >= o.length && o.has(flag::FIXED_LENGTH) {
                        return Ok(false);
                    }
                    let ok = self.define_plain(id, key, d)?;
                    if ok {
                        let o = self.heap.obj_mut(id);
                        o.length = o.length.max(i + 1);
                    }
                    return Ok(ok);
                }
            }
            Kind::Typed(_) if typed::owns(self, key) => {
                if self.own_plain(id, key)?.is_none() || d.is_accessor() || d.mask & !d.attrs != 0 {
                    return Ok(false);
                }
                if let Some(v) = d.value {
                    typed::set_elem(self, id, key, v)?;
                }
                return Ok(true);
            }
            Kind::Namespace(_) => {
                if let Key::Sym(_) = key {
                    return self.define_plain(id, key, d);
                }
                let Some(own) = self.own_plain(id, key)? else {
                    return Ok(false);
                };
                let wants = d.mask & d.attrs & attr::C != 0
                    || d.mask & !d.attrs & (attr::E | attr::W) != 0
                    || d.is_accessor();
                return Ok(!wants && d.value.is_none_or(|v| self.same_value(v, own.value)));
            }
            Kind::Host(h) => {
                let (class, host_id) = (h.class, h.id);
                if let (Some(f), Some(v)) = (class.set, d.value)
                    && f(self, host_id, key, v)?
                {
                    return Ok(true);
                }
            }
            Kind::Mapped(m) => {
                if let Key::Index(i) = key
                    && let Some(Some(slot)) = m.1.get(i as usize)
                {
                    let (env, slot) = (m.0, *slot as usize);
                    let now = self.heap.get_env(env).vars[slot];
                    // The stored value may be old. Bring it up to date first.
                    if let Some(Elems::Dense(v)) = self.heap.obj_mut(id).elems.as_deref_mut()
                        && let Some(e) = v.get_mut(i as usize)
                    {
                        *e = now;
                    } else if let Some(Elems::Sparse(m)) =
                        self.heap.obj_mut(id).elems.as_deref_mut()
                        && let Some(e) = m.get_mut(&i)
                    {
                        e.0 = now;
                    }
                    if !self.define_plain(id, key, d)? {
                        return Ok(false);
                    }
                    if let Some(v) = d.value {
                        self.heap.env_mut(env).vars[slot] = v;
                    }
                    if (d.is_accessor() || d.mask & !d.attrs & attr::W != 0)
                        && let Kind::Mapped(m) = &mut self.heap.obj_mut(id).kind
                    {
                        m.1[i as usize] = None;
                    }
                    return Ok(true);
                }
            }
            _ => {}
        }
        self.define_plain(id, key, d)
    }

    /// `ValidateAndApplyPropertyDescriptor`
    fn define_plain(&mut self, id: ObjId, key: Key, d: Desc) -> Res<bool> {
        let Some(old) = self.own_plain(id, key)? else {
            if self.heap.obj(id).has(flag::NO_NEW) {
                return Ok(false);
            }
            let attrs = d.attrs & d.mask;
            if d.is_accessor() {
                let get = d.get.unwrap_or(Value::UNDEFINED);
                let set = d.set.unwrap_or(Value::UNDEFINED);
                let v = self.make_accessor(get, set);
                self.add(id, key, v, attrs & !attr::W | attr::ACCESSOR);
            } else {
                self.add(id, key, d.value.unwrap_or(Value::UNDEFINED), attrs);
            }
            return Ok(true);
        };
        let was_accessor = old.attrs & attr::ACCESSOR != 0;
        if old.attrs & attr::C == 0 {
            if d.mask & d.attrs & attr::C != 0
                || d.mask & attr::E != 0 && (d.attrs ^ old.attrs) & attr::E != 0
            {
                return Ok(false);
            }
            if d.is_accessor() && !was_accessor || d.is_data() && was_accessor {
                return Ok(false);
            }
            if was_accessor {
                let (get, set) = self.accessor(old.value);
                if d.get.is_some_and(|g| g != get) || d.set.is_some_and(|s| s != set) {
                    return Ok(false);
                }
            } else if old.attrs & attr::W == 0
                && (d.mask & d.attrs & attr::W != 0
                    || d.value.is_some_and(|v| !self.same_value(v, old.value)))
            {
                return Ok(false);
            }
        }
        let mut attrs = old.attrs & !d.mask | d.attrs & d.mask;
        let value = if d.is_accessor() {
            let (get, set) = if was_accessor {
                self.accessor(old.value)
            } else {
                (Value::UNDEFINED, Value::UNDEFINED)
            };
            attrs = attrs & !attr::W | attr::ACCESSOR;
            self.make_accessor(d.get.unwrap_or(get), d.set.unwrap_or(set))
        } else if d.is_data() && was_accessor {
            attrs &= !attr::ACCESSOR;
            if d.mask & attr::W == 0 {
                attrs &= !attr::W;
            }
            d.value.unwrap_or(Value::UNDEFINED)
        } else {
            d.value.unwrap_or(old.value)
        };
        match key {
            Key::Index(i) => {
                if attrs != old.attrs {
                    self.sparse(id).insert(i, (value, attrs));
                } else {
                    match self.heap.obj_mut(id).elems.as_deref_mut() {
                        Some(Elems::Dense(v)) => v[i as usize] = value,
                        Some(Elems::Sparse(m)) => {
                            m.insert(i, (value, attrs));
                        }
                        None => {}
                    }
                }
            }
            _ => {
                if attrs != old.attrs {
                    self.heap.set_attrs(id, key, attrs);
                }
                let shape = self.heap.obj(id).shape;
                if let Some(p) = self.heap.find(shape, key) {
                    self.heap.obj_mut(id).slots[p.slot as usize] = value;
                }
            }
        }
        Ok(true)
    }

    /// Adds a property that is known to be new.
    pub(crate) fn add(&mut self, id: ObjId, key: Key, value: Value, attrs: u8) {
        let Key::Index(i) = key else {
            self.heap.add_prop(id, key, value, attrs);
            return;
        };
        if self.heap.obj(id).has(flag::IS_PROTO) {
            self.heap.proto_elems = true;
        }
        let o = self.heap.obj_mut(id);
        let mut more = if o.elems.is_none() { 40 } else { 0 };
        let elems = o
            .elems
            .get_or_insert_with(|| Box::new(Elems::Dense(Vec::new())));
        let i = i as usize;
        match &mut **elems {
            Elems::Dense(v) if attrs == attr::ALL && i <= v.len() + MAX_GAP.max(v.len() / 2) => {
                let before = v.capacity();
                if i == v.len() {
                    v.push(value);
                } else {
                    if i > v.len() {
                        v.resize(i + 1, Value::EMPTY);
                    }
                    v[i] = value;
                }
                more += (v.capacity() - before) * 8;
            }
            _ => {
                more += 40;
                self.sparse(id).insert(i as u32, (value, attrs));
            }
        }
        self.heap.bytes += more;
    }

    /// Changes the elements to the form that can hold anything.
    pub(crate) fn sparse(
        &mut self,
        id: ObjId,
    ) -> &mut std::collections::BTreeMap<u32, (Value, u8)> {
        let o = self.heap.obj_mut(id);
        let attrs = Vm::elem_attrs(o);
        let elems = o
            .elems
            .get_or_insert_with(|| Box::new(Elems::Sparse(Default::default())));
        if let Elems::Dense(v) = &mut **elems {
            let map: std::collections::BTreeMap<u32, (Value, u8)> = std::mem::take(v)
                .into_iter()
                .enumerate()
                .filter(|(_, v)| !v.is_empty())
                .map(|(i, v)| (i as u32, (v, attrs)))
                .collect();
            **elems = Elems::Sparse(map);
        }
        match &mut **elems {
            Elems::Sparse(m) => m,
            Elems::Dense(_) => unreachable!(),
        }
    }

    /// `ArraySetLength`
    fn set_length(&mut self, id: ObjId, d: Desc) -> Res<bool> {
        let mut new_len = None;
        if let Some(v) = d.value {
            let n = self.to_uint32(v)?;
            let f = self.to_number(v)?;
            if n as f64 != f {
                return self.range_error("invalid array length");
            }
            new_len = Some(n);
        }
        let o = self.heap.obj(id);
        let fixed = o.has(flag::FIXED_LENGTH);
        let wants = d.mask & d.attrs;
        if d.is_accessor() || wants & (attr::C | attr::E) != 0 || fixed && wants & attr::W != 0 {
            return Ok(false);
        }
        let old = o.length;
        let mut ok = true;
        if let Some(n) = new_len
            && n != old
        {
            if fixed {
                return Ok(false);
            }
            let end = if n < old { self.truncate(id, n) } else { n };
            ok = end == n;
            self.heap.obj_mut(id).length = end;
        }
        if d.mask & attr::W != 0 && d.attrs & attr::W == 0 {
            self.heap.obj_mut(id).flags |= flag::FIXED_LENGTH;
        }
        Ok(ok)
    }

    /// Removes elements from the end. Gives the length after that, which is bigger than
    /// asked if an element cannot be removed.
    fn truncate(&mut self, id: ObjId, n: u32) -> u32 {
        let o = self.heap.obj_mut(id);
        let keeps = Vm::elem_attrs(o) & attr::C == 0;
        match o.elems.as_deref_mut() {
            Some(Elems::Dense(v)) => {
                if keeps {
                    return n.max(v.len() as u32);
                }
                v.truncate(n as usize);
                if v.capacity() > 64 && v.len() * 4 < v.capacity() {
                    v.shrink_to_fit();
                }
                n
            }
            Some(Elems::Sparse(m)) => {
                while let Some((&i, &(_, attrs))) = m.last_key_value()
                    && i >= n
                {
                    if attrs & attr::C == 0 {
                        return i + 1;
                    }
                    m.pop_last();
                }
                n
            }
            None => n,
        }
    }

    // Deleting and listing

    /// Deletes a property. Gives false if it has to stay.
    pub fn delete(&mut self, id: ObjId, key: Key) -> Res<bool> {
        match &self.heap.obj(id).kind {
            Kind::Proxy(_) => return proxy::delete(self, id, key),
            Kind::Namespace(m) => {
                let m = *m;
                if !matches!(key, Key::Sym(_)) {
                    return Ok(!module::namespace_has(self, m, key));
                }
            }
            Kind::Typed(_) if typed::owns(self, key) => {
                return Ok(self.own_plain(id, key)?.is_none());
            }
            Kind::Host(h) => {
                let (class, host_id) = (h.class, h.id);
                if let Some(f) = class.delete
                    && let Some(done) = f(self, host_id, key)?
                {
                    return Ok(done);
                }
            }
            _ => {}
        }
        let Some(own) = self.own_plain(id, key)? else {
            return Ok(true);
        };
        if own.attrs & attr::C == 0 {
            return Ok(false);
        }
        match key {
            Key::Index(i) => {
                let o = self.heap.obj_mut(id);
                if let Kind::Mapped(m) = &mut o.kind
                    && let Some(slot) = m.1.get_mut(i as usize)
                {
                    *slot = None;
                }
                match o.elems.as_deref_mut() {
                    Some(Elems::Dense(v)) => {
                        if i as usize + 1 == v.len() {
                            v.pop();
                        } else {
                            v[i as usize] = Value::EMPTY;
                        }
                    }
                    Some(Elems::Sparse(m)) => {
                        m.remove(&i);
                    }
                    None => {}
                }
            }
            _ => {
                let shape = self.heap.obj(id).shape;
                if let Some(p) = self.heap.find(shape, key) {
                    self.heap.remove_prop(id, key, p);
                }
            }
        }
        Ok(true)
    }

    /// Own keys: indexes in order, then strings, then symbols.
    pub fn own_keys(&mut self, id: ObjId) -> Res<Vec<Key>> {
        if self.heap.obj(id).has(flag::LAZY) {
            self.materialize(id);
        }
        let mut out = Vec::new();
        let o = self.heap.obj(id);
        match &o.kind {
            Kind::Proxy(_) => return proxy::own_keys(self, id),
            Kind::Prim(v) => {
                if let Some(s) = v.as_str() {
                    out.extend((0..self.heap.str_len(s) as u32).map(Key::Index));
                }
            }
            Kind::Typed(_) => {
                out.extend((0..typed::length(self, id).unwrap_or(0) as u32).map(Key::Index))
            }
            Kind::Namespace(m) => {
                let m = *m;
                out = module::namespace_keys(self, m);
            }
            Kind::Host(h) => {
                let (class, host_id) = (h.class, h.id);
                if let Some(f) = class.keys {
                    out = f(self, host_id);
                }
            }
            _ => {}
        }
        let o = self.heap.obj(id);
        match o.elems.as_deref() {
            Some(Elems::Dense(v)) => {
                out.extend(
                    v.iter()
                        .enumerate()
                        .filter(|(_, v)| !v.is_empty())
                        .map(|(i, _)| Key::Index(i as u32)),
                );
            }
            Some(Elems::Sparse(m)) => out.extend(m.keys().map(|&i| Key::Index(i))),
            None => {}
        }
        let has_length = match &o.kind {
            Kind::Array => true,
            Kind::Prim(v) => v.is_str(),
            _ => false,
        };
        if has_length {
            out.push(Key::Str(self.names.length));
        }
        let layout = self.heap.layout(o.shape);
        let keys = || {
            layout
                .iter()
                .filter(|e| e.0 != GONE)
                .map(|e| Key::unpack(e.0))
        };
        out.extend(keys().filter(|k| matches!(k, Key::Str(_))));
        out.extend(keys().filter(|k| matches!(k, Key::Sym(s) if !self.heap.sym(*s).private)));
        for &k in &out {
            // Keys made just now by a proxy or the host must stay.
            if let Key::Str(s) = k {
                self.temp.push(Value::str(s));
            }
        }
        Ok(out)
    }

    /// The key if it is own, can be listed and is not a symbol.
    pub(crate) fn listed_keys(&mut self, id: ObjId) -> Res<Vec<Key>> {
        let keys = self.own_keys(id)?;
        let mut out = Vec::with_capacity(keys.len());
        for k in keys {
            if !matches!(k, Key::Sym(_))
                && self.get_own(id, k)?.is_some_and(|o| o.attrs & attr::E != 0)
            {
                out.push(k);
            }
        }
        Ok(out)
    }

    /// `LengthOfArrayLike`
    pub(crate) fn length_of(&mut self, id: ObjId) -> Res<f64> {
        let o = self.heap.obj(id);
        if let Kind::Array = o.kind {
            return Ok(o.length as f64);
        }
        let v = self.get(id, Key::Str(self.names.length))?;
        self.to_length(v)
    }

    /// The key of a place in an array-like object, which can be more than an index.
    pub(crate) fn index_key(&mut self, i: f64) -> Key {
        if i < u32::MAX as f64 {
            return Key::Index(i as u32);
        }
        let s = self.heap.str(&crate::number::to_string(i));
        let key = self.heap.key_of(s);
        self.hold_key(key)
    }

    /// The elements of an array that has no holes and nothing special about it.
    pub(crate) fn dense(&self, id: ObjId) -> Option<&Vec<Value>> {
        let o = self.heap.obj(id);
        if !matches!(o.kind, Kind::Array) {
            return None;
        }
        match o.elems.as_deref() {
            Some(Elems::Dense(v)) if v.len() == o.length as usize => Some(v),
            _ => None,
        }
    }

    /// `text` as a key made of a rope or not.
    pub(crate) fn text_key(&mut self, t: Text) -> Key {
        match t.array_index() {
            Some(i) => Key::Index(i),
            None => {
                let s = self.heap.intern_text(t);
                self.hold_key(Key::Str(s))
            }
        }
    }

    /// Makes an object unchangeable: `frozen` or only sealed.
    pub(crate) fn seal(&mut self, id: ObjId, frozen: bool) -> Res<bool> {
        if !self.prevent_extensions(id)? {
            return Ok(false);
        }
        let plain = matches!(
            self.heap.obj(id).kind,
            Kind::Array | Kind::Ordinary | Kind::Function { .. } | Kind::Native(_)
        );
        if plain {
            // The same as below for all properties at once.
            let shape = self.heap.obj(id).shape;
            let mut private = Vec::new();
            if let Some(d) = &self.heap.shape(shape).dict {
                private.extend(d.entries.iter().map(|e| e.0).filter(|&k| {
                    k != GONE &&
                    matches!(Key::unpack(k), Key::Sym(s) if !s.is_none() && self.heap.sym(s).private)
                }));
            }
            if let Some(d) = &mut self.heap.shapes.get_mut(shape.0).dict {
                for e in &mut d.entries {
                    // Private names are not properties.
                    if private.contains(&e.0) {
                        continue;
                    }
                    e.1 &= if frozen && e.1 & attr::ACCESSOR == 0 {
                        !(attr::C | attr::W)
                    } else {
                        !attr::C
                    };
                }
            }
            let o = self.heap.obj_mut(id);
            match o.elems.as_deref_mut() {
                Some(Elems::Sparse(m)) => {
                    for e in m.values_mut() {
                        e.1 &= if frozen && e.1 & attr::ACCESSOR == 0 {
                            !(attr::C | attr::W)
                        } else {
                            !attr::C
                        };
                    }
                }
                Some(Elems::Dense(_)) => {
                    o.flags |= if frozen { flag::FROZEN } else { flag::SEALED }
                }
                None => {}
            }
            if frozen {
                o.flags |= flag::FIXED_LENGTH;
            }
            return Ok(true);
        }
        for k in self.own_keys(id)? {
            let mut mask = attr::C;
            if frozen {
                let Some(own) = self.get_own(id, k)? else {
                    continue;
                };
                if own.attrs & attr::ACCESSOR == 0 {
                    mask |= attr::W;
                }
            }
            self.define(
                id,
                k,
                Desc {
                    mask,
                    ..Desc::default()
                },
            )?;
        }
        Ok(true)
    }
}
