//! One JavaScript value in 64 bits.
//!
//! Numbers are stored as they are. Everything else uses bit patterns that no number needs:
//! the top 16 bits tell the type and the low 32 bits hold an integer or an index into the
//! heap. An index is half the size of a pointer and cannot point to foreign memory.

macro_rules! ids {
    ($($(#[$doc:meta])* $name:ident),*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
        pub struct $name(pub(crate) u32);
        impl $name {
            /// No object. The heap never gives out index 0.
            #[allow(dead_code)]
            pub(crate) const NONE: Self = Self(0);
            #[allow(dead_code)]
            pub(crate) fn is_none(self) -> bool { self.0 == 0 }
        }
    )*};
}
ids!(
    /// An object on the heap.
    ObjId,
    /// A string on the heap.
    StrId,
    /// A symbol on the heap.
    SymId,
    /// A big integer on the heap.
    BigId,
    /// A set of captured variables on the heap.
    EnvId,
    /// The layout of an object.
    ShapeId
);

const INT: u64 = 0xFFF9 << 48;
const SPECIAL: u64 = 0xFFFA << 48;
const OBJ: u64 = 0xFFFB << 48;
const STR: u64 = 0xFFFC << 48;
const SYM: u64 = 0xFFFD << 48;
const BIG: u64 = 0xFFFE << 48;
const TAG: u64 = 0xFFFF << 48;

/// A JavaScript value.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Value(u64);

/// A value taken apart, for matching.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Unpacked {
    Undefined,
    Null,
    Bool(bool),
    Int(i32),
    Double(f64),
    Str(StrId),
    Sym(SymId),
    Big(BigId),
    Obj(ObjId),
    /// A hole in an array or a variable that is not ready yet. Scripts never see it.
    Empty,
}

impl Value {
    pub const UNDEFINED: Value = Value(SPECIAL);
    pub const NULL: Value = Value(SPECIAL | 1);
    pub const FALSE: Value = Value(SPECIAL | 2);
    pub const TRUE: Value = Value(SPECIAL | 3);
    pub(crate) const EMPTY: Value = Value(SPECIAL | 4);
    pub const NAN: Value = Value(0x7FF8 << 48);

    pub const fn int(i: i32) -> Value {
        Value(INT | i as u32 as u64)
    }

    /// A number. Small whole numbers are kept as integers, which are faster to work with.
    pub fn num(n: f64) -> Value {
        let i = n as i32;
        if i as f64 == n && (i != 0 || n.is_sign_positive()) {
            Value::int(i)
        } else if n.is_nan() {
            Value::NAN
        } else {
            Value(n.to_bits())
        }
    }

    pub const fn bool(b: bool) -> Value {
        if b { Value::TRUE } else { Value::FALSE }
    }

    pub const fn obj(o: ObjId) -> Value {
        Value(OBJ | o.0 as u64)
    }

    pub const fn str(s: StrId) -> Value {
        Value(STR | s.0 as u64)
    }

    pub const fn sym(s: SymId) -> Value {
        Value(SYM | s.0 as u64)
    }

    pub const fn big(b: BigId) -> Value {
        Value(BIG | b.0 as u64)
    }

    pub fn unpack(self) -> Unpacked {
        let low = self.0 as u32;
        match self.0 & TAG {
            INT => Unpacked::Int(low as i32),
            SPECIAL => match low {
                0 => Unpacked::Undefined,
                1 => Unpacked::Null,
                2 => Unpacked::Bool(false),
                3 => Unpacked::Bool(true),
                _ => Unpacked::Empty,
            },
            OBJ => Unpacked::Obj(ObjId(low)),
            STR => Unpacked::Str(StrId(low)),
            SYM => Unpacked::Sym(SymId(low)),
            BIG => Unpacked::Big(BigId(low)),
            _ => Unpacked::Double(f64::from_bits(self.0)),
        }
    }

    pub fn is_undefined(self) -> bool {
        self == Value::UNDEFINED
    }

    pub fn is_null(self) -> bool {
        self == Value::NULL
    }

    pub fn is_nullish(self) -> bool {
        self.0 & !1 == SPECIAL
    }

    pub(crate) fn is_empty(self) -> bool {
        self == Value::EMPTY
    }

    pub(crate) fn is_int(self) -> bool {
        self.0 & TAG == INT
    }

    pub fn is_number(self) -> bool {
        self.0 < SPECIAL
    }

    pub fn is_str(self) -> bool {
        self.0 & TAG == STR
    }

    pub fn is_obj(self) -> bool {
        self.0 & TAG == OBJ
    }

    pub fn is_bool(self) -> bool {
        self == Value::TRUE || self == Value::FALSE
    }

    pub(crate) fn as_int(self) -> Option<i32> {
        if self.is_int() {
            Some(self.0 as u32 as i32)
        } else {
            None
        }
    }

    /// The number, if this is one. Nothing is converted.
    pub fn as_num(self) -> Option<f64> {
        if self.0 < INT {
            Some(f64::from_bits(self.0))
        } else {
            self.as_int().map(f64::from)
        }
    }

    pub fn as_obj(self) -> Option<ObjId> {
        if self.is_obj() {
            Some(ObjId(self.0 as u32))
        } else {
            None
        }
    }

    pub fn as_str(self) -> Option<StrId> {
        if self.is_str() {
            Some(StrId(self.0 as u32))
        } else {
            None
        }
    }

    pub fn as_sym(self) -> Option<SymId> {
        if self.0 & TAG == SYM {
            Some(SymId(self.0 as u32))
        } else {
            None
        }
    }

    pub(crate) fn as_big(self) -> Option<BigId> {
        if self.0 & TAG == BIG {
            Some(BigId(self.0 as u32))
        } else {
            None
        }
    }

    /// The bits, to hash values that are the same only if they are identical.
    pub(crate) fn bits(self) -> u64 {
        self.0
    }
}

impl std::fmt::Debug for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.unpack().fmt(f)
    }
}

impl From<bool> for Value {
    fn from(b: bool) -> Value {
        Value::bool(b)
    }
}

impl From<f64> for Value {
    fn from(n: f64) -> Value {
        Value::num(n)
    }
}

impl From<ObjId> for Value {
    fn from(o: ObjId) -> Value {
        Value::obj(o)
    }
}

impl From<StrId> for Value {
    fn from(s: StrId) -> Value {
        Value::str(s)
    }
}

/// The name of a property.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Key {
    /// An array index, 0 to 2^32 - 2.
    Index(u32),
    /// An interned string that is not an array index.
    Str(StrId),
    Sym(SymId),
}

impl Key {
    /// Shapes keep keys in 32 bits. They never hold an index.
    pub(crate) fn pack(self) -> u32 {
        match self {
            Key::Str(s) => s.0 << 1,
            Key::Sym(s) => s.0 << 1 | 1,
            Key::Index(_) => unreachable!("indexes are kept in the elements"),
        }
    }

    pub(crate) fn unpack(bits: u32) -> Key {
        if bits & 1 == 0 {
            Key::Str(StrId(bits >> 1))
        } else {
            Key::Sym(SymId(bits >> 1))
        }
    }
}

/// Turns `Value::bits` back into the value.
pub(crate) fn from_bits(bits: u64) -> Value {
    Value(bits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_keep_their_value() {
        for n in [
            0.0,
            1.0,
            -1.0,
            0.5,
            2147483647.0,
            2147483648.0,
            -2147483648.0,
            1e308,
            f64::INFINITY,
        ] {
            assert_eq!(Value::num(n).as_num(), Some(n));
            assert!(Value::num(n).is_number());
        }
        assert!(Value::num(-0.0).as_num().unwrap().is_sign_negative());
        assert!(Value::num(f64::NAN).as_num().unwrap().is_nan());
        assert!(Value::num(-f64::NAN).is_number());
        assert!(Value::num(7.0).is_int());
    }

    #[test]
    fn types_do_not_mix() {
        let all = [
            Value::UNDEFINED,
            Value::NULL,
            Value::TRUE,
            Value::int(3),
            Value::num(1.5),
            Value::obj(ObjId(3)),
            Value::str(StrId(3)),
            Value::sym(SymId(3)),
            Value::big(BigId(3)),
        ];
        for (i, a) in all.iter().enumerate() {
            for (j, b) in all.iter().enumerate() {
                assert_eq!(a.unpack() == b.unpack(), i == j);
            }
        }
        assert!(Value::NULL.is_nullish() && !Value::FALSE.is_nullish());
    }
}
