//! Strings. JavaScript counts UTF-16 units. A string whose units all fit in one byte is
//! kept in bytes, which halves the memory for most pages.

use crate::value::StrId;

/// How a string is stored. `Wide` is used only when at least one unit does not fit in a
/// byte, so two equal strings are always stored the same way.
pub(crate) enum Repr {
    /// ASCII text of the program itself.
    Static(&'static str),
    Latin(Box<[u8]>),
    Wide(Box<[u16]>),
    /// Two strings that were added but not joined yet. Building a text in a loop would
    /// copy everything each time otherwise.
    Rope(StrId, StrId, u32),
}

pub(crate) struct Str {
    pub repr: Repr,
    /// Interned: there is no other interned string with this text.
    pub atom: bool,
}

/// The text of a string.
#[derive(Clone, Copy)]
pub enum Text<'a> {
    Latin(&'a [u8]),
    Wide(&'a [u16]),
}

impl<'a> Text<'a> {
    pub fn len(self) -> usize {
        match self {
            Text::Latin(b) => b.len(),
            Text::Wide(w) => w.len(),
        }
    }

    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// The unit at a position that must exist.
    pub fn at(self, i: usize) -> u16 {
        match self {
            Text::Latin(b) => b[i] as u16,
            Text::Wide(w) => w[i],
        }
    }

    pub fn get(self, i: usize) -> Option<u16> {
        if i < self.len() {
            Some(self.at(i))
        } else {
            None
        }
    }

    /// The code point at a position and how many units it takes. A lone half of a pair is
    /// given as it is.
    pub fn code_point(self, i: usize) -> (u32, usize) {
        let first = self.at(i) as u32;
        if (0xD800..0xDC00).contains(&first)
            && let Some(second) = self.get(i + 1)
            && (0xDC00..0xE000).contains(&second)
        {
            return (
                0x10000 + ((first - 0xD800) << 10) + (second as u32 - 0xDC00),
                2,
            );
        }
        (first, 1)
    }

    /// The place `i`, or the one before it if `i` is between the halves of a pair.
    pub fn pair_start(self, i: usize) -> usize {
        let second = self.get(i).is_some_and(|u| (0xDC00..0xE000).contains(&u));
        if second && i > 0 && self.code_point(i - 1).1 == 2 {
            i - 1
        } else {
            i
        }
    }

    pub fn slice(self, from: usize, to: usize) -> Text<'a> {
        match self {
            Text::Latin(b) => Text::Latin(&b[from..to]),
            Text::Wide(w) => Text::Wide(&w[from..to]),
        }
    }

    pub fn units(self) -> impl DoubleEndedIterator<Item = u16> + 'a {
        (0..self.len()).map(move |i| self.at(i))
    }

    pub fn to_units(self) -> Vec<u16> {
        match self {
            Text::Latin(b) => b.iter().map(|&b| b as u16).collect(),
            Text::Wide(w) => w.to_vec(),
        }
    }

    /// Rust text. Lone halves of pairs become the replacement character.
    pub fn to_rust(self) -> String {
        match self {
            Text::Latin(b) => b.iter().map(|&b| b as char).collect(),
            Text::Wide(w) => String::from_utf16_lossy(w),
        }
    }

    pub fn same(self, other: Text) -> bool {
        match (self, other) {
            (Text::Latin(a), Text::Latin(b)) => a == b,
            (Text::Wide(a), Text::Wide(b)) => a == b,
            // Slices of wide strings may hold only narrow units.
            _ => self.len() == other.len() && self.units().eq(other.units()),
        }
    }

    pub fn is(self, text: &str) -> bool {
        self.same(Text::Latin(text.as_bytes()))
    }

    pub fn compare(self, other: Text) -> std::cmp::Ordering {
        match (self, other) {
            (Text::Latin(a), Text::Latin(b)) => a.cmp(b),
            (Text::Wide(a), Text::Wide(b)) => a.cmp(b),
            _ => self.units().cmp(other.units()),
        }
    }

    pub fn hash(self) -> u32 {
        let mut h = 0x811C_9DC5u32;
        let mut add = |u: u16| h = (h ^ u as u32).wrapping_mul(0x0100_0193);
        match self {
            Text::Latin(b) => b.iter().for_each(|&b| add(b as u16)),
            Text::Wide(w) => w.iter().for_each(|&u| add(u)),
        }
        h
    }

    /// The first place of `needle` at or after `from`.
    pub fn find(self, needle: Text, from: usize) -> Option<usize> {
        let (n, m) = (self.len(), needle.len());
        if from > n || m > n - from {
            return None;
        }
        if m == 0 {
            return Some(from);
        }
        let first = needle.at(0);
        let last = n - m;
        let mut i = from;
        while i <= last {
            let next = match self {
                Text::Latin(b) => {
                    let first = u8::try_from(first).ok()?;
                    b[i..=last].iter().position(|&x| x == first)
                }
                Text::Wide(w) => w[i..=last].iter().position(|&x| x == first),
            };
            i += next?;
            if self.slice(i, i + m).same(needle) {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    /// The last place of `needle` at or before `from`.
    pub fn rfind(self, needle: Text, from: usize) -> Option<usize> {
        let last = self.len().checked_sub(needle.len())?;
        (0..=last.min(from))
            .rev()
            .find(|&i| self.slice(i, i + needle.len()).same(needle))
    }

    /// The array index this text spells, such as "12" but not "012".
    pub fn array_index(self) -> Option<u32> {
        let n = self.len();
        if n == 0 || n > 10 {
            return None;
        }
        if n > 1 && self.at(0) == b'0' as u16 {
            return None;
        }
        let mut v = 0u64;
        for u in self.units() {
            if !(b'0' as u16..=b'9' as u16).contains(&u) {
                return None;
            }
            v = v * 10 + (u - b'0' as u16) as u64;
        }
        if v < u32::MAX as u64 {
            Some(v as u32)
        } else {
            None
        }
    }

    /// Without white space and line ends on the chosen sides.
    pub fn trim(self, start: bool, end: bool) -> Text<'a> {
        let (mut a, mut b) = (0, self.len());
        while start && a < b && is_space(self.at(a) as u32) {
            a += 1;
        }
        while end && b > a && is_space(self.at(b - 1) as u32) {
            b -= 1;
        }
        self.slice(a, b)
    }
}

impl<'a> From<&'a str> for Text<'a> {
    /// The text must be ASCII.
    fn from(s: &'a str) -> Text<'a> {
        debug_assert!(s.is_ascii());
        Text::Latin(s.as_bytes())
    }
}

/// White space and line ends of the language.
pub(crate) fn is_space(c: u32) -> bool {
    matches!(
        c,
        9..=13 | 0x20 | 0xA0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F
            | 0x3000 | 0xFEFF
    )
}

pub(crate) fn is_line_end(c: u32) -> bool {
    matches!(c, 10 | 13 | 0x2028 | 0x2029)
}

/// Builds a string. It stays in bytes until the first wide unit arrives.
#[derive(Clone)]
pub enum Buf {
    Latin(Vec<u8>),
    Wide(Vec<u16>),
}

impl Default for Buf {
    fn default() -> Buf {
        Buf::Latin(Vec::new())
    }
}

impl Buf {
    pub fn new() -> Buf {
        Buf::default()
    }

    pub fn len(&self) -> usize {
        self.text().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn text(&self) -> Text<'_> {
        match self {
            Buf::Latin(b) => Text::Latin(b),
            Buf::Wide(w) => Text::Wide(w),
        }
    }

    fn widen(&mut self) -> &mut Vec<u16> {
        if let Buf::Latin(b) = self {
            let mut wide = Vec::with_capacity(b.len() + 16);
            wide.extend(b.iter().map(|&b| b as u16));
            *self = Buf::Wide(wide);
        }
        match self {
            Buf::Wide(w) => w,
            Buf::Latin(_) => unreachable!(),
        }
    }

    pub fn unit(&mut self, u: u16) {
        match self {
            Buf::Latin(b) if u < 256 => b.push(u as u8),
            Buf::Wide(w) => w.push(u),
            _ => self.widen().push(u),
        }
    }

    pub fn code_point(&mut self, c: u32) {
        if c < 0x10000 {
            self.unit(c as u16);
        } else {
            self.unit((0xD800 + ((c - 0x10000) >> 10)) as u16);
            self.unit((0xDC00 + ((c - 0x10000) & 0x3FF)) as u16);
        }
    }

    pub fn push(&mut self, text: Text) {
        match (&mut *self, text) {
            (Buf::Latin(b), Text::Latin(t)) => b.extend_from_slice(t),
            (Buf::Wide(w), Text::Wide(t)) => w.extend_from_slice(t),
            (Buf::Wide(w), Text::Latin(t)) => w.extend(t.iter().map(|&b| b as u16)),
            (Buf::Latin(_), Text::Wide(t)) => {
                if t.iter().any(|&u| u > 255) {
                    self.widen().extend_from_slice(t);
                } else {
                    t.iter().for_each(|&u| self.unit(u));
                }
            }
        }
    }

    pub fn str(&mut self, s: &str) {
        if s.is_ascii() {
            self.push(Text::Latin(s.as_bytes()));
        } else {
            s.chars().for_each(|c| self.code_point(c as u32));
        }
    }
}

/// Text for the parser: UTF-8, but lone halves of pairs are allowed in the same three byte
/// form, because `eval` may get them.
pub(crate) fn to_wtf8(text: Text) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let (c, n) = text.code_point(i);
        push_wtf8(&mut out, c);
        i += n;
    }
    out
}

pub(crate) fn push_wtf8(out: &mut Vec<u8>, c: u32) {
    match c {
        0..0x80 => out.push(c as u8),
        0x80..0x800 => out.extend([0xC0 | (c >> 6) as u8, 0x80 | (c & 63) as u8]),
        0x800..0x10000 => out.extend([
            0xE0 | (c >> 12) as u8,
            0x80 | (c >> 6 & 63) as u8,
            0x80 | (c & 63) as u8,
        ]),
        _ => out.extend([
            0xF0 | (c >> 18) as u8,
            0x80 | (c >> 12 & 63) as u8,
            0x80 | (c >> 6 & 63) as u8,
            0x80 | (c & 63) as u8,
        ]),
    }
}

/// The code point at a byte position and its length in bytes.
pub(crate) fn wtf8_at(b: &[u8], i: usize) -> (u32, usize) {
    let c = b[i] as u32;
    let next = |k: usize| b.get(i + k).map_or(0, |&x| x as u32 & 63);
    match c {
        0..0x80 => (c, 1),
        0x80..0xE0 => ((c & 31) << 6 | next(1), 2),
        0xE0..0xF0 => ((c & 15) << 12 | next(1) << 6 | next(2), 3),
        _ => ((c & 7) << 18 | next(1) << 12 | next(2) << 6 | next(3), 4),
    }
}

pub(crate) fn from_wtf8(b: &[u8]) -> Buf {
    let mut out = Buf::Latin(Vec::with_capacity(b.len()));
    let mut i = 0;
    while i < b.len() {
        let (c, n) = wtf8_at(b, i);
        out.code_point(c);
        i += n;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_narrow_until_needed() {
        let mut b = Buf::new();
        b.str("caf\u{e9}");
        assert!(matches!(b, Buf::Latin(_)));
        b.str("\u{20ac}\u{1F600}");
        assert!(matches!(b, Buf::Wide(_)));
        assert_eq!(b.len(), 7);
        assert_eq!(b.text().code_point(5), (0x1F600, 2));
        assert_eq!(b.text().to_rust(), "caf\u{e9}\u{20ac}\u{1F600}");
    }

    #[test]
    fn finds_and_trims() {
        let t = Text::from("  abcabc ");
        assert_eq!(t.find(Text::from("bc"), 0), Some(3));
        assert_eq!(t.find(Text::from("bc"), 4), Some(6));
        assert_eq!(t.rfind(Text::from("abc"), 100), Some(5));
        assert_eq!(t.find(Text::from(""), 9), Some(9));
        assert_eq!(t.find(Text::from("x"), 0), None);
        assert!(t.trim(true, true).is("abcabc"));
        assert_eq!(Text::from("12").array_index(), Some(12));
        assert_eq!(Text::from("012").array_index(), None);
        assert_eq!(Text::from("4294967295").array_index(), None);
        assert_eq!(Text::from("4294967294").array_index(), Some(4294967294));
    }

    #[test]
    fn keeps_lone_halves() {
        let units = [0xD83Du16, 0x41, 0xD83D, 0xDE00, 0xDE00];
        let bytes = to_wtf8(Text::Wide(&units));
        assert_eq!(from_wtf8(&bytes).text().to_units(), units);
    }
}
