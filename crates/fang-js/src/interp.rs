//! The loop that runs bytecode.
//!
//! Values stay on the stack until an instruction is done with them, because anything that
//! may call a script may also collect garbage.

use crate::code::*;
use crate::convert::calculate;
use crate::generator::Mode;
use crate::object::*;
use crate::op::{self, field_kind, throw_kind, unzigzag};
use crate::props::{Desc, NUMBER_SHAPE, STRING_SHAPE};
use crate::value::*;
use crate::vm::*;

impl Vm {
    #[inline]
    fn pop(&mut self) -> Value {
        self.stack.pop().unwrap_or(Value::UNDEFINED)
    }

    /// The value with `n` values above it.
    #[inline]
    fn peek(&self, n: usize) -> Value {
        self.stack[self.stack.len() - 1 - n]
    }

    #[inline]
    fn set_top(&mut self, v: Value) {
        if let Some(t) = self.stack.last_mut() {
            *t = v;
        }
    }

    #[inline]
    fn drop_n(&mut self, n: usize) {
        self.stack.truncate(self.stack.len() - n);
    }

    /// Runs the frame on top and all that it calls, until a frame that native code waits
    /// for returns.
    pub(crate) fn exec(&mut self, temp_base: usize) -> Res<Value> {
        'frame: loop {
            let Some(frame) = self.frames.last() else {
                return Ok(Value::UNDEFINED);
            };
            let code = frame.code.clone();
            let bytes: &[u8] = &code.code;
            let mut pc = frame.pc as usize;
            let base = frame.base as usize;
            let mut env = frame.env;

            macro_rules! num {
                () => {
                    read_leb(bytes, &mut pc)
                };
            }
            macro_rules! target {
                () => {{
                    let t = u32::from_le_bytes([
                        bytes[pc],
                        bytes[pc + 1],
                        bytes[pc + 2],
                        bytes[pc + 3],
                    ]);
                    pc += 4;
                    t as usize
                }};
            }
            // Something that may fail or call back.
            macro_rules! slow {
                ($e:expr) => {{
                    self.pc = pc;
                    $e?
                }};
            }
            macro_rules! jump {
                ($to:expr) => {{
                    let to = $to;
                    if to < pc {
                        self.pc = pc;
                        self.safe_point(temp_base)?;
                    }
                    pc = to;
                }};
            }
            macro_rules! name {
                () => {{
                    let c = num!();
                    match code.consts[c as usize].as_str() {
                        Some(s) => s,
                        None => StrId::NONE,
                    }
                }};
            }
            macro_rules! set_env {
                ($e:expr) => {{
                    env = $e;
                    if let Some(f) = self.frames.last_mut() {
                        f.env = env;
                    }
                }};
            }
            macro_rules! at_depth {
                ($d:expr) => {{
                    let mut e = env;
                    for _ in 0..$d {
                        e = self.heap.get_env(e).parent;
                    }
                    e
                }};
            }
            macro_rules! arith {
                ($o:expr, $int:expr) => {{
                    let (a, b) = (self.peek(1), self.peek(0));
                    let r = if let (Some(x), Some(y)) = (a.as_int(), b.as_int()) {
                        #[allow(clippy::redundant_closure_call)]
                        $int(x, y)
                    } else if let (Some(x), Some(y)) = (a.as_num(), b.as_num()) {
                        Value::num(calculate($o, x, y))
                    } else {
                        slow!(self.arithmetic($o, a, b))
                    };
                    self.stack.pop();
                    self.set_top(r);
                }};
            }
            macro_rules! compare {
                ($o:expr, $op:tt) => {{
                    let (a, b) = (self.peek(1), self.peek(0));
                    let r = if let (Some(x), Some(y)) = (a.as_int(), b.as_int()) {
                        x $op y
                    } else if let (Some(x), Some(y)) = (a.as_num(), b.as_num()) {
                        x $op y
                    } else {
                        slow!(self.less($o, a, b))
                    };
                    self.stack.pop();
                    self.set_top(Value::bool(r));
                }};
            }
            // Handles what a call gave.
            macro_rules! called {
                ($r:expr) => {{
                    self.pc = pc;
                    match $r? {
                        Invoked::Done(v) => self.stack.push(v),
                        Invoked::Frame => {
                            self.safe_point(temp_base)?;
                            continue 'frame;
                        }
                    }
                }};
            }

            loop {
                let o = bytes[pc];
                pc += 1;
                match o {
                    op::POP => {
                        self.stack.pop();
                    }
                    op::DUP => self.stack.push(self.peek(0)),
                    op::DUP2 => {
                        let n = self.stack.len();
                        self.stack.extend_from_within(n - 2..);
                    }
                    op::DUP3 => {
                        let n = self.stack.len();
                        self.stack.extend_from_within(n - 3..);
                    }
                    op::SWAP => {
                        let n = self.stack.len();
                        self.stack.swap(n - 1, n - 2);
                    }
                    op::PICK => {
                        let n = num!() as usize;
                        self.stack.push(self.peek(n));
                    }
                    op::TUCK => {
                        let n = num!() as usize;
                        let v = self.peek(0);
                        let at = self.stack.len() - 1 - n;
                        self.stack.insert(at, v);
                    }
                    op::NIP => {
                        let n = num!() as usize;
                        let v = self.pop();
                        self.drop_n(n);
                        self.stack.push(v);
                    }
                    op::UNDEF => self.stack.push(Value::UNDEFINED),
                    op::NULL => self.stack.push(Value::NULL),
                    op::TRUE => self.stack.push(Value::TRUE),
                    op::FALSE => self.stack.push(Value::FALSE),
                    op::EMPTY => self.stack.push(Value::EMPTY),
                    op::INT => {
                        let v = Value::int(unzigzag(num!()));
                        self.stack.push(v);
                    }
                    op::CONST => {
                        let c = num!();
                        self.stack.push(code.consts[c as usize]);
                    }

                    op::GET_LOC => {
                        let l = num!() as usize;
                        self.stack.push(self.stack[base + l]);
                    }
                    op::SET_LOC => {
                        let l = num!() as usize;
                        let v = self.pop();
                        self.stack[base + l] = v;
                    }
                    op::GET_LOC_CHECK => {
                        let l = num!() as usize;
                        let name = name!();
                        let v = self.stack[base + l];
                        if v.is_empty() {
                            slow!(self.not_ready(name));
                        }
                        self.stack.push(v);
                    }
                    op::CHECK_LOC => {
                        let l = num!() as usize;
                        let name = name!();
                        if self.stack[base + l].is_empty() {
                            slow!(self.not_ready(name));
                        }
                    }
                    op::CLEAR_LOC => {
                        let l = num!() as usize;
                        self.stack[base + l] = Value::EMPTY;
                    }
                    op::ADD_LOC => {
                        let l = num!() as usize;
                        let by = unzigzag(num!());
                        let v = self.stack[base + l];
                        let r = match v.as_int().and_then(|i| i.checked_add(by)) {
                            Some(i) => Value::int(i),
                            None => slow!(self.unary(if by > 0 { op::INC } else { op::DEC }, v)),
                        };
                        self.stack[base + l] = r;
                    }
                    op::GET_ENV => {
                        let d = num!();
                        let i = num!() as usize;
                        let e = at_depth!(d);
                        self.stack.push(self.heap.get_env(e).vars[i]);
                    }
                    op::SET_ENV => {
                        let d = num!();
                        let i = num!() as usize;
                        let e = at_depth!(d);
                        let v = self.pop();
                        self.heap.env_mut(e).vars[i] = v;
                    }
                    op::GET_ENV_CHECK => {
                        let d = num!();
                        let i = num!() as usize;
                        let name = name!();
                        let e = at_depth!(d);
                        let v = self.heap.get_env(e).vars[i];
                        if v.is_empty() {
                            slow!(self.not_ready(name));
                        }
                        self.stack.push(v);
                    }
                    op::CHECK_ENV => {
                        let d = num!();
                        let i = num!() as usize;
                        let name = name!();
                        let e = at_depth!(d);
                        if self.heap.get_env(e).vars[i].is_empty() {
                            slow!(self.not_ready(name));
                        }
                    }
                    op::GET_IMPORT => {
                        let d = num!();
                        let i = num!() as usize;
                        let name = name!();
                        let e = at_depth!(d);
                        let mut v = self.heap.get_env(e).vars[i];
                        if let Some(o) = v.as_obj()
                            && let Kind::Binding(env, slot) = self.heap.obj(o).kind
                        {
                            v = self.heap.get_env(env).vars[slot as usize];
                        }
                        if v.is_empty() {
                            slow!(self.not_ready(name));
                        }
                        self.stack.push(v);
                    }
                    op::GET_GLOBAL => {
                        let name = name!();
                        let ic = &code.ics[num!() as usize];
                        let c = ic.get();
                        if c.shape == self.heap.obj(self.lexical).shape.0
                            && c.epoch == self.heap.epoch
                        {
                            self.stack
                                .push(self.heap.obj(ObjId(c.holder)).slots[c.slot as usize]);
                            continue;
                        }
                        let v = slow!(self.get_global(name, Some(ic)));
                        self.stack.push(v);
                    }
                    op::TYPEOF_GLOBAL => {
                        let name = name!();
                        num!();
                        let v = slow!(self.get_global(name, None));
                        self.stack.push(v);
                    }
                    op::SET_GLOBAL => {
                        let name = name!();
                        num!();
                        let v = self.peek(0);
                        slow!(self.set_global(name, v, code.has(code_flag::STRICT)));
                        self.stack.pop();
                    }
                    op::INIT_GLOBAL => {
                        let name = name!();
                        let v = self.pop();
                        let shape = self.heap.obj(self.lexical).shape;
                        if let Some(p) = self.heap.find(shape, Key::Str(name)) {
                            self.heap.obj_mut(self.lexical).slots[p.slot as usize] = v;
                        }
                    }
                    op::DELETE_GLOBAL => {
                        let name = name!();
                        let global = self.global;
                        let v = if slow!(self.has_own(self.lexical, Key::Str(name))) {
                            false
                        } else {
                            slow!(self.delete(global, Key::Str(name)))
                        };
                        self.stack.push(Value::bool(v));
                    }
                    op::THROW_CONST => {
                        let name = name!();
                        let name = self.heap.text(name).to_rust();
                        slow!(self.type_error::<()>(&format!(
                            "{name} is a constant and cannot be changed"
                        )));
                    }
                    op::THROW_ERROR => {
                        let kind = num!();
                        slow!(match kind {
                            throw_kind::NOT_ASSIGNABLE => self.reference_error::<()>(
                                "the result of a call cannot be assigned to"
                            ),
                            throw_kind::SUPER_DELETE =>
                                self.reference_error("a property of super cannot be deleted"),
                            _ => self.reference_error("super() was already called"),
                        });
                    }
                    op::PUSH_ENV => {
                        let n = num!() as usize;
                        let e = self.heap.env(env, vec![Value::EMPTY; n].into());
                        set_env!(e);
                    }
                    op::PUSH_WITH => {
                        let v = self.peek(0);
                        let o = slow!(self.to_object(v));
                        let e = self.heap.env(env, Box::default());
                        self.heap.env_mut(e).object = o;
                        self.stack.pop();
                        set_env!(e);
                    }
                    op::PUSH_VARS => {
                        let o = self.object_of(ObjId::NONE, Kind::Vars);
                        let e = self.heap.env(env, Box::default());
                        self.heap.env_mut(e).object = o;
                        set_env!(e);
                    }
                    op::POP_ENV => set_env!(self.heap.get_env(env).parent),
                    op::COPY_ENV => {
                        let old = self.heap.get_env(env);
                        let (parent, vars) = (old.parent, old.vars.clone());
                        let e = self.heap.env(parent, vars);
                        set_env!(e);
                    }
                    op::WITH_GET | op::WITH_CALL | op::WITH_REF | op::WITH_DELETE => {
                        let d = num!();
                        let name = name!();
                        let to = target!();
                        let object = self.heap.get_env(at_depth!(d)).object;
                        let key = Key::Str(name);
                        if !slow!(self.with_has(object, key)) {
                            continue;
                        }
                        // Variables of `eval` are not in a real object.
                        let hidden = matches!(self.heap.obj(object).kind, Kind::Vars);
                        match o {
                            op::WITH_REF => self.stack.push(Value::obj(object)),
                            op::WITH_DELETE => {
                                let r = slow!(self.delete(object, key));
                                self.stack.push(Value::bool(r));
                            }
                            _ => {
                                // It may be gone after `Symbol.unscopables` was read.
                                let v = if slow!(self.has(object, key)) {
                                    slow!(self.get(object, key))
                                } else if code.has(code_flag::STRICT) {
                                    slow!(self.not_defined(name))
                                } else {
                                    Value::UNDEFINED
                                };
                                self.stack.push(v);
                                if o == op::WITH_CALL {
                                    self.stack.push(if hidden {
                                        Value::UNDEFINED
                                    } else {
                                        Value::obj(object)
                                    });
                                }
                            }
                        }
                        jump!(to);
                    }
                    op::REF_GET => {
                        let name = name!();
                        let to = target!();
                        if let Some(o) = self.peek(0).as_obj() {
                            let key = Key::Str(name);
                            let v = if slow!(self.has(o, key)) {
                                slow!(self.get(o, key))
                            } else if code.has(code_flag::STRICT) {
                                slow!(self.not_defined(name))
                            } else {
                                Value::UNDEFINED
                            };
                            self.stack.push(v);
                            jump!(to);
                        }
                    }
                    op::REF_SET => {
                        let name = name!();
                        let to = target!();
                        let v = self.peek(0);
                        let object = self.peek(1);
                        if let Some(o) = object.as_obj() {
                            let strict = code.has(code_flag::STRICT);
                            let key = Key::Str(name);
                            if !slow!(self.has(o, key)) && strict {
                                slow!(self.not_defined(name));
                            }
                            slow!(self.put_v(object, key, v, strict));
                            jump!(to);
                        }
                        self.stack.pop();
                        self.set_top(v);
                    }

                    op::GET_FIELD => {
                        let name = name!();
                        let ic = &code.ics[num!() as usize];
                        let v = self.peek(0);
                        let r = match self.cached(v, ic.get()) {
                            Some(r) => r,
                            None => slow!(self.get_cached(v, name, ic)),
                        };
                        self.set_top(r);
                    }
                    op::GET_LENGTH => {
                        let ic = &code.ics[num!() as usize];
                        let v = self.peek(0);
                        let r = match v.unpack() {
                            Unpacked::Str(s) => Value::num(self.heap.str_len(s) as f64),
                            Unpacked::Obj(o) if matches!(self.heap.obj(o).kind, Kind::Array) => {
                                Value::num(self.heap.obj(o).length as f64)
                            }
                            _ => match self.cached(v, ic.get()) {
                                Some(r) => r,
                                None => slow!(self.get_cached(v, self.names.length, ic)),
                            },
                        };
                        self.set_top(r);
                    }
                    op::GET_METHOD => {
                        let name = name!();
                        let ic = &code.ics[num!() as usize];
                        let v = self.peek(0);
                        let r = match self.cached(v, ic.get()) {
                            Some(r) => r,
                            None => slow!(self.get_cached(v, name, ic)),
                        };
                        self.set_top(r);
                        self.stack.push(v);
                    }
                    op::SET_FIELD => {
                        let name = name!();
                        let ic = &code.ics[num!() as usize];
                        let (target, v) = (self.peek(1), self.peek(0));
                        let c = ic.get();
                        let done = match target.as_obj() {
                            Some(o) if self.heap.obj(o).shape.0 == c.shape => {
                                if c.holder == 0 {
                                    self.heap.obj_mut(o).slots[c.slot as usize] = v;
                                    true
                                } else if c.epoch == self.heap.epoch
                                    && !self.heap.obj(o).has(flag::IS_PROTO)
                                {
                                    // The property is new, and it is known how the layout
                                    // looks after that.
                                    self.heap.obj_mut(o).shape = ShapeId(c.holder);
                                    self.heap.put_slot(o, c.slot as usize, v);
                                    true
                                } else {
                                    false
                                }
                            }
                            _ => false,
                        };
                        if !done {
                            slow!(self.set_cached(
                                target,
                                name,
                                v,
                                code.has(code_flag::STRICT),
                                ic
                            ));
                        }
                        self.stack.pop();
                        self.set_top(v);
                    }
                    op::GET_INDEX | op::GET_INDEX_METHOD => {
                        let (object, key) = (self.peek(1), self.peek(0));
                        let r = match self.fast_index(object, key) {
                            Some(r) => r,
                            None => slow!(self.get_index(object, key)),
                        };
                        self.stack.pop();
                        self.set_top(r);
                        if o == op::GET_INDEX_METHOD {
                            self.stack.push(object);
                        }
                    }
                    op::SET_INDEX => {
                        let (object, key, v) = (self.peek(2), self.peek(1), self.peek(0));
                        if !self.fast_set_index(object, key, v) {
                            slow!(self.set_index(object, key, v, code.has(code_flag::STRICT)));
                        }
                        self.drop_n(2);
                        self.set_top(v);
                    }
                    op::REQUIRE_KEY => {
                        let (object, key) = (self.peek(1), self.peek(0));
                        if object.is_nullish() {
                            slow!(self.get_index(object, key));
                        }
                        if key.is_obj() {
                            let k = slow!(self.to_key(key));
                            let k = self.key_value(k);
                            self.set_top(k);
                        }
                    }
                    op::DELETE => {
                        let (object, key) = (self.peek(1), self.peek(0));
                        let o = slow!(self.to_object(object));
                        let k = slow!(self.to_key(key));
                        let ok = slow!(self.delete(o, k));
                        if !ok && code.has(code_flag::STRICT) {
                            let name = self.key_text(k);
                            slow!(
                                self.type_error::<()>(&format!("cannot delete property '{name}'"))
                            );
                        }
                        self.stack.pop();
                        self.set_top(Value::bool(ok));
                    }
                    op::SUPER_BASE => {
                        if let Some(h) = self.peek(1).as_obj() {
                            let p = slow!(self.proto_of(h));
                            let at = self.stack.len() - 2;
                            self.stack[at] = if p.is_none() {
                                Value::NULL
                            } else {
                                Value::obj(p)
                            };
                        }
                    }
                    op::GET_SUPER => {
                        let (this, home, key) = (self.peek(2), self.peek(1), self.peek(0));
                        let k = slow!(self.to_key(key));
                        let r = slow!(self.get_super(this, home, k));
                        self.drop_n(2);
                        self.set_top(r);
                    }
                    op::SET_SUPER => {
                        let (this, home, key, v) =
                            (self.peek(3), self.peek(2), self.peek(1), self.peek(0));
                        let k = slow!(self.to_key(key));
                        slow!(self.set_super(this, home, k, v, code.has(code_flag::STRICT)));
                        self.drop_n(3);
                        self.set_top(v);
                    }
                    op::TO_KEY => {
                        let v = self.peek(0);
                        if !(v.is_str() || v.is_int()) {
                            let k = slow!(self.to_key(v));
                            let k = self.key_value(k);
                            self.set_top(k);
                        }
                    }
                    op::GET_PRIVATE => {
                        let (object, sym) = (self.peek(1), self.peek(0));
                        let r = slow!(self.get_private(object, sym));
                        self.stack.pop();
                        self.set_top(r);
                    }
                    op::SET_PRIVATE => {
                        let (object, sym, v) = (self.peek(2), self.peek(1), self.peek(0));
                        slow!(self.set_private(object, sym, v));
                        self.drop_n(2);
                        self.set_top(v);
                    }
                    op::IN_PRIVATE => {
                        let (sym, object) = (self.peek(1), self.peek(0));
                        let Some(o) = object.as_obj() else {
                            slow!(self.type_error::<()>("the right side of 'in' is not an object"));
                            continue;
                        };
                        let has = sym
                            .as_sym()
                            .is_some_and(|s| self.own_stored(o, Key::Sym(s)).is_some());
                        self.stack.pop();
                        self.set_top(Value::bool(has));
                    }
                    op::PRIVATE_NAME => {
                        let name = name!();
                        let s = self.heap.symbol(Value::str(name), true);
                        self.stack.push(Value::sym(s));
                    }

                    op::NEW_OBJECT => {
                        let o = self.object();
                        self.stack.push(Value::obj(o));
                    }
                    op::NEW_ARRAY => {
                        let n = num!() as usize;
                        let at = self.stack.len() - n;
                        let items = self.stack[at..].to_vec();
                        let a = self.array(items);
                        self.stack.truncate(at);
                        self.stack.push(Value::obj(a));
                    }
                    op::ARRAY_PUSH => {
                        let v = self.pop();
                        self.push_elem(self.peek(0), v);
                    }
                    op::ARRAY_HOLE => {
                        if let Some(a) = self.peek(0).as_obj() {
                            self.heap.obj_mut(a).length += 1;
                        }
                    }
                    op::ARRAY_SPREAD => {
                        let v = self.peek(0);
                        slow!(self.spread(v));
                        self.stack.pop();
                    }
                    op::DEF_FIELD => {
                        let name = name!();
                        let ic = &code.ics[num!() as usize];
                        let v = self.peek(0);
                        if let Some(o) = self.peek(1).as_obj() {
                            let c = ic.get();
                            let shape = self.heap.obj(o).shape;
                            if shape.0 == c.shape {
                                self.heap.obj_mut(o).shape = ShapeId(c.holder);
                                self.heap.put_slot(o, c.slot as usize, v);
                            } else {
                                slow!(self.create(o, Key::Str(name), v));
                                self.remember_add(o, shape, ic);
                            }
                        }
                        self.stack.pop();
                    }
                    op::DEF_INDEX => {
                        let (object, key, v) = (self.peek(2), self.peek(1), self.peek(0));
                        let k = slow!(self.to_key(key));
                        if let Some(o) = object.as_obj() {
                            slow!(self.create(o, k, v));
                        }
                        self.drop_n(2);
                    }
                    op::DEF_METHOD => {
                        let kind = num!();
                        let (object, key, f) = (self.peek(2), self.peek(1), self.peek(0));
                        let k = slow!(self.to_key(key));
                        if let Some(o) = object.as_obj() {
                            let e = if kind & 4 != 0 { attr::E } else { 0 };
                            let d = match kind & 3 {
                                0 => Desc::data(f, attr::HIDDEN | e),
                                1 => Desc {
                                    get: Some(f),
                                    mask: attr::E | attr::C,
                                    attrs: attr::C | e,
                                    ..Desc::default()
                                },
                                _ => Desc {
                                    set: Some(f),
                                    mask: attr::E | attr::C,
                                    attrs: attr::C | e,
                                    ..Desc::default()
                                },
                            };
                            slow!(self.define(o, k, d));
                        }
                        self.drop_n(2);
                    }
                    op::DEF_ACCESSOR => {
                        let (object, key, sym) = (self.peek(2), self.peek(1), self.peek(0));
                        slow!(self.class_accessor(object, key, sym));
                        self.drop_n(2);
                    }
                    op::SET_PROTO => {
                        let (object, proto) = (self.peek(1), self.peek(0));
                        if let Some(o) = object.as_obj() {
                            if let Some(p) = proto.as_obj() {
                                slow!(self.set_proto_of(o, p));
                            } else if proto.is_null() {
                                slow!(self.set_proto_of(o, ObjId::NONE));
                            }
                        }
                        self.stack.pop();
                    }
                    op::COPY_PROPS => {
                        let (object, source) = (self.peek(1), self.peek(0));
                        if let Some(o) = object.as_obj() {
                            slow!(self.copy_props(o, source, &[]));
                        }
                        self.stack.pop();
                    }
                    op::REST_OBJECT => {
                        let (source, keys) = (self.peek(1), self.peek(0));
                        let mut without = Vec::new();
                        if let Some(k) = keys.as_obj() {
                            for v in self.dense(k).cloned().unwrap_or_default() {
                                without.push(slow!(self.to_key(v)));
                            }
                        }
                        let o = self.object();
                        slow!(self.copy_props(o, source, &without));
                        self.stack.pop();
                        self.set_top(Value::obj(o));
                    }
                    op::CLOSURE => {
                        let info = code.funcs[num!() as usize].clone();
                        let f = self.function(info, env);
                        self.stack.push(Value::obj(f));
                    }
                    op::NAME_FN => {
                        let (key, f) = (self.peek(1), self.peek(0));
                        slow!(self.name_function(key, f));
                    }
                    op::REGEXP => {
                        let source = name!();
                        let flags = name!();
                        let r = slow!(crate::regexp_object(self, source, flags));
                        self.stack.push(Value::obj(r));
                    }
                    op::TEMPLATE => {
                        let t = num!() as usize;
                        let first = num!() as usize;
                        let n = num!() as usize;
                        if code.templates[t].get().is_none() {
                            let o = slow!(self.template_object(&code.consts[first..first + 2 * n]));
                            code.templates[t].set(o);
                        }
                        self.stack.push(Value::obj(code.templates[t].get()));
                    }
                    op::CONCAT => {
                        let n = num!() as usize;
                        let at = self.stack.len() - n;
                        let mut s = self.heap.empty;
                        for i in 0..n {
                            let v = self.stack[at + i];
                            let part = match v.as_str() {
                                Some(p) => p,
                                None => slow!(self.to_string(v)),
                            };
                            s = slow!(self.add_strings(s, part));
                            // Kept alive in the place of the part.
                            self.stack[at + i] = Value::str(s);
                        }
                        self.stack.truncate(at);
                        self.stack.push(Value::str(s));
                    }
                    op::REQUIRE_OBJECT => {
                        let v = self.peek(0);
                        if v.is_nullish() {
                            let what = if v.is_null() { "null" } else { "undefined" };
                            slow!(self.type_error::<()>(&format!("cannot take {what} apart")));
                        }
                    }

                    op::ADD => {
                        let (a, b) = (self.peek(1), self.peek(0));
                        let r = if let (Some(x), Some(y)) = (a.as_int(), b.as_int()) {
                            match x.checked_add(y) {
                                Some(r) => Value::int(r),
                                None => Value::num(x as f64 + y as f64),
                            }
                        } else if let (Some(x), Some(y)) = (a.as_num(), b.as_num()) {
                            Value::num(x + y)
                        } else if let (Some(x), Some(y)) = (a.as_str(), b.as_str()) {
                            Value::str(slow!(self.add_strings(x, y)))
                        } else {
                            slow!(self.add_values(a, b))
                        };
                        self.stack.pop();
                        self.set_top(r);
                    }
                    op::ADD_INT => {
                        let by = unzigzag(num!());
                        let v = self.peek(0);
                        let r = match v.as_int().and_then(|i| i.checked_add(by)) {
                            Some(i) => Value::int(i),
                            None => slow!(self.arithmetic(op::SUB, v, Value::int(-by))),
                        };
                        self.set_top(r);
                    }
                    op::SUB => arith!(op::SUB, |x: i32, y: i32| match x.checked_sub(y) {
                        Some(r) => Value::int(r),
                        None => Value::num(x as f64 - y as f64),
                    }),
                    op::MUL => arith!(op::MUL, |x: i32, y: i32| match x.checked_mul(y) {
                        // 0 may have to be -0.
                        Some(r) if r != 0 => Value::int(r),
                        _ => Value::num(x as f64 * y as f64),
                    }),
                    op::MOD => arith!(op::MOD, |x: i32, y: i32| if x >= 0 && y > 0 {
                        Value::int(x % y)
                    } else {
                        Value::num(x as f64 % y as f64)
                    }),
                    op::DIV | op::POW => arith!(o, |x: i32, y: i32| Value::num(calculate(
                        o, x as f64, y as f64
                    ))),
                    op::SHL => arith!(o, |x: i32, y: i32| Value::int(x << (y & 31))),
                    op::SHR => arith!(o, |x: i32, y: i32| Value::int(x >> (y & 31))),
                    op::USHR => arith!(o, |x: i32, y: i32| Value::num(
                        ((x as u32) >> (y & 31)) as f64
                    )),
                    op::AND => arith!(o, |x: i32, y: i32| Value::int(x & y)),
                    op::OR => arith!(o, |x: i32, y: i32| Value::int(x | y)),
                    op::XOR => arith!(o, |x: i32, y: i32| Value::int(x ^ y)),
                    op::LT => compare!(op::LT, <),
                    op::GT => compare!(op::GT, >),
                    op::LE => compare!(op::LE, <=),
                    op::GE => compare!(op::GE, >=),
                    op::EQ | op::NE => {
                        let (a, b) = (self.peek(1), self.peek(0));
                        let r = slow!(self.loose_eq(a, b));
                        self.stack.pop();
                        self.set_top(Value::bool(r == (o == op::EQ)));
                    }
                    op::SEQ | op::SNE => {
                        let b = self.pop();
                        let a = self.peek(0);
                        let r = self.strict_eq(a, b);
                        self.set_top(Value::bool(r == (o == op::SEQ)));
                    }
                    op::INSTANCEOF => {
                        let (v, class) = (self.peek(1), self.peek(0));
                        let r = slow!(self.instance_of(v, class));
                        self.stack.pop();
                        self.set_top(Value::bool(r));
                    }
                    op::IN => {
                        let (key, object) = (self.peek(1), self.peek(0));
                        let r = slow!(self.has_in(key, object));
                        self.stack.pop();
                        self.set_top(Value::bool(r));
                    }
                    op::NEG | op::BIT_NOT | op::INC | op::DEC | op::TO_NUMERIC => {
                        let v = self.peek(0);
                        let fast = match (o, v.as_int()) {
                            (op::INC, Some(i)) => i.checked_add(1).map(Value::int),
                            (op::DEC, Some(i)) => i.checked_sub(1).map(Value::int),
                            (op::BIT_NOT, Some(i)) => Some(Value::int(!i)),
                            (op::TO_NUMERIC, Some(_)) => Some(v),
                            _ => None,
                        };
                        let r = match fast {
                            Some(r) => r,
                            None => slow!(self.unary(o, v)),
                        };
                        self.set_top(r);
                    }
                    op::PLUS => {
                        let v = self.peek(0);
                        if !v.is_number() {
                            let n = slow!(self.to_number(v));
                            self.set_top(Value::num(n));
                        }
                    }
                    op::NOT => {
                        let v = self.peek(0);
                        let b = self.to_bool(v);
                        self.set_top(Value::bool(!b));
                    }
                    op::TYPEOF => {
                        let t = self.type_of(self.peek(0));
                        self.set_top(Value::str(t));
                    }

                    op::JMP => {
                        let to = target!();
                        jump!(to);
                    }
                    op::JF | op::JT => {
                        let to = target!();
                        let v = self.pop();
                        let b = if v == Value::TRUE {
                            true
                        } else if v == Value::FALSE {
                            false
                        } else {
                            self.to_bool(v)
                        };
                        if b == (o == op::JT) {
                            jump!(to);
                        }
                    }
                    op::JF_KEEP | op::JT_KEEP => {
                        let to = target!();
                        if self.to_bool(self.peek(0)) == (o == op::JT_KEEP) {
                            jump!(to);
                        } else {
                            self.stack.pop();
                        }
                    }
                    op::JVALUE_KEEP => {
                        let to = target!();
                        if self.peek(0).is_nullish() {
                            self.stack.pop();
                        } else {
                            jump!(to);
                        }
                    }
                    op::JNULLISH => {
                        let to = target!();
                        if self.peek(0).is_nullish() {
                            self.stack.pop();
                            jump!(to);
                        }
                    }
                    op::JNULLISH_CALL => {
                        let to = target!();
                        if self.peek(1).is_nullish() {
                            self.drop_n(2);
                            jump!(to);
                        }
                    }
                    op::JDEFINED_KEEP => {
                        let to = target!();
                        if self.peek(0).is_undefined() {
                            self.stack.pop();
                        } else {
                            jump!(to);
                        }
                    }
                    op::JEMPTY => {
                        let to = target!();
                        if self.peek(0).is_empty() {
                            self.stack.pop();
                            jump!(to);
                        }
                    }

                    op::CALL => {
                        let n = num!() as usize;
                        called!(self.invoke(n, Value::UNDEFINED));
                    }
                    op::CALL_SPREAD => {
                        let n = self.spread_args();
                        called!(self.invoke(n, Value::UNDEFINED));
                    }
                    op::NEW | op::NEW_SPREAD => {
                        let n = if o == op::NEW {
                            num!() as usize
                        } else {
                            self.spread_args()
                        };
                        let nt = self.peek(n);
                        let at = self.stack.len() - 1 - n;
                        self.stack[at] = Value::EMPTY;
                        let class = self.stack[at - 1];
                        if !self.is_constructor(class) {
                            let what = self.describe(class);
                            slow!(self.type_error::<()>(&format!("{what} is not a constructor")));
                        }
                        called!(self.invoke(n, nt));
                    }
                    op::SUPER_CTOR => {
                        let class = self.peek(0);
                        if let Some(c) = class.as_obj() {
                            let p = slow!(self.proto_of(c));
                            self.set_top(if p.is_none() {
                                Value::NULL
                            } else {
                                Value::obj(p)
                            });
                        }
                    }
                    op::EVAL | op::EVAL_SPREAD => {
                        let mut n = num!() as usize;
                        let scope = num!() as usize;
                        let rules = num!() as u8;
                        if o == op::EVAL_SPREAD {
                            n = self.spread_args();
                        }
                        if self.peek(n + 1) != self.intr.eval {
                            called!(self.invoke(n, Value::UNDEFINED));
                            continue;
                        }
                        let text = if n > 0 {
                            self.peek(n - 1)
                        } else {
                            Value::UNDEFINED
                        };
                        let scope = scope.checked_sub(1).map(|i| code.scopes[i].clone());
                        let r = slow!(self.direct_eval(
                            text,
                            scope,
                            env,
                            rules,
                            code.has(code_flag::STRICT)
                        ));
                        self.drop_n(n + 1);
                        self.set_top(r);
                    }
                    op::RET | op::RET_UNDEF => {
                        let mut v = if o == op::RET {
                            self.pop()
                        } else {
                            Value::UNDEFINED
                        };
                        let Some(f) = self.frames.pop() else {
                            return Ok(v);
                        };
                        if !f.new_target.is_undefined() && !v.is_obj() {
                            v = self.stack[base - 1];
                        }
                        self.stack.truncate(base - 2);
                        if !f.co.is_none() {
                            // The value is not on the stack any more.
                            self.temp.push(v);
                            v = self.coroutine_done(f.co, v);
                        }
                        if f.entry {
                            return Ok(v);
                        }
                        self.stack.push(v);
                        continue 'frame;
                    }
                    op::CTOR_RESULT => {
                        let this = self.pop();
                        let v = self.peek(0);
                        if !v.is_obj() {
                            if !v.is_undefined() {
                                slow!(self.type_error::<()>(
                                    "a constructor of a child class can only return an object"
                                ));
                            }
                            if this.is_empty() {
                                slow!(self.not_ready(self.names.this));
                            }
                            self.set_top(this);
                        }
                    }
                    op::THIS => self.stack.push(self.stack[base - 1]),
                    op::CALLEE => self.stack.push(self.stack[base - 2]),
                    op::NEW_TARGET => {
                        let v = self
                            .frames
                            .last()
                            .map_or(Value::UNDEFINED, |f| f.new_target);
                        self.stack.push(v);
                    }
                    op::MAP_ARGUMENTS => {
                        let l = num!() as usize;
                        let n = num!() as usize;
                        if let Some(o) = self.stack[base + l].as_obj() {
                            let obj = self.heap.obj_mut(o);
                            let argc = match obj.elems.as_deref() {
                                Some(Elems::Dense(v)) => v.len(),
                                _ => 0,
                            };
                            let map = (0..n.min(argc)).map(|i| Some(i as u32)).collect();
                            obj.kind = Kind::Mapped(Box::new((env, map)));
                        }
                    }

                    op::TRY => {
                        let to = target!();
                        let height = (self.stack.len() - base) as u32;
                        if let Some(f) = self.frames.last_mut() {
                            f.handlers.push(Handler {
                                pc: to as u32,
                                stack: height,
                                env,
                            });
                        }
                    }
                    op::END_TRY => {
                        if let Some(f) = self.frames.last_mut() {
                            f.handlers.pop();
                        }
                    }
                    op::CUT => {
                        let height = self
                            .frames
                            .last()
                            .and_then(|f| f.handlers.last())
                            .map(|h| h.stack as usize);
                        if let Some(h) = height {
                            self.stack.truncate(base + h);
                        }
                    }
                    op::THROW => {
                        let v = self.pop();
                        slow!(self.throw::<()>(v));
                    }
                    op::FINALLY_JUMP => {
                        let k = num!();
                        let to = target!();
                        if self.peek(0) == Value::int(k as i32) {
                            self.stack.pop();
                            jump!(to);
                        }
                    }
                    op::END_FINALLY => {
                        let kind = self.pop();
                        let v = self.pop();
                        if kind == Value::int(1) {
                            slow!(self.throw::<()>(v));
                        }
                    }

                    op::ITER => {
                        let is_async = num!() != 0;
                        let v = self.peek(0);
                        let (iter, next) = slow!(self.iterator(v, is_async));
                        self.set_top(iter);
                        self.stack.push(next);
                        self.stack.push(Value::FALSE);
                    }
                    op::ITER_NEXT => {
                        let to = target!();
                        let v = slow!(self.iter_step(0));
                        if self.peek(0) == Value::TRUE {
                            jump!(to);
                        } else {
                            self.stack.push(v);
                        }
                    }
                    op::ITER_CALL => {
                        let (iter, next) = (self.peek(2), self.peek(1));
                        self.set_top(Value::TRUE);
                        let r = slow!(self.call(next, iter, &[]));
                        self.stack.push(r);
                    }
                    op::ITER_UNPACK => {
                        let to = target!();
                        let r = self.peek(0);
                        let Some(o) = r.as_obj() else {
                            slow!(
                                self.type_error::<()>("the result of an iterator is not an object")
                            );
                            continue;
                        };
                        let done = slow!(self.get(o, Key::Str(self.names.done)));
                        if self.to_bool(done) {
                            self.stack.pop();
                            jump!(to);
                        } else {
                            let v = slow!(self.get(o, Key::Str(self.names.value)));
                            self.stack.pop();
                            self.set_top(Value::FALSE);
                            self.stack.push(v);
                        }
                    }
                    op::ITER_STEP => {
                        let n = num!() as usize;
                        let v = if self.peek(n) == Value::TRUE {
                            Value::UNDEFINED
                        } else {
                            slow!(self.iter_step(n))
                        };
                        self.stack.push(v);
                    }
                    op::ITER_REST => {
                        let n = num!() as usize;
                        let a = self.array(Vec::new());
                        self.stack.push(Value::obj(a));
                        while self.peek(n + 1) != Value::TRUE {
                            let v = slow!(self.iter_step(n + 1));
                            if self.peek(n + 1) != Value::TRUE {
                                self.push_elem(Value::obj(a), v);
                                slow!(self.tick(1));
                            }
                        }
                    }
                    op::ITER_CLOSE => {
                        let (iter, done) = (self.peek(2), self.peek(0));
                        if done != Value::TRUE {
                            // An error from here on must not close it again.
                            self.set_top(Value::TRUE);
                            slow!(self.iter_return(iter));
                        }
                        self.drop_n(3);
                    }
                    op::ITER_CLOSE_THROW => {
                        let (iter, done, e) = (self.peek(3), self.peek(1), self.peek(0));
                        if done != Value::TRUE {
                            self.pc = pc;
                            if let Err(stop @ Abrupt::Stop(_)) = self.iter_return(iter) {
                                return Err(stop);
                            }
                        }
                        slow!(self.throw::<()>(e));
                    }
                    op::ITER_RETURN => {
                        num!();
                        let (iter, done) = (self.peek(2), self.peek(0));
                        let mut r = Value::EMPTY;
                        if done != Value::TRUE {
                            self.set_top(Value::TRUE);
                            let f = slow!(self.get_method(iter, Key::Str(self.names.kw_return)));
                            if !f.is_undefined() {
                                r = slow!(self.call(f, iter, &[]));
                            }
                        }
                        self.drop_n(3);
                        self.stack.push(r);
                    }
                    op::CHECK_OBJECT => {
                        if !self.peek(0).is_obj() {
                            slow!(
                                self.type_error::<()>("the result of an iterator is not an object")
                            );
                        }
                    }
                    op::FOR_IN => {
                        let v = self.peek(0);
                        let list = slow!(self.for_in_list(v));
                        self.set_top(list);
                    }
                    op::FOR_IN_NEXT => {
                        let to = target!();
                        let list = self.peek(0);
                        let v = slow!(self.for_in_next(list));
                        if v.is_empty() {
                            jump!(to);
                        } else {
                            self.stack.push(v);
                        }
                    }

                    op::START => {
                        self.pc = pc;
                        slow!(self.generator_proto());
                        let (entry, r) = self.suspend_start();
                        if entry {
                            return Ok(r);
                        }
                        self.stack.push(r);
                        continue 'frame;
                    }
                    op::YIELD => {
                        // The jump is for when the generator is told to return.
                        let v = self.pop();
                        self.pc = pc;
                        self.suspend(false);
                        return Ok(v);
                    }
                    op::DELEGATE_YIELD => {
                        let v = self.pop();
                        self.pc = pc;
                        self.suspend(true);
                        return Ok(v);
                    }
                    op::AWAIT => {
                        let v = self.peek(0);
                        let p = slow!(self.promise_resolve(v));
                        self.stack.pop();
                        self.pc = pc;
                        let (entry, result) = self.suspend_await(p);
                        if entry {
                            return Ok(result);
                        }
                        self.stack.push(result);
                        continue 'frame;
                    }
                    op::DELEGATE => {
                        let (iter, next, received, mode) =
                            (self.peek(3), self.peek(2), self.peek(1), self.peek(0));
                        let mode = Mode::from_value(mode);
                        let (mode, r) = slow!(self.delegate_call(iter, next, received, mode));
                        self.drop_n(2);
                        self.stack.push(mode);
                        self.stack.push(r);
                    }
                    op::DELEGATE_CHECK => {
                        let to = target!();
                        let (mode, r) = (self.peek(1), self.peek(0));
                        let is_async = code.info.pre.is_async;
                        let (done, v) = slow!(self.delegate_check(mode, r, is_async));
                        if done {
                            self.drop_n(4);
                            self.stack.push(v);
                            self.stack.push(if mode == Value::int(3) {
                                Value::int(2)
                            } else {
                                mode
                            });
                            jump!(to);
                        } else {
                            self.drop_n(2);
                            self.stack.push(v);
                        }
                    }

                    op::CLASS => {
                        let info = code.funcs[num!() as usize].clone();
                        let parent = self.peek(0);
                        let (class, proto) = slow!(self.make_class(info, env, parent));
                        self.set_top(Value::obj(class));
                        self.stack.push(Value::obj(proto));
                    }
                    op::NEW_FIELDS => {
                        let f = self.object_of(ObjId::NONE, Kind::Fields(Box::default()));
                        self.stack.push(Value::obj(f));
                    }
                    op::ADD_FIELD => {
                        let kind = num!();
                        let (list, key, init) = (self.peek(2), self.peek(1), self.peek(0));
                        let k = if key.is_undefined() {
                            Key::Index(0)
                        } else {
                            slow!(self.to_key(key))
                        };
                        self.add_field(list, k, init, kind);
                        self.drop_n(2);
                    }
                    op::RUN_FIELDS => {
                        let (this, list) = (self.peek(1), self.peek(0));
                        slow!(self.run_fields(this, list));
                        self.drop_n(2);
                    }
                    op::IMPORT_META => {
                        let v = slow!(self.import_meta(&code.info.script));
                        self.stack.push(v);
                    }
                    op::IMPORT => {
                        let (what, options) = (self.peek(1), self.peek(0));
                        let v = slow!(self.import_call(&code.info.script, what, options));
                        self.stack.pop();
                        self.set_top(v);
                    }
                    _ => {
                        slow!(self.type_error::<()>("unknown instruction"));
                    }
                }
            }
        }
    }

    // Names

    #[inline(never)]
    fn not_ready(&mut self, name: StrId) -> Res<()> {
        if name == self.names.this {
            return self.reference_error("super() must be called before this is used");
        }
        let name = self.heap.text(name).to_rust();
        self.reference_error(&format!("{name} is used before it was set"))
    }

    #[inline(never)]
    fn not_defined(&mut self, name: StrId) -> Res<Value> {
        let name = self.heap.text(name).to_rust();
        self.reference_error(&format!("{name} is not defined"))
    }

    fn get_global(&mut self, name: StrId, ic: Option<&std::cell::Cell<Ic>>) -> Res<Value> {
        let key = Key::Str(name);
        let shape = self.heap.obj(self.lexical).shape;
        if let Some(p) = self.heap.find(shape, key) {
            let v = self.heap.obj(self.lexical).slots[p.slot as usize];
            if v.is_empty() {
                self.not_ready(name)?;
            } else if let Some(ic) = ic {
                ic.set(Ic {
                    shape: shape.0,
                    holder: self.lexical.0,
                    slot: p.slot,
                    epoch: self.heap.epoch,
                });
            }
            return Ok(v);
        }
        if let Some(ic) = ic
            && let Some(mut found) = self.remember(self.global, shape.0, false, key)
        {
            if found.holder == 0 {
                found.holder = self.global.0;
            }
            ic.set(found);
            return Ok(self.heap.obj(ObjId(found.holder)).slots[found.slot as usize]);
        }
        if !self.has(self.global, key)? {
            if ic.is_none() {
                return Ok(Value::UNDEFINED);
            }
            return self.not_defined(name);
        }
        self.get(self.global, key)
    }

    fn set_global(&mut self, name: StrId, v: Value, strict: bool) -> Res<()> {
        let key = Key::Str(name);
        let shape = self.heap.obj(self.lexical).shape;
        if let Some(p) = self.heap.find(shape, key) {
            if self.heap.obj(self.lexical).slots[p.slot as usize].is_empty() {
                return self.not_ready(name);
            }
            if p.attrs & attr::W == 0 {
                let name = self.heap.text(name).to_rust();
                return self.type_error(&format!("{name} is a constant and cannot be changed"));
            }
            self.heap.obj_mut(self.lexical).slots[p.slot as usize] = v;
            return Ok(());
        }
        if strict && !self.has(self.global, key)? {
            self.not_defined(name)?;
        }
        self.put_v(Value::obj(self.global), key, v, strict)
    }

    fn with_has(&mut self, object: ObjId, key: Key) -> Res<bool> {
        if !self.has(object, key)? {
            return Ok(false);
        }
        let u = self.get(object, Key::Sym(self.syms.unscopables))?;
        if let Some(u) = u.as_obj() {
            let blocked = self.get(u, key)?;
            return Ok(!self.to_bool(blocked));
        }
        Ok(true)
    }

    // Properties

    /// The value of a property whose place is remembered.
    #[inline]
    fn cached(&self, v: Value, c: Ic) -> Option<Value> {
        if let Some(o) = v.as_obj() {
            let o = self.heap.obj(o);
            if o.shape.0 != c.shape {
                return None;
            }
            if c.holder == 0 {
                return Some(o.slots[c.slot as usize]);
            }
        } else if !(v.is_str() && c.shape == STRING_SHAPE
            || v.is_number() && c.shape == NUMBER_SHAPE)
        {
            return None;
        }
        if c.epoch == self.heap.epoch {
            Some(self.heap.obj(ObjId(c.holder)).slots[c.slot as usize])
        } else {
            None
        }
    }

    #[inline(never)]
    fn get_cached(&mut self, v: Value, name: StrId, ic: &std::cell::Cell<Ic>) -> Res<Value> {
        let key = Key::Str(name);
        let start = match v.unpack() {
            Unpacked::Obj(o) => Some((o, self.heap.obj(o).shape.0, true)),
            Unpacked::Str(_) if name != self.names.length => {
                Some((self.intr.string_proto, STRING_SHAPE, false))
            }
            Unpacked::Int(_) | Unpacked::Double(_) => {
                Some((self.intr.number_proto, NUMBER_SHAPE, false))
            }
            _ => None,
        };
        if let Some((o, shape, own)) = start
            && let Some(found) = self.remember(o, shape, own, key)
        {
            ic.set(found);
            let holder = if found.holder == 0 {
                o
            } else {
                ObjId(found.holder)
            };
            return Ok(self.heap.obj(holder).slots[found.slot as usize]);
        }
        self.get_v(v, key)
    }

    /// After a property was added the plain way: remembers how the layout changed.
    fn remember_add(&mut self, o: ObjId, before: ShapeId, ic: &std::cell::Cell<Ic>) {
        let after = self.heap.obj(o).shape;
        let s = self.heap.shape(after);
        if after != before
            && s.dict.is_none()
            && s.parent == before
            && !self.heap.obj(o).has(flag::IS_PROTO)
        {
            ic.set(Ic {
                shape: before.0,
                holder: after.0,
                slot: s.count - 1,
                epoch: self.heap.epoch,
            });
        }
    }

    #[inline(never)]
    fn set_cached(
        &mut self,
        target: Value,
        name: StrId,
        v: Value,
        strict: bool,
        ic: &std::cell::Cell<Ic>,
    ) -> Res<()> {
        let key = Key::Str(name);
        let Some(o) = target.as_obj() else {
            return self.put_v(target, key, v, strict);
        };
        let obj = self.heap.obj(o);
        let before = obj.shape;
        let plain = match &obj.kind {
            Kind::Proxy(_) | Kind::Host(_) | Kind::Namespace(_) | Kind::Typed(_) => false,
            Kind::Array => name != self.names.length,
            _ => true,
        } && !obj.has(flag::LAZY);
        self.put_v(target, key, v, strict)?;
        if !plain || self.heap.shape(before).dict.is_some() {
            return Ok(());
        }
        let after = self.heap.obj(o).shape;
        if after == before {
            // The property was there. It may still belong to a prototype with a setter.
            if let Some(p) = self.heap.find(before, key)
                && p.attrs & (attr::ACCESSOR | attr::W) == attr::W
            {
                ic.set(Ic {
                    shape: before.0,
                    holder: 0,
                    slot: p.slot,
                    epoch: 0,
                });
            }
        } else {
            self.remember_add(o, before, ic);
        }
        Ok(())
    }

    /// Elements of arrays and typed arrays, and characters.
    #[inline]
    fn fast_index(&mut self, object: Value, key: Value) -> Option<Value> {
        let i = key.as_int()?;
        let i = usize::try_from(i).ok()?;
        if let Some(o) = object.as_obj() {
            let obj = self.heap.obj(o);
            return match (&obj.kind, obj.elems.as_deref()) {
                (Kind::Array | Kind::Ordinary | Kind::Arguments, Some(Elems::Dense(v))) => {
                    let v = *v.get(i)?;
                    if v.is_empty() { None } else { Some(v) }
                }
                (Kind::Typed(_), _) => {
                    Some(crate::builtins::typed::get_elem(self, o, i).unwrap_or(Value::UNDEFINED))
                }
                _ => None,
            };
        }
        let s = object.as_str()?;
        if i >= self.heap.str_len(s) {
            return None;
        }
        let u = self.heap.flat(s).at(i);
        Some(Value::str(self.heap.unit(u)))
    }

    #[inline(never)]
    fn get_index(&mut self, object: Value, key: Value) -> Res<Value> {
        if object.is_nullish() {
            let name = if key.is_obj() {
                "?".to_string()
            } else {
                self.describe(key)
            };
            let what = if object.is_null() {
                "null"
            } else {
                "undefined"
            };
            return self.type_error(&format!("cannot read property {name} of {what}"));
        }
        let k = self.to_key(key)?;
        self.get_v(object, k)
    }

    #[inline]
    fn fast_set_index(&mut self, object: Value, key: Value, value: Value) -> bool {
        let (Some(o), Some(i)) = (object.as_obj(), key.as_int()) else {
            return false;
        };
        let proto_elems = self.heap.proto_elems;
        let obj = self.heap.obj_mut(o);
        if i < 0 || !matches!(obj.kind, Kind::Array) || obj.flags != 0 {
            return false;
        }
        let Some(Elems::Dense(v)) = obj.elems.as_deref_mut() else {
            return false;
        };
        let i = i as usize;
        if i < v.len() {
            if v[i].is_empty() {
                return false;
            }
            v[i] = value;
            return true;
        }
        if i > v.len() || obj.length as usize > i || proto_elems {
            return false;
        }
        let before = v.capacity();
        v.push(value);
        obj.length = i as u32 + 1;
        self.heap.bytes += (v.capacity() - before) * 8;
        true
    }

    #[inline(never)]
    fn set_index(&mut self, object: Value, key: Value, value: Value, strict: bool) -> Res<()> {
        if object.is_nullish() {
            let name = if key.is_obj() {
                "?".to_string()
            } else {
                self.describe(key)
            };
            let what = if object.is_null() {
                "null"
            } else {
                "undefined"
            };
            return self.type_error(&format!("cannot set property {name} of {what}"));
        }
        let k = self.to_key(key)?;
        self.put_v(object, k, value, strict)
    }

    fn get_super(&mut self, this: Value, base: Value, key: Key) -> Res<Value> {
        let Some(p) = base.as_obj() else {
            if base.is_undefined() {
                return Ok(base);
            }
            let name = self.key_text(key);
            return self.type_error(&format!("cannot read property '{name}' of null"));
        };
        self.get_with(p, key, this)
    }

    fn set_super(&mut self, this: Value, base: Value, key: Key, v: Value, strict: bool) -> Res<()> {
        let Some(p) = base.as_obj() else {
            if base.is_undefined() {
                return Ok(());
            }
            return self.type_error("cannot set a property of null");
        };
        if !self.set_with(p, key, v, this)? && strict {
            let name = self.key_text(key);
            return self.type_error(&format!("cannot assign to read only property '{name}'"));
        }
        Ok(())
    }

    fn private_name(&mut self, sym: Value) -> String {
        sym.as_sym().map_or(String::new(), |s| {
            let t = self.heap.sym(s).text;
            t.as_str()
                .map_or(String::new(), |t| self.heap.text(t).to_rust())
        })
    }

    fn get_private(&mut self, object: Value, sym: Value) -> Res<Value> {
        if let (Some(o), Some(s)) = (object.as_obj(), sym.as_sym())
            && let Some(own) = self.own_stored(o, Key::Sym(s))
        {
            if own.attrs & attr::ACCESSOR == 0 {
                return Ok(own.value);
            }
            let (get, _) = self.accessor(own.value);
            if get.is_undefined() {
                let name = self.private_name(sym);
                return self.type_error(&format!("{name} cannot be read"));
            }
            return self.call(get, object, &[]);
        }
        let name = self.private_name(sym);
        self.type_error(&format!("the object does not have {name}"))
    }

    fn set_private(&mut self, object: Value, sym: Value, v: Value) -> Res<()> {
        let name = |vm: &mut Vm| vm.private_name(sym);
        if let (Some(o), Some(s)) = (object.as_obj(), sym.as_sym())
            && let Some(own) = self.own_stored(o, Key::Sym(s))
        {
            if own.attrs & attr::ACCESSOR != 0 {
                let (_, set) = self.accessor(own.value);
                if !set.is_undefined() {
                    self.call(set, object, &[v])?;
                    return Ok(());
                }
            } else if own.attrs & attr::W != 0 {
                let shape = self.heap.obj(o).shape;
                if let Some(p) = self.heap.find(shape, Key::Sym(s)) {
                    self.heap.obj_mut(o).slots[p.slot as usize] = v;
                }
                return Ok(());
            }
            let name = name(self);
            return self.type_error(&format!("{name} cannot be changed"));
        }
        let name = name(self);
        self.type_error(&format!("the object does not have {name}"))
    }

    // Building objects

    /// Adds an element to an array that only the engine has seen yet.
    pub(crate) fn push_elem(&mut self, array: Value, v: Value) {
        let Some(a) = array.as_obj() else { return };
        let i = self.heap.obj(a).length;
        self.add(a, Key::Index(i), v, attr::ALL);
        self.heap.obj_mut(a).length = i + 1;
    }

    /// `[array iterable]`: adds everything the second gives to the first.
    fn spread(&mut self, v: Value) -> Res<()> {
        let array = self.peek(1);
        if let Some(items) = self.plain_items(v) {
            self.tick(items.len())?;
            self.reserve(items.len() * 8)?;
            items.into_iter().for_each(|v| self.push_elem(array, v));
            return Ok(());
        }
        self.for_each_of(v, |vm, v| {
            vm.push_elem(array, v);
            Ok(())
        })
    }

    /// `[array] -> [values]` and their number.
    fn spread_args(&mut self) -> usize {
        let v = self.pop();
        let items = match v.as_obj() {
            Some(a) => (0..self.heap.obj(a).length)
                .map(|i| self.elem(a, i).map_or(Value::UNDEFINED, |e| e.value))
                .collect(),
            None => Vec::new(),
        };
        self.stack.extend_from_slice(&items);
        items.len()
    }

    pub(crate) fn copy_props(&mut self, to: ObjId, source: Value, without: &[Key]) -> Res<()> {
        if source.is_nullish() {
            return Ok(());
        }
        let from = self.to_object(source)?;
        for k in self.own_keys(from)? {
            if without.contains(&k) {
                continue;
            }
            if let Some(own) = self.get_own(from, k)?
                && own.attrs & attr::E != 0
            {
                let v = self.get(from, k)?;
                self.create(to, k, v)?;
            }
        }
        Ok(())
    }

    pub(crate) fn function(&mut self, info: std::rc::Rc<FuncInfo>, env: EnvId) -> ObjId {
        let i = &self.intr;
        let proto = match (info.pre.is_async, info.pre.is_gen) {
            (false, false) => i.function_proto,
            (true, false) => i.async_function_proto,
            (false, true) => i.generator_function_proto,
            (true, true) => i.async_generator_function_proto,
        };
        let f = self.object_of(proto, Kind::Function { env, info });
        self.heap.obj_mut(f).flags |= flag::LAZY;
        f
    }

    /// Names a function after a key that was worked out.
    fn name_function(&mut self, key: Value, f: Value) -> Res<()> {
        let Some(o) = f.as_obj() else { return Ok(()) };
        let Kind::Function { info, .. } = &self.heap.obj(o).kind else {
            return Ok(());
        };
        if !info.pre.name.is_none() {
            return Ok(());
        }
        let prefix = match info.pre.kind {
            FnKind::Getter => "get ",
            FnKind::Setter => "set ",
            _ => "",
        };
        // A class may have its own static member called name.
        let name_key = Key::Str(self.names.name);
        if info.is_class()
            && self
                .own_plain(o, name_key)?
                .is_some_and(|n| n.attrs != attr::C || n.value != Value::str(self.heap.empty))
        {
            return Ok(());
        }
        let k = self.to_key(key)?;
        let text = match k {
            Key::Sym(s) => match self.heap.sym(s).text.as_str() {
                Some(t) => format!("{prefix}[{}]", self.heap.flat(t).to_rust()),
                None => prefix.to_string(),
            },
            _ => format!("{prefix}{}", self.key_text(k)),
        };
        let name = self.string(&text);
        self.define(o, name_key, Desc::data(name, attr::C))
    }

    fn class_accessor(&mut self, object: Value, key: Value, sym: Value) -> Res<()> {
        let Some(o) = object.as_obj() else {
            return Ok(());
        };
        let k = self.to_key(key)?;
        let name = self.key_text(k);
        let get = self.closure(
            &format!("get {name}"),
            0,
            |vm, a| {
                let sym = vm.captured(a, 0);
                vm.get_private(a.this, sym)
            },
            vec![sym],
        );
        let set = self.closure(
            &format!("set {name}"),
            1,
            |vm, a| {
                let sym = vm.captured(a, 0);
                let v = vm.arg(a, 0);
                vm.set_private(a.this, sym, v)?;
                Ok(Value::UNDEFINED)
            },
            vec![sym],
        );
        let d = Desc {
            get: Some(Value::obj(get)),
            set: Some(Value::obj(set)),
            mask: attr::E | attr::C,
            attrs: attr::C,
            ..Desc::default()
        };
        self.define(o, k, d)
    }

    fn template_object(&mut self, parts: &[Value]) -> Res<ObjId> {
        let cooked = parts.iter().step_by(2).copied().collect();
        let raw = parts.iter().skip(1).step_by(2).copied().collect();
        let raw = self.array(raw);
        let o = self.array(cooked);
        self.seal(raw, true)?;
        self.heap
            .add_prop(o, Key::Str(self.names.raw), Value::obj(raw), 0);
        self.seal(o, true)?;
        Ok(o)
    }

    // Classes

    fn make_class(
        &mut self,
        info: std::rc::Rc<FuncInfo>,
        env: EnvId,
        parent: Value,
    ) -> Res<(ObjId, ObjId)> {
        let (mut proto_parent, mut class_parent) =
            (self.intr.object_proto, self.intr.function_proto);
        if parent.is_null() {
            proto_parent = ObjId::NONE;
        } else if !parent.is_empty() {
            if !self.is_constructor(parent) {
                let what = self.describe(parent);
                return self.type_error(&format!("a class cannot extend {what}"));
            }
            if let Some(p) = parent.as_obj() {
                class_parent = p;
                let v = self.get(p, Key::Str(self.names.prototype))?;
                proto_parent = match v.as_obj() {
                    Some(o) => o,
                    None if v.is_null() => ObjId::NONE,
                    None => {
                        return self
                            .type_error("the prototype of the parent class is not an object");
                    }
                };
            }
        }
        let class = self.function(info.clone(), env);
        self.set_proto_of(class, class_parent)?;
        // These come first and in this order.
        let o = self.heap.obj_mut(class);
        o.flags &= !flag::LAZY;
        let n = self.names;
        let name = if info.name.get().is_none() {
            self.heap.empty
        } else {
            info.name.get()
        };
        let proto = self.object_of(proto_parent, Kind::Ordinary);
        self.heap.add_prop(
            class,
            Key::Str(n.length),
            Value::num(info.pre.length as f64),
            attr::C,
        );
        self.heap
            .add_prop(class, Key::Str(n.name), Value::str(name), attr::C);
        self.heap
            .add_prop(class, Key::Str(n.prototype), Value::obj(proto), 0);
        self.heap.add_prop(
            proto,
            Key::Str(n.constructor),
            Value::obj(class),
            attr::HIDDEN,
        );
        Ok((class, proto))
    }

    fn add_field(&mut self, list: Value, key: Key, init: Value, kind: u32) {
        let Some(l) = list.as_obj() else { return };
        let private = match key {
            Key::Sym(s) if self.heap.sym(s).private => Some(s),
            _ => None,
        };
        let Kind::Fields(all) = &mut self.heap.obj_mut(l).kind else {
            return;
        };
        let is_method = matches!(
            kind,
            field_kind::METHOD | field_kind::GETTER | field_kind::SETTER
        );
        let field = match (kind, private) {
            (field_kind::BLOCK, _) => Field {
                key: FieldKey::PrivateMethod(SymId::NONE, Value::UNDEFINED, 0),
                init,
                is_fn: true,
            },
            (_, Some(s)) if is_method => {
                // A getter and a setter belong together.
                let old = all
                    .iter_mut()
                    .find(|f| matches!(f.key, FieldKey::PrivateMethod(o, ..) if o == s));
                if let Some(Field {
                    key: FieldKey::PrivateMethod(_, other, _),
                    ..
                }) = old
                {
                    *other = init;
                    if kind == field_kind::GETTER
                        && let Some(Field {
                            key: FieldKey::PrivateMethod(_, other, _),
                            init: first,
                            ..
                        }) = all
                            .iter_mut()
                            .find(|f| matches!(f.key, FieldKey::PrivateMethod(o, ..) if o == s))
                    {
                        // `init` is the getter and `other` the setter.
                        std::mem::swap(first, other);
                    }
                    return;
                }
                let (get, set) = if kind == field_kind::SETTER {
                    (Value::UNDEFINED, init)
                } else {
                    (init, Value::UNDEFINED)
                };
                Field {
                    key: FieldKey::PrivateMethod(s, set, kind as u8),
                    init: get,
                    is_fn: false,
                }
            }
            (_, Some(s)) => Field {
                key: FieldKey::Private(s),
                init,
                is_fn: kind == field_kind::INIT,
            },
            _ => Field {
                key: FieldKey::Public(key),
                init,
                is_fn: kind == field_kind::INIT,
            },
        };
        if is_method {
            // Methods are there before the first field.
            let at = all
                .iter()
                .take_while(|f| matches!(f.key, FieldKey::PrivateMethod(s, ..) if !s.is_none()))
                .count();
            all.insert(at, field);
        } else {
            all.push(field);
        }
    }

    pub(crate) fn run_fields(&mut self, this: Value, list: Value) -> Res<()> {
        let (Some(o), Some(l)) = (this.as_obj(), list.as_obj()) else {
            return Ok(());
        };
        let mut i = 0;
        loop {
            let Kind::Fields(all) = &self.heap.obj(l).kind else {
                return Ok(());
            };
            let Some(f) = all.get(i) else { return Ok(()) };
            i += 1;
            let (init, is_fn) = (f.init, f.is_fn);
            match f.key {
                FieldKey::PrivateMethod(SymId::NONE, ..) => {
                    self.call(init, this, &[])?;
                }
                FieldKey::PrivateMethod(s, set, kind) => {
                    let (v, attrs) = if kind as u32 == field_kind::METHOD {
                        (init, 0)
                    } else {
                        (self.make_accessor(init, set), attr::ACCESSOR)
                    };
                    self.add_private(o, s, v, attrs)?;
                }
                FieldKey::Private(s) => {
                    let v = if is_fn {
                        self.call(init, this, &[])?
                    } else {
                        init
                    };
                    self.add_private(o, s, v, attr::W)?;
                }
                FieldKey::Public(k) => {
                    let mut v = init;
                    if is_fn {
                        v = self.call(init, this, &[])?;
                        self.name_field(init, k, v)?;
                    }
                    self.create(o, k, v)?;
                }
            }
        }
    }

    /// A function in `[key] = () => 1` gets its name from a key that only now is known.
    fn name_field(&mut self, init: Value, k: Key, v: Value) -> Res<()> {
        let unnamed = init.as_obj().is_some_and(|o| match &self.heap.obj(o).kind {
            Kind::Function { info, .. } => info
                .code
                .borrow()
                .as_ref()
                .is_some_and(|c| c.flags & code_flag::UNNAMED != 0),
            _ => false,
        });
        if unnamed {
            let key = self.key_value(k);
            self.name_function(key, v)?;
        }
        Ok(())
    }

    fn add_private(&mut self, o: ObjId, s: SymId, v: Value, attrs: u8) -> Res<()> {
        if self.own_stored(o, Key::Sym(s)).is_some() {
            return self.type_error("the object already has this private name");
        }
        if self.heap.obj(o).has(flag::NO_NEW) {
            return self.type_error("the object cannot get private names");
        }
        self.heap.add_prop(o, Key::Sym(s), v, attrs);
        Ok(())
    }

    // Loops

    /// The next value for the iterator that has `n` values above it. Sets its flag if it
    /// ended or failed.
    fn iter_step(&mut self, n: usize) -> Res<Value> {
        let at = self.stack.len() - 1 - n;
        let (iter, next) = (self.stack[at - 2], self.stack[at - 1]);
        self.stack[at] = Value::TRUE;
        let v = self.iter_next(iter, next)?;
        if v.is_empty() {
            return Ok(Value::UNDEFINED);
        }
        self.stack[at] = Value::FALSE;
        Ok(v)
    }

    /// Everything a `for in` goes through, as an iterator object.
    fn for_in_list(&mut self, v: Value) -> Res<Value> {
        let mut keys = Vec::new();
        let mut object = ObjId::NONE;
        if !v.is_nullish() {
            object = self.to_object(v)?;
            // Names hidden by an object closer to the start are skipped.
            let mut seen: std::collections::HashSet<Key> = std::collections::HashSet::new();
            let mut cur = object;
            while !cur.is_none() {
                let own = self.own_keys(cur)?;
                let proto = self.proto_of(cur)?;
                self.tick(own.len())?;
                for k in own {
                    if matches!(k, Key::Sym(_)) {
                        continue;
                    }
                    let Some(p) = self.get_own(cur, k)? else {
                        continue;
                    };
                    let new = proto.is_none() && seen.is_empty() || seen.insert(k);
                    if new && p.attrs & attr::E != 0 {
                        let k = self.key_value(k);
                        // A proxy further up can run scripts.
                        keys.push(self.hold(k));
                    }
                }
                cur = proto;
            }
        }
        keys.reverse();
        // The last value is the object itself.
        let object = if object.is_none() {
            Value::NULL
        } else {
            Value::obj(object)
        };
        let c = NativeClosure {
            def: NativeDef {
                name: "",
                len: 0,
                ctor: false,
                f: |_, _| Ok(Value::UNDEFINED),
                extra: "",
            },
            name: self.heap.empty,
            data: keys,
        };
        let list = self.object_of(ObjId::NONE, Kind::Closure(Box::new(c)));
        self.heap
            .add_prop(list, Key::Str(self.names.object), object, 0);
        Ok(Value::obj(list))
    }

    /// The next key, or `EMPTY`. Properties that were deleted are left out.
    fn for_in_next(&mut self, list: Value) -> Res<Value> {
        let Some(l) = list.as_obj() else {
            return Ok(Value::EMPTY);
        };
        loop {
            let obj = self.heap.obj_mut(l);
            let object = obj.slots.first().copied().unwrap_or(Value::NULL);
            let Kind::Closure(c) = &mut obj.kind else {
                return Ok(Value::EMPTY);
            };
            let Some(key) = c.data.pop() else {
                return Ok(Value::EMPTY);
            };
            self.temp.push(key);
            let Some(o) = object.as_obj() else {
                return Ok(Value::EMPTY);
            };
            let k = self.to_key(key)?;
            if self.has(o, k)? {
                return Ok(key);
            }
        }
    }
}
