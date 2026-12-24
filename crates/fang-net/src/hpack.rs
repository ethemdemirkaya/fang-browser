//! Header compression of HTTP/2 (RFC 7541).
//!
//! The encoder uses no dynamic table: requests are small, and the memory is better
//! used elsewhere.

use crate::http::Headers;
use std::collections::VecDeque;
use std::sync::OnceLock;

/// Memory for headers that the server wants to repeat. The default of the protocol.
const TABLE_SIZE: usize = 4096;
/// Limits for the unpacked headers, so that a small block cannot become huge.
const MAX_LIST: usize = 256 * 1024;
const MAX_HEADERS: usize = 200;

/// Table of RFC 7541, appendix A. The index starts at 1.
const STATIC: [(&str, &str); 61] = [
    (":authority", ""),
    (":method", "GET"),
    (":method", "POST"),
    (":path", "/"),
    (":path", "/index.html"),
    (":scheme", "http"),
    (":scheme", "https"),
    (":status", "200"),
    (":status", "204"),
    (":status", "206"),
    (":status", "304"),
    (":status", "400"),
    (":status", "404"),
    (":status", "500"),
    ("accept-charset", ""),
    ("accept-encoding", "gzip, deflate"),
    ("accept-language", ""),
    ("accept-ranges", ""),
    ("accept", ""),
    ("access-control-allow-origin", ""),
    ("age", ""),
    ("allow", ""),
    ("authorization", ""),
    ("cache-control", ""),
    ("content-disposition", ""),
    ("content-encoding", ""),
    ("content-language", ""),
    ("content-length", ""),
    ("content-location", ""),
    ("content-range", ""),
    ("content-type", ""),
    ("cookie", ""),
    ("date", ""),
    ("etag", ""),
    ("expect", ""),
    ("expires", ""),
    ("from", ""),
    ("host", ""),
    ("if-match", ""),
    ("if-modified-since", ""),
    ("if-none-match", ""),
    ("if-range", ""),
    ("if-unmodified-since", ""),
    ("last-modified", ""),
    ("link", ""),
    ("location", ""),
    ("max-forwards", ""),
    ("proxy-authenticate", ""),
    ("proxy-authorization", ""),
    ("range", ""),
    ("referer", ""),
    ("refresh", ""),
    ("retry-after", ""),
    ("server", ""),
    ("set-cookie", ""),
    ("strict-transport-security", ""),
    ("transfer-encoding", ""),
    ("user-agent", ""),
    ("vary", ""),
    ("via", ""),
    ("www-authenticate", ""),
];

/// Bits of the code for every byte, and at last for the end mark. Appendix B.
/// The codes themselves follow from the lengths: shorter first, then by byte.
const CODE_BITS: [u8; 257] = [
    13, 23, 28, 28, 28, 28, 28, 28, 28, 24, 30, 28, 28, 30, 28, 28, 28, 28, 28, 28, 28, 28, 30, 28,
    28, 28, 28, 28, 28, 28, 28, 28, 6, 10, 10, 12, 13, 6, 8, 11, 10, 10, 8, 11, 8, 6, 6, 6, 5, 5,
    5, 6, 6, 6, 6, 6, 6, 6, 7, 8, 15, 6, 12, 10, 13, 6, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7,
    7, 7, 7, 7, 7, 7, 7, 7, 8, 7, 8, 13, 19, 13, 14, 6, 15, 5, 6, 5, 6, 5, 6, 6, 6, 5, 7, 7, 6, 6,
    6, 5, 6, 7, 6, 5, 5, 6, 7, 7, 7, 7, 7, 15, 11, 14, 13, 28, 20, 22, 20, 20, 22, 22, 22, 23, 22,
    23, 23, 23, 23, 23, 24, 23, 24, 24, 22, 23, 24, 23, 23, 23, 23, 21, 22, 23, 22, 23, 23, 24, 22,
    21, 20, 22, 22, 23, 23, 21, 23, 22, 22, 24, 21, 22, 23, 23, 21, 21, 22, 21, 23, 22, 23, 23, 20,
    22, 22, 22, 23, 22, 22, 23, 26, 26, 20, 19, 22, 23, 22, 25, 26, 26, 26, 27, 27, 26, 24, 25, 19,
    21, 26, 27, 27, 26, 27, 24, 21, 21, 26, 26, 28, 27, 27, 27, 20, 24, 20, 21, 22, 21, 21, 23, 22,
    22, 25, 25, 24, 24, 26, 23, 26, 27, 26, 26, 27, 27, 27, 27, 27, 28, 27, 27, 27, 27, 27, 26, 30,
];

pub(crate) struct Decoder {
    /// Newest first.
    table: VecDeque<(String, String)>,
    size: usize,
    limit: usize,
}

/// The block is damaged. After that the whole connection is useless.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Damaged;

type Result<T> = std::result::Result<T, Damaged>;

impl Decoder {
    pub fn new() -> Self {
        Self {
            table: VecDeque::new(),
            size: 0,
            limit: TABLE_SIZE,
        }
    }

    pub fn decode(&mut self, mut block: &[u8]) -> Result<Headers> {
        let input = &mut block;
        let mut headers = Headers::new();
        let mut size = 0;
        while let Some(&first) = input.first() {
            let header = if first & 0x80 != 0 {
                let index = integer(input, 7)?;
                self.get(index)?
            } else if first & 0xc0 == 0x40 {
                let header = self.literal(input, 6)?;
                self.insert(header.clone());
                header
            } else if first & 0xe0 == 0x20 {
                // New table size. Only allowed at the start.
                let limit = integer(input, 5)?;
                if limit > TABLE_SIZE || !headers.is_empty() {
                    return Err(Damaged);
                }
                self.limit = limit;
                self.shrink(0);
                continue;
            } else {
                self.literal(input, 4)?
            };
            size += header.0.len() + header.1.len() + 32;
            if size > MAX_LIST || headers.len() == MAX_HEADERS {
                return Err(Damaged);
            }
            headers.push(header);
        }
        Ok(headers)
    }

    fn get(&self, index: usize) -> Result<(String, String)> {
        let index = index.checked_sub(1).ok_or(Damaged)?;
        if let Some((name, value)) = STATIC.get(index) {
            return Ok(((*name).into(), (*value).into()));
        }
        self.table.get(index - STATIC.len()).cloned().ok_or(Damaged)
    }

    fn literal(&self, input: &mut &[u8], bits: u32) -> Result<(String, String)> {
        let name = match integer(input, bits)? {
            0 => string(input)?,
            index => self.get(index)?.0,
        };
        Ok((name, string(input)?))
    }

    fn insert(&mut self, header: (String, String)) {
        let size = entry_size(&header);
        self.shrink(size);
        // An entry that never fits empties the table. That is not an error.
        if size <= self.limit {
            self.size += size;
            self.table.push_front(header);
        }
    }

    /// Drops the oldest entries until `extra` more bytes fit.
    fn shrink(&mut self, extra: usize) {
        while self.size + extra > self.limit {
            let Some(old) = self.table.pop_back() else {
                return;
            };
            self.size -= entry_size(&old);
        }
    }
}

/// The size that both sides count. Every char stands for one byte.
fn entry_size((name, value): &(String, String)) -> usize {
    name.chars().count() + value.chars().count() + 32
}

fn take<'a>(input: &mut &'a [u8], length: usize) -> Result<&'a [u8]> {
    let (taken, rest) = input.split_at_checked(length).ok_or(Damaged)?;
    *input = rest;
    Ok(taken)
}

fn integer(input: &mut &[u8], bits: u32) -> Result<usize> {
    let mask = (1usize << bits) - 1;
    let mut value = take(input, 1)?[0] as usize & mask;
    if value < mask {
        return Ok(value);
    }
    for shift in [0, 7, 14, 21] {
        let byte = take(input, 1)?[0] as usize;
        value += (byte & 127) << shift;
        if byte < 128 {
            return Ok(value);
        }
    }
    Err(Damaged)
}

fn string(input: &mut &[u8]) -> Result<String> {
    let packed = input.first().is_some_and(|byte| byte & 0x80 != 0);
    let length = integer(input, 7)?;
    let bytes = take(input, length)?;
    if packed {
        unpack(bytes)
    } else {
        Ok(bytes.iter().copied().map(char::from).collect())
    }
}

/// For every length: the first code, and the symbols with codes of this length.
struct Codes(Vec<(u32, Vec<u16>)>);

fn codes() -> &'static Codes {
    static CODES: OnceLock<Codes> = OnceLock::new();
    CODES.get_or_init(|| {
        let mut code = 0;
        let of_length = |length| {
            let symbols: Vec<u16> = (0..257)
                .filter(|symbol| CODE_BITS[*symbol as usize] == length)
                .collect();
            code <<= 1;
            let first = code;
            code += symbols.len() as u32;
            (first, symbols)
        };
        Codes((1..=30).map(of_length).collect())
    })
}

fn unpack(bytes: &[u8]) -> Result<String> {
    let codes = &codes().0;
    let mut text = String::with_capacity(bytes.len() * 3 / 2);
    let (mut code, mut length) = (0u32, 0);
    for byte in bytes {
        for bit in (0..8).rev() {
            code = code << 1 | u32::from(byte >> bit & 1);
            let (first, symbols) = codes.get(length).ok_or(Damaged)?;
            length += 1;
            let symbol = code
                .checked_sub(*first)
                .and_then(|at| symbols.get(at as usize));
            if let Some(&symbol) = symbol {
                // The end mark must not appear inside.
                text.push(u8::try_from(symbol).map_err(|_| Damaged)?.into());
                (code, length) = (0, 0);
            }
        }
    }
    // The last byte is filled up with ones.
    if length > 7 || code != (1 << length) - 1 {
        return Err(Damaged);
    }
    Ok(text)
}

/// `headers` must have lower case names.
pub(crate) fn encode<'a>(headers: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, value) in headers {
        if let Some(at) = STATIC.iter().position(|entry| *entry == (name, value)) {
            put_integer(&mut out, 0x80, 7, at + 1);
            continue;
        }
        // "Never indexed" asks proxies to keep secrets out of their tables too.
        let kind = if matches!(name, "cookie" | "authorization") {
            0x10
        } else {
            0
        };
        match STATIC.iter().position(|entry| entry.0 == name) {
            Some(at) => put_integer(&mut out, kind, 4, at + 1),
            None => {
                out.push(kind);
                put_string(&mut out, name);
            }
        }
        put_string(&mut out, value);
    }
    out
}

fn put_integer(out: &mut Vec<u8>, start: u8, bits: u32, mut value: usize) {
    let mask = (1usize << bits) - 1;
    if value < mask {
        out.push(start | value as u8);
        return;
    }
    out.push(start | mask as u8);
    value -= mask;
    while value >= 128 {
        out.push(value as u8 | 128);
        value >>= 7;
    }
    out.push(value as u8);
}

/// Every char is one byte on the wire.
fn put_string(out: &mut Vec<u8>, text: &str) {
    put_integer(out, 0, 7, text.chars().count());
    out.extend(text.chars().map(|c| c as u8));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        let digits: Vec<_> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
        digits
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }

    fn list(text: &str) -> Headers {
        text.lines()
            .filter_map(|line| line.trim().split_once(": "))
            .map(|(a, b)| (a.into(), b.into()))
            .collect()
    }

    /// The examples of RFC 7541, C.4 and C.6, use Huffman codes and the dynamic table.
    #[test]
    fn decodes_the_examples_of_the_standard() {
        let mut decoder = Decoder::new();
        let first = ":method: GET\n:scheme: http\n:path: /\n:authority: www.example.com";
        let block = hex("8286 8441 8cf1 e3c2 e5f2 3a6b a0ab 90f4 ff");
        assert_eq!(decoder.decode(&block).unwrap(), list(first));
        let block = hex("8286 84be 5886 a8eb 1064 9cbf");
        let second = format!("{first}\ncache-control: no-cache");
        assert_eq!(decoder.decode(&block).unwrap(), list(&second));
        assert_eq!(decoder.size, 110);

        // The examples for responses use a table of 256 bytes.
        let mut decoder = Decoder::new();
        decoder.limit = 256;
        let block = hex(
            "4882 6402 5885 aec3 771a 4b61 96d0 7abe 9410 54d4 44a8 2005 9504 0b81 66e0 82a6 \
             2d1b ff6e 919d 29ad 1718 63c7 8f0b 97c8 e9ae 82ae 43d3",
        );
        let first = ":status: 302\ncache-control: private\n\
            date: Mon, 21 Oct 2013 20:13:21 GMT\nlocation: https://www.example.com";
        assert_eq!(decoder.decode(&block).unwrap(), list(first));
        assert_eq!(decoder.size, 222);
        let block = hex("4883 640e ffc1 c0bf");
        let second = first.replace("302", "307");
        let mut decoded = decoder.decode(&block).unwrap();
        decoded.sort();
        let mut second = list(&second);
        second.sort();
        assert_eq!(decoded, second);
        assert_eq!(decoder.size, 222);
    }

    #[test]
    fn reads_what_it_writes() {
        let long = "ü".repeat(5000);
        let headers = [
            (":method", "GET"),
            (":path", "/x?y"),
            ("cookie", "a=b"),
            ("x-long", &long),
            ("x-empty", ""),
        ];
        let block = encode(headers);
        let decoded = Decoder::new().decode(&block).unwrap();
        let decoded: Vec<_> = decoded.iter().map(|(a, b)| (&a[..], &b[..])).collect();
        assert_eq!(decoded, headers);
    }

    #[test]
    fn refuses_damaged_blocks() {
        for block in [
            "80",                   // index 0
            "ff ff ff ff ff 7f",    // huge index
            "be",                   // empty dynamic table
            "3f e2 1f",             // larger table than agreed
            "82 20",                // size change in the middle
            "00 05 61",             // cut off
            "00 81 ff 00",          // eight bits of filling
            "00 84 ff ff ff fc 00", // the end mark
            "00 81 00 00",          // filled with zeros
        ] {
            assert_eq!(Decoder::new().decode(&hex(block)), Err(Damaged), "{block}");
        }
        // One stored header, repeated again and again.
        let mut bomb = vec![0x40, 1, b'a', 0x7f, 0xa1, 0x1e];
        bomb.extend([b'x'; 4000]);
        bomb.extend([0xbe; 100]);
        assert_eq!(Decoder::new().decode(&bomb), Err(Damaged));
    }

    #[test]
    fn survives_random_blocks() {
        let mut seed = 1u32;
        for _ in 0..20_000 {
            let block: Vec<u8> = (0..40)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (seed >> 24) as u8
                })
                .collect();
            let _ = Decoder::new().decode(&block);
        }
    }
}
