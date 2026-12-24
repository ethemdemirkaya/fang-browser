//! Conversions between types and the operators.

use std::cmp::Ordering;

use crate::bigint::Big;
use crate::number;
use crate::object::*;
use crate::op;
use crate::value::*;
use crate::vm::{Res, Vm};

#[derive(Clone, Copy, PartialEq)]
pub enum Hint {
    Default,
    Number,
    String,
}

/// The longest string there may be.
pub(crate) const MAX_STRING: usize = (1 << 29) - 24;

/// A number of either kind.
pub(crate) enum Numeric {
    Num(f64),
    Big(BigId),
}

impl Vm {
    pub fn to_bool(&self, v: Value) -> bool {
        match v.unpack() {
            Unpacked::Bool(b) => b,
            Unpacked::Undefined | Unpacked::Null | Unpacked::Empty => false,
            Unpacked::Int(i) => i != 0,
            Unpacked::Double(d) => !(d == 0.0 || d.is_nan()),
            Unpacked::Str(s) => self.heap.str_len(s) != 0,
            Unpacked::Big(b) => !self.heap.get_big(b).is_zero(),
            Unpacked::Sym(_) => true,
            Unpacked::Obj(o) => !self.heap.obj(o).has(flag::HTMLDDA),
        }
    }

    pub fn to_primitive(&mut self, v: Value, hint: Hint) -> Res<Value> {
        let Some(o) = v.as_obj() else { return Ok(v) };
        let f = self.get_method(v, Key::Sym(self.syms.to_primitive))?;
        if !f.is_undefined() {
            let hint = match hint {
                Hint::Default => self.names.default,
                Hint::Number => self.names.number,
                Hint::String => self.names.string,
            };
            let r = self.call(f, v, &[Value::str(hint)])?;
            if r.is_obj() {
                return self.type_error("cannot convert object to primitive value");
            }
            return Ok(r);
        }
        self.ordinary_to_primitive(o, hint)
    }

    pub(crate) fn ordinary_to_primitive(&mut self, o: ObjId, hint: Hint) -> Res<Value> {
        let v = Value::obj(o);
        let mut names = [self.names.value_of, self.names.to_string];
        if hint == Hint::String {
            names.reverse();
        }
        for name in names {
            let f = self.get(o, Key::Str(name))?;
            if self.is_callable(f) {
                let r = self.call(f, v, &[])?;
                if !r.is_obj() {
                    return Ok(r);
                }
            }
        }
        self.type_error("cannot convert object to primitive value")
    }

    pub fn to_number(&mut self, v: Value) -> Res<f64> {
        match v.unpack() {
            Unpacked::Int(i) => Ok(i as f64),
            Unpacked::Double(d) => Ok(d),
            Unpacked::Undefined | Unpacked::Empty => Ok(f64::NAN),
            Unpacked::Null => Ok(0.0),
            Unpacked::Bool(b) => Ok(b as u8 as f64),
            Unpacked::Str(s) => Ok(number::parse(self.heap.flat(s))),
            Unpacked::Sym(_) => self.type_error("cannot convert a symbol to a number"),
            Unpacked::Big(_) => self.type_error("cannot convert a BigInt to a number"),
            Unpacked::Obj(_) => {
                let p = self.to_primitive(v, Hint::Number)?;
                self.to_number(p)
            }
        }
    }

    pub(crate) fn to_numeric(&mut self, v: Value) -> Res<Numeric> {
        if let Some(n) = v.as_num() {
            return Ok(Numeric::Num(n));
        }
        let p = self.to_primitive(v, Hint::Number)?;
        match p.as_big() {
            Some(b) => Ok(Numeric::Big(b)),
            None => Ok(Numeric::Num(self.to_number(p)?)),
        }
    }

    /// The number without its fraction. NaN becomes 0.
    pub fn to_integer(&mut self, v: Value) -> Res<f64> {
        if let Some(i) = v.as_int() {
            return Ok(i as f64);
        }
        let n = self.to_number(v)?;
        Ok(if n.is_nan() { 0.0 } else { n.trunc() + 0.0 })
    }

    pub fn to_int32(&mut self, v: Value) -> Res<i32> {
        match v.as_int() {
            Some(i) => Ok(i),
            None => Ok(number::to_int32(self.to_number(v)?)),
        }
    }

    pub fn to_uint32(&mut self, v: Value) -> Res<u32> {
        Ok(self.to_int32(v)? as u32)
    }

    pub(crate) fn to_length(&mut self, v: Value) -> Res<f64> {
        Ok(self.to_integer(v)?.clamp(0.0, 9007199254740991.0))
    }

    pub(crate) fn to_index(&mut self, v: Value) -> Res<usize> {
        let n = self.to_integer(v)?;
        if !(0.0..=9007199254740991.0).contains(&n) {
            return self.range_error("invalid index");
        }
        Ok(n as usize)
    }

    /// A place from the start, or from the end if negative, kept inside `0..=len`.
    pub(crate) fn relative(&mut self, v: Value, len: f64, default: f64) -> Res<f64> {
        if v.is_undefined() {
            return Ok(default);
        }
        let n = self.to_integer(v)?;
        Ok(if n < 0.0 {
            (len + n).max(0.0)
        } else {
            n.min(len)
        })
    }

    pub fn to_string(&mut self, v: Value) -> Res<StrId> {
        let n = &self.names;
        Ok(match v.unpack() {
            Unpacked::Str(s) => s,
            Unpacked::Undefined | Unpacked::Empty => n.kw_undefined,
            Unpacked::Null => n.kw_null,
            Unpacked::Bool(true) => n.kw_true,
            Unpacked::Bool(false) => n.kw_false,
            Unpacked::Int(i) => {
                if (0..10).contains(&i) {
                    return Ok(self.heap.unit(b'0' as u16 + i as u16));
                }
                let s = self.heap.str(&i.to_string());
                self.temp.push(Value::str(s));
                s
            }
            Unpacked::Double(d) => {
                let s = self.heap.str(&number::to_string(d));
                self.temp.push(Value::str(s));
                s
            }
            Unpacked::Big(b) => {
                self.tick(self.heap.get_big(b).len().pow(2) / 64)?;
                let s = self.heap.get_big(b).to_string_radix(10);
                let s = self.heap.str(&s);
                self.temp.push(Value::str(s));
                s
            }
            Unpacked::Sym(_) => return self.type_error("cannot convert a symbol to a string"),
            Unpacked::Obj(_) => {
                let p = self.to_primitive(v, Hint::String)?;
                return self.to_string(p);
            }
        })
    }

    /// The text of a value, as Rust text.
    pub fn to_text(&mut self, v: Value) -> Res<String> {
        let s = self.to_string(v)?;
        Ok(self.heap.flat(s).to_rust())
    }

    pub fn to_object(&mut self, v: Value) -> Res<ObjId> {
        let i = &self.intr;
        let proto = match v.unpack() {
            Unpacked::Obj(o) => return Ok(o),
            Unpacked::Undefined | Unpacked::Null | Unpacked::Empty => {
                return self.type_error("cannot convert undefined or null to object");
            }
            Unpacked::Str(_) => i.string_proto,
            Unpacked::Int(_) | Unpacked::Double(_) => i.number_proto,
            Unpacked::Bool(_) => i.boolean_proto,
            Unpacked::Sym(_) => i.symbol_proto,
            Unpacked::Big(_) => i.bigint_proto,
        };
        Ok(self.object_of(proto, Kind::Prim(v)))
    }

    /// The object of a native method that was called on something else.
    pub(crate) fn this_obj(&mut self, v: Value) -> Res<ObjId> {
        match v.as_obj() {
            Some(o) => Ok(o),
            None => self.type_error("this is not an object"),
        }
    }

    // Comparing

    pub(crate) fn same_str(&mut self, a: StrId, b: StrId) -> bool {
        if a == b {
            return true;
        }
        if self.heap.str_len(a) != self.heap.str_len(b) {
            return false;
        }
        if self.heap.strings.get(a.0).atom && self.heap.strings.get(b.0).atom {
            return false;
        }
        self.heap.flat(a);
        self.heap.flat(b);
        self.heap.text(a).same(self.heap.text(b))
    }

    pub fn strict_eq(&mut self, a: Value, b: Value) -> bool {
        if let (Some(x), Some(y)) = (a.as_num(), b.as_num()) {
            return x == y;
        }
        if a == b {
            return true;
        }
        match (a.unpack(), b.unpack()) {
            (Unpacked::Str(x), Unpacked::Str(y)) => self.same_str(x, y),
            (Unpacked::Big(x), Unpacked::Big(y)) => self.heap.get_big(x) == self.heap.get_big(y),
            _ => false,
        }
    }

    pub fn same_value(&mut self, a: Value, b: Value) -> bool {
        match (a.as_num(), b.as_num()) {
            (Some(x), Some(y)) => {
                x == y && x.is_sign_negative() == y.is_sign_negative() || x.is_nan() && y.is_nan()
            }
            _ => self.strict_eq(a, b),
        }
    }

    pub(crate) fn same_value_zero(&mut self, a: Value, b: Value) -> bool {
        self.strict_eq(a, b) || a == Value::NAN && b == Value::NAN
    }

    pub fn loose_eq(&mut self, a: Value, b: Value) -> Res<bool> {
        use Unpacked as U;
        let dda = |vm: &Vm, v: Value| {
            v.as_obj()
                .is_some_and(|o| vm.heap.obj(o).has(flag::HTMLDDA))
        };
        Ok(match (a.unpack(), b.unpack()) {
            (U::Undefined | U::Null, U::Undefined | U::Null) => true,
            (U::Undefined | U::Null, _) => dda(self, b),
            (_, U::Undefined | U::Null) => dda(self, a),
            (U::Int(_) | U::Double(_), U::Str(_)) | (U::Str(_), U::Int(_) | U::Double(_)) => {
                self.to_number(a)? == self.to_number(b)?
            }
            (U::Big(x), U::Str(s)) | (U::Str(s), U::Big(x)) => {
                let text = self.heap.flat(s).to_rust();
                Big::parse(&text).is_some_and(|y| *self.heap.get_big(x) == y)
            }
            (U::Bool(x), _) if !b.is_bool() => self.loose_eq(Value::int(x as i32), b)?,
            (_, U::Bool(y)) if !a.is_bool() => self.loose_eq(a, Value::int(y as i32))?,
            (U::Obj(_), U::Obj(_)) => a == b,
            (U::Obj(_), _) => {
                let p = self.to_primitive(a, Hint::Default)?;
                self.loose_eq(p, b)?
            }
            (_, U::Obj(_)) => {
                let p = self.to_primitive(b, Hint::Default)?;
                self.loose_eq(a, p)?
            }
            (U::Big(x), U::Int(_) | U::Double(_)) => self.big_equals(x, b),
            (U::Int(_) | U::Double(_), U::Big(y)) => self.big_equals(y, a),
            _ => self.strict_eq(a, b),
        })
    }

    fn big_equals(&self, b: BigId, n: Value) -> bool {
        n.as_num()
            .is_some_and(|n| !n.is_nan() && self.heap.get_big(b).cmp_f64(n) == Ordering::Equal)
    }

    /// How two values are ordered. `None` if they are not, because one is NaN.
    pub(crate) fn compare(
        &mut self,
        a: Value,
        b: Value,
        left_first: bool,
    ) -> Res<Option<Ordering>> {
        if let (Some(x), Some(y)) = (a.as_num(), b.as_num()) {
            return Ok(x.partial_cmp(&y));
        }
        let (a, b) = if left_first {
            let a = self.to_primitive(a, Hint::Number)?;
            (a, self.to_primitive(b, Hint::Number)?)
        } else {
            let b = self.to_primitive(b, Hint::Number)?;
            (self.to_primitive(a, Hint::Number)?, b)
        };
        if let (Some(x), Some(y)) = (a.as_str(), b.as_str()) {
            self.heap.flat(x);
            self.heap.flat(y);
            return Ok(Some(self.heap.text(x).compare(self.heap.text(y))));
        }
        // A big integer and a text: the text must be a whole number too.
        let text_big = |vm: &mut Vm, s: StrId| {
            let t = vm.heap.flat(s).to_rust();
            Big::parse(&t)
        };
        if let (Some(x), Some(y)) = (a.as_big(), b.as_str()) {
            return Ok(text_big(self, y).map(|y| self.heap.get_big(x).cmp(&y)));
        }
        if let (Some(x), Some(y)) = (a.as_str(), b.as_big()) {
            return Ok(text_big(self, x).map(|x| x.cmp(self.heap.get_big(y))));
        }
        let x = self.to_numeric(a)?;
        let y = self.to_numeric(b)?;
        Ok(match (x, y) {
            (Numeric::Num(x), Numeric::Num(y)) => x.partial_cmp(&y),
            (Numeric::Big(x), Numeric::Big(y)) => {
                Some(self.heap.get_big(x).cmp(self.heap.get_big(y)))
            }
            (Numeric::Big(x), Numeric::Num(y)) => {
                (!y.is_nan()).then(|| self.heap.get_big(x).cmp_f64(y))
            }
            (Numeric::Num(x), Numeric::Big(y)) => {
                (!x.is_nan()).then(|| self.heap.get_big(y).cmp_f64(x).reverse())
            }
        })
    }

    pub(crate) fn less(&mut self, o: u8, a: Value, b: Value) -> Res<bool> {
        let r = self.compare(a, b, true)?;
        Ok(match o {
            op::LT => r == Some(Ordering::Less),
            op::GT => r == Some(Ordering::Greater),
            op::LE => matches!(r, Some(Ordering::Less | Ordering::Equal)),
            _ => matches!(r, Some(Ordering::Greater | Ordering::Equal)),
        })
    }

    // Calculating

    pub(crate) fn add_strings(&mut self, a: StrId, b: StrId) -> Res<StrId> {
        if self.heap.str_len(a) + self.heap.str_len(b) > MAX_STRING {
            return self.range_error("string is too long");
        }
        Ok(self.heap.concat(a, b))
    }

    pub(crate) fn add_values(&mut self, a: Value, b: Value) -> Res<Value> {
        let a = self.to_primitive(a, Hint::Default)?;
        let b = self.to_primitive(b, Hint::Default)?;
        if a.is_str() || b.is_str() {
            let a = self.to_string(a)?;
            let b = self.to_string(b)?;
            return Ok(Value::str(self.add_strings(a, b)?));
        }
        self.arithmetic(op::ADD, a, b)
    }

    /// Any operator on two numbers but `+` with texts.
    pub(crate) fn arithmetic(&mut self, o: u8, a: Value, b: Value) -> Res<Value> {
        let x = self.to_numeric(a)?;
        let y = self.to_numeric(b)?;
        match (x, y) {
            (Numeric::Num(x), Numeric::Num(y)) => Ok(Value::num(calculate(o, x, y))),
            (Numeric::Big(x), Numeric::Big(y)) => self.big_arithmetic(o, x, y),
            _ => self.type_error("cannot mix BigInt and other types"),
        }
    }

    fn big_arithmetic(&mut self, o: u8, x: BigId, y: BigId) -> Res<Value> {
        let (x, y) = (self.heap.get_big(x).clone(), self.heap.get_big(y).clone());
        let work = match o {
            op::MUL | op::DIV | op::MOD | op::POW => x.len() * y.len() / 16,
            _ => (x.len() + y.len()) / 16,
        };
        self.tick(work)?;
        let shift = |by: &Big, sign: i64| {
            let n = if by.len() > 1 {
                i64::MAX / 2
            } else {
                by.wrap_u64() as i64
            };
            let n = if by.len() > 1 && by.is_neg() { -n } else { n };
            n * sign
        };
        let r = match o {
            op::ADD => Some(x.add(&y)),
            op::SUB => Some(x.sub(&y)),
            op::MUL => Some(x.mul(&y)),
            op::DIV | op::MOD => {
                if y.is_zero() {
                    return self.range_error("division by zero");
                }
                let (q, r) = x.div_rem(&y);
                Some(if o == op::DIV { q } else { r })
            }
            op::POW => {
                if y.is_neg() {
                    return self.range_error("exponent must not be negative");
                }
                x.pow(if y.len() > 2 { u64::MAX } else { y.wrap_u64() })
            }
            op::SHL => x.shift(shift(&y, 1)),
            op::SHR => x.shift(shift(&y, -1)),
            op::AND => Some(x.bits(&y, |a, b| a & b)),
            op::OR => Some(x.bits(&y, |a, b| a | b)),
            op::XOR => Some(x.bits(&y, |a, b| a ^ b)),
            _ => return self.type_error("BigInt has no unsigned shift, use >> instead"),
        };
        match r {
            Some(r) if r.len() <= crate::bigint::MAX_DIGITS => {
                self.reserve(r.bytes())?;
                let v = self.heap.big(r);
                Ok(self.hold(v))
            }
            _ => self.range_error("BigInt is too big"),
        }
    }

    /// Operators with one operand: `-`, `~`, `++` and `--`.
    pub(crate) fn unary(&mut self, o: u8, v: Value) -> Res<Value> {
        Ok(match self.to_numeric(v)? {
            Numeric::Num(n) => Value::num(match o {
                op::NEG => -n,
                op::BIT_NOT => !number::to_int32(n) as f64,
                op::INC => n + 1.0,
                op::DEC => n - 1.0,
                _ => n,
            }),
            Numeric::Big(b) => {
                let x = self.heap.get_big(b);
                let one = Big::from_i64(1);
                let r = match o {
                    op::NEG => x.negate(),
                    op::BIT_NOT => x.negate().sub(&one),
                    op::INC => x.add(&one),
                    op::DEC => x.sub(&one),
                    _ => return Ok(Value::big(b)),
                };
                self.heap.big(r)
            }
        })
    }

    pub(crate) fn type_of(&self, v: Value) -> StrId {
        let n = &self.names;
        match v.unpack() {
            Unpacked::Undefined | Unpacked::Empty => n.kw_undefined,
            Unpacked::Null => n.object,
            Unpacked::Bool(_) => n.boolean,
            Unpacked::Int(_) | Unpacked::Double(_) => n.number,
            Unpacked::Str(_) => n.string,
            Unpacked::Sym(_) => n.symbol,
            Unpacked::Big(_) => n.bigint,
            Unpacked::Obj(o) if self.heap.obj(o).has(flag::HTMLDDA) => n.kw_undefined,
            Unpacked::Obj(_) if self.is_callable(v) => n.function,
            Unpacked::Obj(_) => n.object,
        }
    }

    pub(crate) fn instance_of(&mut self, v: Value, class: Value) -> Res<bool> {
        if !class.is_obj() {
            return self.type_error("the right side of instanceof is not an object");
        }
        let f = self.get_method(class, Key::Sym(self.syms.has_instance))?;
        if !f.is_undefined() {
            if f == self.intr.function_has_instance {
                return self.ordinary_instance(class, v);
            }
            let r = self.call(f, class, &[v])?;
            return Ok(self.to_bool(r));
        }
        if !self.is_callable(class) {
            return self.type_error("the right side of instanceof is not callable");
        }
        self.ordinary_instance(class, v)
    }

    pub(crate) fn ordinary_instance(&mut self, class: Value, v: Value) -> Res<bool> {
        let Some(c) = class.as_obj().filter(|_| self.is_callable(class)) else {
            return Ok(false);
        };
        if let Kind::Bound(b) = &self.heap.obj(c).kind {
            let target = Value::obj(b.target);
            return self.instance_of(v, target);
        }
        let Some(mut o) = v.as_obj() else {
            return Ok(false);
        };
        let p = self.get(c, Key::Str(self.names.prototype))?;
        let Some(p) = p.as_obj() else {
            return self.type_error("the prototype of the class is not an object");
        };
        loop {
            o = self.proto_of(o)?;
            if o.is_none() {
                return Ok(false);
            }
            if o == p {
                return Ok(true);
            }
            self.tick(1)?;
        }
    }

    pub(crate) fn has_in(&mut self, key: Value, object: Value) -> Res<bool> {
        let Some(o) = object.as_obj() else {
            return self.type_error("the right side of 'in' is not an object");
        };
        let k = self.to_key(key)?;
        self.has(o, k)
    }
}

/// Operators on plain numbers.
#[inline]
pub(crate) fn calculate(o: u8, x: f64, y: f64) -> f64 {
    let int = number::to_int32;
    match o {
        op::ADD => x + y,
        op::SUB => x - y,
        op::MUL => x * y,
        op::DIV => x / y,
        op::MOD => {
            // Whole numbers are much faster this way.
            if y != 0.0
                && x > 0.0
                && x < 9e15
                && y.abs() < 9e15
                && x.fract() == 0.0
                && y.fract() == 0.0
            {
                return (x as u64 % y.abs() as u64) as f64;
            }
            x % y
        }
        op::POW => number::pow(x, y),
        op::SHL => (int(x) << (int(y) & 31)) as f64,
        op::SHR => (int(x) >> (int(y) & 31)) as f64,
        op::USHR => ((int(x) as u32) >> (int(y) & 31)) as f64,
        op::AND => (int(x) & int(y)) as f64,
        op::OR => (int(x) | int(y)) as f64,
        _ => (int(x) ^ int(y)) as f64,
    }
}
