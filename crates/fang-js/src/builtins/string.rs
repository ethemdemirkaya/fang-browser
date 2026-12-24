//! `String`

use super::iterator::{Iter, make};
use super::*;
use crate::string::{Buf, Text};
use crate::vm::{Args, Res};

pub(crate) const CTOR: NativeDef = ctor("String", 1, |vm, a| {
    let v = vm.arg(a, 0);
    let s = if a.len == 0 {
        vm.heap.empty
    } else if a.new_target.is_undefined() && v.as_sym().is_some() {
        let text = vm.to_key(v)?;
        let text = vm.key_text(text);
        return Ok(vm.string(&text));
    } else {
        vm.to_string(v)?
    };
    if a.new_target.is_undefined() {
        return Ok(Value::str(s));
    }
    let p = vm.proto_for(a.new_target, |i| i.string_proto)?;
    Ok(Value::obj(vm.object_of(p, Kind::Prim(Value::str(s)))))
});

pub(crate) const STATICS: &[Item] = &[
    prototype(|i| i.string_proto),
    m("fromCharCode", 1, |vm, a| {
        let mut b = Buf::new();
        for i in 0..a.len {
            let v = vm.arg(a, i);
            b.unit(vm.to_uint32(v)? as u16);
        }
        give(vm, b)
    }),
    m("fromCodePoint", 1, |vm, a| {
        let mut b = Buf::new();
        for i in 0..a.len {
            let v = vm.arg(a, i);
            let n = vm.to_number(v)?;
            if n.fract() != 0.0 || !(0.0..=1114111.0).contains(&n) {
                return vm.range_error("this is not a code point");
            }
            b.code_point(n as u32);
        }
        give(vm, b)
    }),
    m("raw", 1, |vm, a| {
        let v = vm.arg(a, 0);
        let o = vm.to_object(v)?;
        let raw = vm.get(o, Key::Str(vm.names.raw))?;
        let raw = vm.to_object(raw)?;
        let n = vm.length_of(raw)?;
        let mut b = Buf::new();
        let mut i = 0.0;
        while i < n {
            let k = vm.index_key(i);
            let part = vm.get(raw, k)?;
            let part = vm.to_string(part)?;
            append(vm, &mut b, part)?;
            i += 1.0;
            if i < n && (i as usize) < a.len {
                let v = vm.arg(a, i as usize);
                let s = vm.to_string(v)?;
                append(vm, &mut b, s)?;
            }
        }
        give(vm, b)
    }),
];

/// Turns a finished text into a value.
pub(crate) fn give(vm: &mut Vm, b: Buf) -> Res<Value> {
    if b.len() > crate::convert::MAX_STRING {
        return vm.range_error("the text is too long");
    }
    vm.tick(b.len() / 32)?;
    let s = vm.heap.string(b);
    Ok(vm.hold(Value::str(s)))
}

/// Adds a string to a text that is being built. Stops before it takes too much memory.
pub(crate) fn append(vm: &mut Vm, b: &mut Buf, s: StrId) -> Res<()> {
    let n = b.len() + vm.heap.str_len(s);
    if n > crate::convert::MAX_STRING {
        return vm.range_error("the text is too long");
    }
    vm.reserve(n)?;
    vm.tick(1)?;
    b.push(vm.heap.flat(s));
    Ok(())
}

/// The text a method was called on.
fn this(vm: &mut Vm, a: &Args) -> Res<StrId> {
    if let Some(s) = a.this.as_str() {
        return Ok(s);
    }
    if a.this.is_nullish() {
        return vm.type_error("this is null or undefined");
    }
    vm.to_string(a.this)
}

fn part(vm: &mut Vm, s: StrId, from: usize, to: usize) -> Res<Value> {
    if from == 0 && to == vm.heap.str_len(s) {
        return Ok(Value::str(s));
    }
    let mut b = Buf::new();
    b.push(vm.heap.flat(s).slice(from, to.max(from)));
    give(vm, b)
}

fn trim(vm: &mut Vm, a: &Args, start: bool, end: bool) -> Res<Value> {
    let s = this(vm, a)?;
    let t = vm.heap.flat(s);
    let r = t.trim(start, end);
    if r.len() == t.len() {
        return Ok(Value::str(s));
    }
    let mut b = Buf::new();
    b.push(r);
    give(vm, b)
}

fn pad(vm: &mut Vm, a: &Args, at_start: bool) -> Res<Value> {
    let s = this(vm, a)?;
    let v = vm.arg(a, 0);
    let want = vm.to_length(v)?;
    let len = vm.heap.str_len(s);
    if want <= len as f64 {
        return Ok(Value::str(s));
    }
    let v = vm.arg(a, 1);
    let fill = if v.is_undefined() {
        vm.heap.unit(32)
    } else {
        vm.to_string(v)?
    };
    let n = vm.heap.str_len(fill);
    if n == 0 {
        return Ok(Value::str(s));
    }
    if want > crate::convert::MAX_STRING as f64 {
        return vm.range_error("the text is too long");
    }
    vm.reserve(want as usize)?;
    let mut missing = want as usize - len;
    let mut b = Buf::new();
    if !at_start {
        b.push(vm.heap.flat(s));
    }
    let t = vm.heap.flat(fill);
    while missing > 0 {
        let k = missing.min(n);
        b.push(t.slice(0, k));
        missing -= k;
    }
    if at_start {
        b.push(vm.heap.flat(s));
    }
    give(vm, b)
}

/// The text to look for, which must not be a pattern.
fn needle(vm: &mut Vm, a: &Args) -> Res<StrId> {
    let v = vm.arg(a, 0);
    if is_regexp(vm, v)? {
        return vm.type_error("the argument must not be a regular expression");
    }
    vm.to_string(v)
}

/// `IsRegExp`
pub(crate) fn is_regexp(vm: &mut Vm, v: Value) -> Res<bool> {
    let Some(o) = v.as_obj() else {
        return Ok(false);
    };
    let m = vm.get(o, Key::Sym(vm.syms.match_))?;
    if !m.is_undefined() {
        return Ok(vm.to_bool(m));
    }
    Ok(matches!(vm.heap.obj(o).kind, Kind::RegExp(_)))
}

fn find(vm: &mut Vm, s: StrId, n: StrId, from: usize) -> Option<usize> {
    vm.heap.flat(n);
    vm.heap.flat(s);
    vm.heap.text(s).find(vm.heap.text(n), from)
}

fn case(vm: &mut Vm, a: &Args, upper: bool) -> Res<Value> {
    let s = this(vm, a)?;
    let t = vm.heap.flat(s);
    if let Text::Latin(b) = t
        && b.is_ascii()
    {
        let changes = b.iter().any(|b| {
            if upper {
                b.is_ascii_lowercase()
            } else {
                b.is_ascii_uppercase()
            }
        });
        if !changes {
            return Ok(Value::str(s));
        }
        let b = Buf::Latin(if upper {
            b.to_ascii_uppercase()
        } else {
            b.to_ascii_lowercase()
        });
        return give(vm, b);
    }
    // Lone halves of pairs stay as they are; everything between them is real text.
    let mut out = Buf::new();
    let mut run = String::new();
    let mut i = 0;
    while i < t.len() {
        let (c, n) = t.code_point(i);
        i += n;
        match char::from_u32(c) {
            Some(c) => run.push(c),
            None => {
                out.str(&if upper {
                    run.to_uppercase()
                } else {
                    run.to_lowercase()
                });
                run.clear();
                out.unit(c as u16);
            }
        }
    }
    out.str(&if upper {
        run.to_uppercase()
    } else {
        run.to_lowercase()
    });
    give(vm, out)
}

fn units_test(vm: &mut Vm, a: &Args, fix: bool) -> Res<Value> {
    let s = this(vm, a)?;
    let t = vm.heap.flat(s);
    let mut out = Buf::new();
    let mut ok = true;
    let mut i = 0;
    while i < t.len() {
        let (c, n) = t.code_point(i);
        i += n;
        if (0xD800..0xE000).contains(&c) {
            ok = false;
            out.unit(0xFFFD);
        } else if fix {
            out.code_point(c);
        }
    }
    if !fix {
        return Ok(Value::bool(ok));
    }
    if ok {
        return Ok(Value::str(s));
    }
    give(vm, out)
}

fn html(vm: &mut Vm, a: &Args, name: &str, attribute: &str) -> Res<Value> {
    let s = this(vm, a)?;
    let mut b = Buf::new();
    b.str("<");
    b.str(name);
    if !attribute.is_empty() {
        let v = vm.arg(a, 0);
        let v = vm.to_string(v)?;
        b.str(&format!(" {attribute}=\""));
        for u in vm.heap.flat(v).units() {
            if u == 34 { b.str("&quot;") } else { b.unit(u) }
        }
        b.str("\"");
    }
    b.str(">");
    b.push(vm.heap.flat(s));
    b.str(&format!("</{name}>"));
    give(vm, b)
}

/// Asks the first argument whether it wants to do the work, as patterns do.
fn hand_over(vm: &mut Vm, a: &Args, sym: SymId, more: &[Value]) -> Res<Option<Value>> {
    if a.this.is_nullish() {
        return vm.type_error("this is null or undefined");
    }
    let v = vm.arg(a, 0);
    if !v.is_obj() {
        return Ok(None);
    }
    let f = vm.get_method(v, Key::Sym(sym))?;
    if f.is_undefined() {
        return Ok(None);
    }
    let mut args = vec![a.this];
    args.extend(more);
    vm.call(f, v, &args).map(Some)
}

/// Makes a pattern of the argument and calls one of its methods.
fn by_regexp(vm: &mut Vm, a: &Args, sym: SymId, flags: &'static str) -> Res<Value> {
    let s = this(vm, a)?;
    let v = vm.arg(a, 0);
    let source = if v.is_undefined() {
        vm.heap.empty
    } else {
        vm.to_string(v)?
    };
    let flags = vm.heap.intern(flags);
    let r = crate::regexp_object(vm, source, flags)?;
    vm.invoke_method(Value::obj(r), Key::Sym(sym), &[Value::str(s)])
}

pub(crate) const PROTO: &[Item] = &[
    constructor(|i| i.string_ctor),
    m("anchor", 1, |vm, a| html(vm, a, "a", "name")),
    m("at", 1, |vm, a| {
        let s = this(vm, a)?;
        let v = vm.arg(a, 0);
        let n = vm.to_integer(v)?;
        let len = vm.heap.str_len(s) as f64;
        let i = if n < 0.0 { len + n } else { n };
        unit_at(vm, s, i, Value::UNDEFINED)
    }),
    m("big", 0, |vm, a| html(vm, a, "big", "")),
    m("blink", 0, |vm, a| html(vm, a, "blink", "")),
    m("bold", 0, |vm, a| html(vm, a, "b", "")),
    m("charAt", 1, |vm, a| {
        let s = this(vm, a)?;
        let v = vm.arg(a, 0);
        let i = vm.to_integer(v)?;
        let empty = Value::str(vm.heap.empty);
        unit_at(vm, s, i, empty)
    }),
    m("charCodeAt", 1, |vm, a| {
        let s = this(vm, a)?;
        let v = vm.arg(a, 0);
        let i = vm.to_integer(v)?;
        if i < 0.0 {
            return Ok(Value::NAN);
        }
        Ok(vm
            .heap
            .flat(s)
            .get(i as usize)
            .map_or(Value::NAN, |u| Value::int(u as i32)))
    }),
    m("codePointAt", 1, |vm, a| {
        let s = this(vm, a)?;
        let v = vm.arg(a, 0);
        let i = vm.to_integer(v)?;
        let t = vm.heap.flat(s);
        if i < 0.0 || i >= t.len() as f64 {
            return Ok(Value::UNDEFINED);
        }
        Ok(Value::int(t.code_point(i as usize).0 as i32))
    }),
    m("concat", 1, |vm, a| {
        let mut s = this(vm, a)?;
        for i in 0..a.len {
            let v = vm.arg(a, i);
            let t = vm.to_string(v)?;
            s = vm.add_strings(s, t)?;
            vm.temp.push(Value::str(s));
        }
        Ok(Value::str(s))
    }),
    m("endsWith", 1, |vm, a| {
        let s = this(vm, a)?;
        let n = needle(vm, a)?;
        let len = vm.heap.str_len(s) as f64;
        let v = vm.arg(a, 1);
        let end = if v.is_undefined() {
            len
        } else {
            vm.to_integer(v)?.clamp(0.0, len)
        } as usize;
        let k = vm.heap.str_len(n);
        vm.heap.flat(n);
        vm.heap.flat(s);
        Ok(Value::bool(
            k <= end && vm.heap.text(s).slice(end - k, end).same(vm.heap.text(n)),
        ))
    }),
    m("fixed", 0, |vm, a| html(vm, a, "tt", "")),
    m("fontcolor", 1, |vm, a| html(vm, a, "font", "color")),
    m("fontsize", 1, |vm, a| html(vm, a, "font", "size")),
    m("includes", 1, |vm, a| {
        let s = this(vm, a)?;
        let n = needle(vm, a)?;
        let v = vm.arg(a, 1);
        let from = vm.to_integer(v)?.clamp(0.0, vm.heap.str_len(s) as f64);
        Ok(Value::bool(find(vm, s, n, from as usize).is_some()))
    }),
    m("indexOf", 1, |vm, a| {
        let s = this(vm, a)?;
        let v = vm.arg(a, 0);
        let n = vm.to_string(v)?;
        let v = vm.arg(a, 1);
        let from = vm.to_integer(v)?.clamp(0.0, vm.heap.str_len(s) as f64);
        Ok(find(vm, s, n, from as usize).map_or(Value::int(-1), |i| Value::int(i as i32)))
    }),
    m("isWellFormed", 0, |vm, a| units_test(vm, a, false)),
    m("italics", 0, |vm, a| html(vm, a, "i", "")),
    m("lastIndexOf", 1, |vm, a| {
        let s = this(vm, a)?;
        let v = vm.arg(a, 0);
        let n = vm.to_string(v)?;
        let v = vm.arg(a, 1);
        let from = vm.to_number(v)?;
        let len = vm.heap.str_len(s);
        let from = if from.is_nan() {
            len as f64
        } else {
            from.trunc().clamp(0.0, len as f64)
        };
        vm.heap.flat(n);
        vm.heap.flat(s);
        let r = vm.heap.text(s).rfind(vm.heap.text(n), from as usize);
        Ok(r.map_or(Value::int(-1), |i| Value::int(i as i32)))
    }),
    m("link", 1, |vm, a| html(vm, a, "a", "href")),
    m("localeCompare", 1, |vm, a| {
        let s = this(vm, a)?;
        let v = vm.arg(a, 0);
        let t = vm.to_string(v)?;
        let (x, y) = (vm.heap.flat(s).to_rust(), vm.heap.flat(t).to_rust());
        Ok(Value::int(compare_words(&x, &y) as i32))
    }),
    m("match", 1, |vm, a| {
        match hand_over(vm, a, vm.syms.match_, &[])? {
            Some(v) => Ok(v),
            None => by_regexp(vm, a, vm.syms.match_, ""),
        }
    }),
    m("matchAll", 1, |vm, a| {
        let v = vm.arg(a, 0);
        if !a.this.is_nullish() && is_regexp(vm, v)? {
            check_global(vm, v)?;
        }
        match hand_over(vm, a, vm.syms.match_all, &[])? {
            Some(v) => Ok(v),
            None => by_regexp(vm, a, vm.syms.match_all, "g"),
        }
    }),
    m("normalize", 0, normalize),
    m("padEnd", 1, |vm, a| pad(vm, a, false)),
    m("padStart", 1, |vm, a| pad(vm, a, true)),
    m("repeat", 1, |vm, a| {
        let s = this(vm, a)?;
        let v = vm.arg(a, 0);
        let n = vm.to_integer(v)?;
        if n < 0.0 || n.is_infinite() {
            return vm.range_error("the count is negative or infinite");
        }
        let len = vm.heap.str_len(s);
        if len == 0 || n == 0.0 {
            return Ok(Value::str(vm.heap.empty));
        }
        if n * len as f64 > crate::convert::MAX_STRING as f64 {
            return vm.range_error("the text is too long");
        }
        vm.reserve(n as usize * len)?;
        let b = match vm.heap.flat(s) {
            Text::Latin(b) => Buf::Latin(b.repeat(n as usize)),
            Text::Wide(w) => Buf::Wide(w.repeat(n as usize)),
        };
        give(vm, b)
    }),
    m("replace", 2, |vm, a| replace(vm, a, false)),
    m("replaceAll", 2, |vm, a| replace(vm, a, true)),
    m("search", 1, |vm, a| {
        match hand_over(vm, a, vm.syms.search, &[])? {
            Some(v) => Ok(v),
            None => by_regexp(vm, a, vm.syms.search, ""),
        }
    }),
    m("slice", 2, |vm, a| {
        let s = this(vm, a)?;
        let len = vm.heap.str_len(s) as f64;
        let (x, y) = (vm.arg(a, 0), vm.arg(a, 1));
        let (x, y) = (vm.relative(x, len, 0.0)?, vm.relative(y, len, len)?);
        part(vm, s, x as usize, y.max(x) as usize)
    }),
    m("small", 0, |vm, a| html(vm, a, "small", "")),
    m("split", 2, split),
    m("startsWith", 1, |vm, a| {
        let s = this(vm, a)?;
        let n = needle(vm, a)?;
        let v = vm.arg(a, 1);
        let from = vm.to_integer(v)?.clamp(0.0, vm.heap.str_len(s) as f64) as usize;
        let k = vm.heap.str_len(n);
        vm.heap.flat(n);
        let t = vm.heap.flat(s);
        let ok = from + k <= t.len();
        Ok(Value::bool(
            ok && vm.heap.text(s).slice(from, from + k).same(vm.heap.text(n)),
        ))
    }),
    m("strike", 0, |vm, a| html(vm, a, "strike", "")),
    m("sub", 0, |vm, a| html(vm, a, "sub", "")),
    m("substr", 2, |vm, a| {
        let s = this(vm, a)?;
        let len = vm.heap.str_len(s) as f64;
        let (x, n) = (vm.arg(a, 0), vm.arg(a, 1));
        let x = vm.relative(x, len, 0.0)?;
        let n = if n.is_undefined() {
            len
        } else {
            vm.to_integer(n)?
        };
        let y = (x + n.clamp(0.0, len)).min(len);
        part(vm, s, x as usize, y as usize)
    }),
    m("substring", 2, |vm, a| {
        let s = this(vm, a)?;
        let len = vm.heap.str_len(s) as f64;
        let (x, y) = (vm.arg(a, 0), vm.arg(a, 1));
        let x = vm.to_integer(x)?.clamp(0.0, len);
        let y = if y.is_undefined() {
            len
        } else {
            vm.to_integer(y)?.clamp(0.0, len)
        };
        part(vm, s, x.min(y) as usize, x.max(y) as usize)
    }),
    m("sup", 0, |vm, a| html(vm, a, "sup", "")),
    m("toLocaleLowerCase", 0, |vm, a| case(vm, a, false)),
    m("toLocaleUpperCase", 0, |vm, a| case(vm, a, true)),
    m("toLowerCase", 0, |vm, a| case(vm, a, false)),
    m("toString", 0, this_string),
    m("toUpperCase", 0, |vm, a| case(vm, a, true)),
    m("toWellFormed", 0, |vm, a| units_test(vm, a, true)),
    m("trim", 0, |vm, a| trim(vm, a, true, true)),
    m("trimEnd", 0, |vm, a| trim(vm, a, false, true)),
    m("trimStart", 0, |vm, a| trim(vm, a, true, false)),
    Item::Alias(Name::Text("trimLeft"), "trimStart"),
    Item::Alias(Name::Text("trimRight"), "trimEnd"),
    m("valueOf", 0, this_string),
    sym_m(
        |s| s.iterator,
        "[Symbol.iterator]",
        0,
        |vm, a| {
            let text = this(vm, a)?;
            Ok(make(
                vm,
                vm.intr.string_iter_proto,
                Iter::Text { text, at: 0 },
            ))
        },
    ),
];

fn unit_at(vm: &mut Vm, s: StrId, i: f64, default: Value) -> Res<Value> {
    if i < 0.0 || i >= vm.heap.str_len(s) as f64 {
        return Ok(default);
    }
    let u = vm.heap.flat(s).at(i as usize);
    Ok(Value::str(vm.heap.unit(u)))
}

fn this_string(vm: &mut Vm, a: &Args) -> Res<Value> {
    if a.this.is_str() {
        return Ok(a.this);
    }
    if let Some(o) = a.this.as_obj()
        && let Kind::Prim(v) = vm.heap.obj(o).kind
        && v.is_str()
    {
        return Ok(v);
    }
    vm.type_error("this is not a string")
}

/// A pattern used for all matches must have the flag `g`.
fn check_global(vm: &mut Vm, v: Value) -> Res<()> {
    let Some(o) = v.as_obj() else { return Ok(()) };
    let flags = vm.get(o, Key::Str(vm.names.flags))?;
    if flags.is_nullish() {
        return vm.type_error("the pattern has no flags");
    }
    if !vm.to_text(flags)?.contains('g') {
        return vm.type_error("the pattern needs the flag g");
    }
    Ok(())
}

fn normalize(vm: &mut Vm, a: &Args) -> Res<Value> {
    use icu_normalizer::{
        ComposingNormalizerBorrowed as Compose, DecomposingNormalizerBorrowed as Decompose,
    };
    let s = this(vm, a)?;
    let v = vm.arg(a, 0);
    let form = if v.is_undefined() {
        "NFC".to_string()
    } else {
        vm.to_text(v)?
    };
    let units = vm.heap.flat(s).to_units();
    if units.iter().all(|&u| u < 128) && matches!(form.as_str(), "NFC" | "NFD" | "NFKC" | "NFKD") {
        return Ok(Value::str(s));
    }
    vm.tick(units.len())?;
    let r = match form.as_str() {
        "NFC" => Compose::new_nfc().normalize_utf16(&units),
        "NFKC" => Compose::new_nfkc().normalize_utf16(&units),
        "NFD" => Decompose::new_nfd().normalize_utf16(&units),
        "NFKD" => Decompose::new_nfkd().normalize_utf16(&units),
        _ => return vm.range_error("the form must be NFC, NFD, NFKC or NFKD"),
    };
    give(vm, Buf::Wide(r.into_owned()))
}

/// Compares words as a person would: letters first, then accents, then small before big.
/// There is no data for the rules of single languages.
pub(crate) fn compare_words(x: &str, y: &str) -> std::cmp::Ordering {
    use icu_normalizer::DecomposingNormalizerBorrowed as Decompose;
    let nfd = Decompose::new_nfd();
    let (x, y) = (nfd.normalize(x), nfd.normalize(y));
    let mark = |c: &char| ('\u{300}'..'\u{370}').contains(c);
    // Punctuation and digits come before letters.
    let weight = |c: char| (c.is_alphabetic(), c.is_numeric(), c);
    let base = |s: &str| -> Vec<_> {
        s.chars()
            .filter(|c| !mark(c))
            .flat_map(char::to_lowercase)
            .map(weight)
            .collect()
    };
    let marks = |s: &str| -> String { s.chars().flat_map(char::to_lowercase).collect() };
    let cases = |s: &str| -> Vec<bool> { s.chars().map(|c| c.is_uppercase()).collect() };
    base(&x)
        .cmp(&base(&y))
        .then_with(|| marks(&x).cmp(&marks(&y)))
        .then_with(|| cases(&x).cmp(&cases(&y)))
}

fn replace(vm: &mut Vm, a: &Args, all: bool) -> Res<Value> {
    let (v, mut with) = (vm.arg(a, 0), vm.arg(a, 1));
    if all && !a.this.is_nullish() && is_regexp(vm, v)? {
        check_global(vm, v)?;
    }
    if let Some(r) = hand_over(vm, a, vm.syms.replace, &[with])? {
        return Ok(r);
    }
    let s = this(vm, a)?;
    let n = vm.to_string(v)?;
    let call = vm.is_callable(with);
    if !call {
        with = Value::str(vm.to_string(with)?);
    }
    let len = vm.heap.str_len(n);
    let mut out = Buf::new();
    let mut end = 0;
    let mut from = 0;
    let held = vm.temp.len();
    while from <= vm.heap.str_len(s) {
        vm.temp.truncate(held);
        let Some(at) = find(vm, s, n, from) else {
            break;
        };
        out.push(vm.heap.flat(s).slice(end, at));
        if call {
            let r = vm.call(
                with,
                Value::UNDEFINED,
                &[Value::str(n), Value::num(at as f64), Value::str(s)],
            )?;
            let r = vm.to_string(r)?;
            append(vm, &mut out, r)?;
        } else if let Some(w) = with.as_str() {
            let m = Match {
                text: s,
                from: at,
                to: at + len,
                matched: None,
                groups: Vec::new(),
                named: Value::UNDEFINED,
            };
            substitute(vm, &mut out, w, &m)?;
        }
        end = at + len;
        from = at + len.max(1);
        if !all {
            break;
        }
    }
    if end == 0 && out.is_empty() && from == 0 {
        return Ok(Value::str(s));
    }
    let n = vm.heap.str_len(s);
    out.push(vm.heap.flat(s).slice(end, n));
    give(vm, out)
}

/// A match for `substitute`.
pub(crate) struct Match {
    pub text: StrId,
    pub from: usize,
    pub to: usize,
    /// The found text, if it is not the text between those places.
    pub matched: Option<StrId>,
    /// Groups from 1 on.
    pub groups: Vec<Value>,
    pub named: Value,
}

/// `GetSubstitution`: writes a replacement text with its `$` signs worked out.
pub(crate) fn substitute(vm: &mut Vm, out: &mut Buf, with: StrId, m: &Match) -> Res<()> {
    vm.reserve(out.len())?;
    let t = vm.heap.flat(with);
    if t.find(Text::Latin(b"$"), 0).is_none() {
        out.push(t);
        return vm.tick(1);
    }
    let t = Buf::Wide(t.to_units());
    let t = t.text();
    let mut i = 0;
    while i < t.len() {
        let u = t.at(i);
        let next = t.get(i + 1).unwrap_or(0);
        if u != 36 || next == 0 {
            out.unit(u);
            i += 1;
            continue;
        }
        let len = vm.heap.str_len(m.text);
        match next.min(255) as u8 {
            b'$' => {
                out.unit(36);
                i += 2;
            }
            b'&' => {
                match m.matched {
                    Some(s) => append(vm, out, s)?,
                    None => out.push(vm.heap.flat(m.text).slice(m.from, m.to.min(len))),
                }
                i += 2;
            }
            b'`' => {
                out.push(vm.heap.flat(m.text).slice(0, m.from));
                i += 2;
            }
            b'\'' => {
                out.push(vm.heap.flat(m.text).slice(m.to.min(len), len));
                i += 2;
            }
            b'0'..=b'9' => {
                let one = next as usize - 48;
                let two = t
                    .get(i + 2)
                    .filter(|u| (48..58).contains(u))
                    .map(|u| one * 10 + u as usize - 48);
                let count = m.groups.len();
                let (n, used) = match two {
                    Some(n) if n >= 1 && n <= count => (n, 3),
                    _ if one >= 1 && one <= count => (one, 2),
                    _ => {
                        out.unit(36);
                        i += 1;
                        continue;
                    }
                };
                if let Some(s) = m.groups[n - 1].as_str() {
                    append(vm, out, s)?;
                }
                i += used;
            }
            b'<' if !m.named.is_undefined() => {
                let Some(end) = t.find(Text::Latin(b">"), i + 2) else {
                    out.unit(36);
                    i += 1;
                    continue;
                };
                let key = vm.text_key(t.slice(i + 2, end));
                let v = vm.get_v(m.named, key)?;
                if !v.is_undefined() {
                    let s = vm.to_string(v)?;
                    append(vm, out, s)?;
                }
                i = end + 1;
            }
            _ => {
                out.unit(36);
                i += 1;
            }
        }
    }
    Ok(())
}

fn split(vm: &mut Vm, a: &Args) -> Res<Value> {
    let limit = vm.arg(a, 1);
    if let Some(r) = hand_over(vm, a, vm.syms.split, &[limit])? {
        return Ok(r);
    }
    let s = this(vm, a)?;
    let limit = if limit.is_undefined() {
        u32::MAX
    } else {
        vm.to_uint32(limit)?
    };
    let v = vm.arg(a, 0);
    let by = vm.to_string(v)?;
    let out = vm.array(Vec::new());
    if limit == 0 {
        return Ok(Value::obj(out));
    }
    if v.is_undefined() {
        vm.push_elem(Value::obj(out), Value::str(s));
        return Ok(Value::obj(out));
    }
    let len = vm.heap.str_len(s);
    let n = vm.heap.str_len(by);
    if n == 0 {
        for i in 0..len.min(limit as usize) {
            let u = vm.heap.flat(s).at(i);
            let v = Value::str(vm.heap.unit(u));
            vm.push_elem(Value::obj(out), v);
            vm.tick(1)?;
        }
        return Ok(Value::obj(out));
    }
    let mut from = 0;
    let mut count = 0;
    while let Some(at) = find(vm, s, by, from) {
        let v = part(vm, s, from, at)?;
        vm.push_elem(Value::obj(out), v);
        count += 1;
        if count == limit {
            return Ok(Value::obj(out));
        }
        from = at + n;
        vm.tick(1)?;
        vm.reserve(0)?;
    }
    let v = part(vm, s, from, len)?;
    vm.push_elem(Value::obj(out), v);
    Ok(Value::obj(out))
}
