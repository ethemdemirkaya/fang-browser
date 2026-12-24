//! Bytes as text: base64 and hex of `Uint8Array`.

use super::typed::*;
use super::*;
use crate::vm::{Args, Res};

const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// What to do with a last group of less than four letters.
#[derive(Clone, Copy, PartialEq)]
enum Last {
    Loose,
    Strict,
    Stop,
}

struct Decoded {
    read: usize,
    bytes: Vec<u8>,
    /// The text is wrong after the part that was read.
    wrong: bool,
}

fn is_uint8(vm: &Vm, v: Value) -> Option<ObjId> {
    v.as_obj()
        .filter(|&o| matches!(&vm.heap.obj(o).kind, Kind::Typed(t) if t.kind == Elem::U8))
}

fn this_uint8(vm: &mut Vm, a: &Args) -> Res<ObjId> {
    match is_uint8(vm, a.this) {
        Some(o) => Ok(o),
        None => vm.type_error("this is not a Uint8Array"),
    }
}

/// The text as bytes. Characters that never fit become 0xFF.
fn letters(vm: &mut Vm, a: &Args) -> Res<Vec<u8>> {
    let Some(s) = vm.arg(a, 0).as_str() else {
        return vm.type_error("the argument is not a string");
    };
    let t = vm.heap.flat(s);
    let out = t.units().map(|u| u8::try_from(u).unwrap_or(0xFF)).collect();
    vm.tick(vm.heap.str_len(s) / 16)?;
    Ok(out)
}

fn options(vm: &mut Vm, v: Value) -> Res<Option<ObjId>> {
    match v.as_obj() {
        Some(o) => Ok(Some(o)),
        None if v.is_undefined() => Ok(None),
        None => vm.type_error("the options are not an object"),
    }
}

/// An option that is one of a few words. Gives its number.
fn word(vm: &mut Vm, o: Option<ObjId>, name: &str, words: &[&str]) -> Res<usize> {
    let Some(o) = o else { return Ok(0) };
    let key = vm.heap.key(name);
    let v = vm.get(o, key)?;
    if v.is_undefined() {
        return Ok(0);
    }
    let text = v.as_str().map(|s| vm.heap.flat(s).to_rust());
    match words.iter().position(|w| Some(*w) == text.as_deref()) {
        Some(i) => Ok(i),
        None => vm.type_error(&format!("{name} must be one of: {}", words.join(", "))),
    }
}

fn base64_options(vm: &mut Vm, v: Value) -> Res<(bool, Last)> {
    let o = options(vm, v)?;
    let url = word(vm, o, "alphabet", &["base64", "base64url"])? == 1;
    let words = ["loose", "strict", "stop-before-partial"];
    let last = [Last::Loose, Last::Strict, Last::Stop][word(vm, o, "lastChunkHandling", &words)?];
    Ok((url, last))
}

fn from_base64(s: &[u8], url: bool, last: Last, max: usize) -> Decoded {
    let mut out = Decoded {
        read: 0,
        bytes: Vec::new(),
        wrong: false,
    };
    if max == 0 {
        return out;
    }
    let skip = |mut i: usize| {
        while matches!(s.get(i), Some(b' ' | b'\t' | b'\n' | 12 | b'\r')) {
            i += 1;
        }
        i
    };
    let (mut bits, mut count, mut i) = (0u32, 0, 0);
    loop {
        i = skip(i);
        let Some(&c) = s.get(i) else {
            if count > 0 {
                if last == Last::Stop {
                    return out;
                }
                if last == Last::Strict || count == 1 {
                    out.wrong = true;
                    return out;
                }
                push_part(&mut out.bytes, bits, count);
            }
            out.read = s.len();
            return out;
        };
        i += 1;
        if c == b'=' {
            i = skip(i);
            if count == 2 {
                match s.get(i) {
                    None if last == Last::Stop => return out,
                    Some(b'=') => i = skip(i + 1),
                    _ => count = 0,
                }
            }
            let rest = if count == 2 { 0xF } else { 3 };
            if count < 2 || i < s.len() || last == Last::Strict && bits & rest != 0 {
                out.wrong = true;
                return out;
            }
            push_part(&mut out.bytes, bits, count);
            out.read = s.len();
            return out;
        }
        let c = match (url, c) {
            (true, b'+' | b'/') => 0,
            (true, b'-') => b'+',
            (true, b'_') => b'/',
            _ => c,
        };
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => {
                out.wrong = true;
                return out;
            }
        };
        let room = max - out.bytes.len();
        if room == 1 && count == 2 || room == 2 && count == 3 {
            return out;
        }
        bits = bits << 6 | v as u32;
        count += 1;
        if count == 4 {
            out.bytes.extend(&bits.to_be_bytes()[1..]);
            (bits, count) = (0, 0);
            out.read = i;
            if out.bytes.len() == max {
                return out;
            }
        }
    }
}

/// The bytes of two or three letters.
fn push_part(out: &mut Vec<u8>, bits: u32, count: usize) {
    if count == 2 {
        out.push((bits >> 4) as u8);
    } else {
        out.extend([(bits >> 10) as u8, (bits >> 2) as u8]);
    }
}

fn from_hex(s: &[u8], max: usize) -> Decoded {
    let mut out = Decoded {
        read: 0,
        bytes: Vec::new(),
        wrong: !s.len().is_multiple_of(2),
    };
    if out.wrong {
        return out;
    }
    for pair in s.chunks(2) {
        if out.bytes.len() == max {
            break;
        }
        let digit = |c: u8| (c as char).to_digit(16);
        let (Some(x), Some(y)) = (digit(pair[0]), digit(pair[1])) else {
            out.wrong = true;
            break;
        };
        out.bytes.push((x * 16 + y) as u8);
        out.read += 2;
    }
    out
}

fn make(vm: &mut Vm, d: Decoded) -> Res<Value> {
    if d.wrong {
        return vm.syntax_error("the text cannot be read as bytes");
    }
    let n = d.bytes.len();
    let b = new_buffer(vm, vm.intr.buffer_proto, n, None)?;
    buffer_mut(vm, b).bytes = d.bytes;
    let class = Value::obj(vm.intr.uint8_ctor);
    vm.construct(class, &[Value::obj(b)], class)
}

/// Writes what was read into the array, even if the text has an error later.
fn store(vm: &mut Vm, o: ObjId, d: Decoded) -> Res<Value> {
    let (b, at) = (view(vm, o).buffer, view(vm, o).offset);
    let n = d.bytes.len();
    buffer_mut(vm, b).bytes[at..at + n].copy_from_slice(&d.bytes);
    if d.wrong {
        return vm.syntax_error("the text cannot be read as bytes");
    }
    let r = vm.object();
    for (name, n) in [("read", d.read), ("written", n)] {
        let key = vm.heap.key(name);
        vm.create(r, key, Value::num(n as f64))?;
    }
    Ok(Value::obj(r))
}

fn room(vm: &mut Vm, o: ObjId) -> Res<usize> {
    match length(vm, o) {
        Some(n) => Ok(n),
        None => vm.type_error("the buffer is detached or too small"),
    }
}

fn bytes(vm: &mut Vm, o: ObjId) -> Res<Vec<u8>> {
    let n = room(vm, o)?;
    vm.reserve(n * 3)?;
    vm.tick(n / 16)?;
    let (b, at) = (view(vm, o).buffer, view(vm, o).offset);
    Ok(buffer(vm, b).bytes[at..at + n].to_vec())
}

pub(crate) const STATICS: &[Item] = &[
    Item::Num("BYTES_PER_ELEMENT", 1.0),
    prototype(|i| i.uint8_proto),
    m("fromBase64", 1, |vm, a| {
        let s = letters(vm, a)?;
        let o = vm.arg(a, 1);
        let (url, last) = base64_options(vm, o)?;
        make(vm, from_base64(&s, url, last, usize::MAX))
    }),
    m("fromHex", 1, |vm, a| {
        let s = letters(vm, a)?;
        make(vm, from_hex(&s, usize::MAX))
    }),
];

pub(crate) const PROTO: &[Item] = &[
    Item::Num("BYTES_PER_ELEMENT", 1.0),
    constructor(|i| i.uint8_ctor),
    m("setFromBase64", 1, |vm, a| {
        let o = this_uint8(vm, a)?;
        let s = letters(vm, a)?;
        let v = vm.arg(a, 1);
        let (url, last) = base64_options(vm, v)?;
        let n = room(vm, o)?;
        store(vm, o, from_base64(&s, url, last, n))
    }),
    m("setFromHex", 1, |vm, a| {
        let o = this_uint8(vm, a)?;
        let s = letters(vm, a)?;
        let n = room(vm, o)?;
        store(vm, o, from_hex(&s, n))
    }),
    m("toBase64", 0, |vm, a| {
        let o = this_uint8(vm, a)?;
        let v = vm.arg(a, 0);
        let opts = options(vm, v)?;
        let url = word(vm, opts, "alphabet", &["base64", "base64url"])? == 1;
        let mut pad = true;
        if let Some(o) = opts {
            let key = vm.heap.key("omitPadding");
            let v = vm.get(o, key)?;
            pad = !vm.to_bool(v);
        }
        let mut out = String::new();
        for c in bytes(vm, o)?.chunks(3) {
            let byte = |i: usize| c.get(i).copied().unwrap_or(0) as u32;
            let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
            for i in 0..4 {
                if i > c.len() {
                    if pad {
                        out.push('=');
                    }
                    continue;
                }
                out.push(match LETTERS[(bits >> (18 - 6 * i) & 63) as usize] {
                    b'+' if url => '-',
                    b'/' if url => '_',
                    l => l as char,
                });
            }
        }
        Ok(vm.string(&out))
    }),
    m("toHex", 0, |vm, a| {
        let o = this_uint8(vm, a)?;
        let mut out = String::new();
        for b in bytes(vm, o)? {
            for d in [b >> 4, b & 15] {
                out.push(char::from_digit(d as u32, 16).unwrap_or('0'));
            }
        }
        Ok(vm.string(&out))
    }),
];
