//! What goes over the network. The browser process builds this from the entries of a page, so
//! that a page can never write headers itself.

use std::fmt::Write;
use std::hash::{BuildHasher, RandomState};

/// `enctype`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Encoding {
    #[default]
    Url,
    Multipart,
    Plain,
}

/// A name with its value, already in the encoding of the form.
#[derive(Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: Vec<u8>,
    pub value: Value,
}

#[derive(Clone, PartialEq, Eq)]
pub enum Value {
    Text(Vec<u8>),
    /// A chosen file by its number; 0 when none was chosen.
    File(u32),
}

/// A part of a body.
#[derive(Clone, PartialEq, Eq)]
pub enum Piece {
    Bytes(Vec<u8>),
    /// The contents of this file.
    File(u32),
}

#[derive(Clone, PartialEq, Eq)]
pub struct Body {
    /// For the `Content-Type` header.
    pub kind: String,
    pub pieces: Vec<Piece>,
}

fn escape(bytes: &[u8], out: &mut String) {
    for byte in bytes {
        match byte {
            b' ' => out.push('+'),
            b'*' | b'-' | b'.' | b'_' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' => {
                out.push(char::from(*byte));
            }
            _ => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
}

/// `name=value&name=value`, for addresses and for simple bodies.
pub fn query(entries: &[Entry]) -> String {
    let mut out = String::new();
    for entry in entries {
        if !out.is_empty() {
            out.push('&');
        }
        escape(&entry.name, &mut out);
        out.push('=');
        if let Value::Text(text) = &entry.value {
            escape(text, &mut out);
        }
    }
    out
}

/// Keeps names inside their quotes and on their line.
fn quoted(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len());
    for byte in name {
        match byte {
            b'"' => out.extend(b"%22"),
            b'\r' => out.extend(b"%0D"),
            b'\n' => out.extend(b"%0A"),
            byte => out.push(*byte),
        }
    }
    out
}

/// A line that no page can guess, to separate the parts of a body.
pub fn boundary() -> String {
    let part = || RandomState::new().hash_one(0);
    format!("----FangForm{:016x}{:016x}", part(), part())
}

/// The body for `entries`. `file` tells the name and the type of a file.
pub fn body(
    encoding: Encoding,
    entries: &[Entry],
    boundary: &str,
    file: impl Fn(u32) -> Option<(String, String)>,
) -> Body {
    let mut bytes = Vec::new();
    let mut pieces = Vec::new();
    let kind = match encoding {
        Encoding::Url => {
            bytes = query(entries).into_bytes();
            "application/x-www-form-urlencoded".to_owned()
        }
        Encoding::Plain => {
            for entry in entries {
                bytes.extend(&entry.name);
                bytes.push(b'=');
                if let Value::Text(text) = &entry.value {
                    bytes.extend(text);
                }
                bytes.extend(b"\r\n");
            }
            "text/plain".to_owned()
        }
        Encoding::Multipart => {
            for entry in entries {
                bytes.extend(format!("--{boundary}\r\n").as_bytes());
                bytes.extend(b"Content-Disposition: form-data; name=\"");
                bytes.extend(quoted(&entry.name));
                bytes.push(b'"');
                match &entry.value {
                    Value::Text(text) => {
                        bytes.extend(b"\r\n\r\n");
                        bytes.extend(text);
                    }
                    Value::File(number) => {
                        let known = file(*number);
                        let (name, mut kind) = known.clone().unwrap_or_default();
                        let good = |byte: u8| byte.is_ascii_graphic() || byte == b' ';
                        if kind.is_empty() || !kind.bytes().all(good) {
                            kind = "application/octet-stream".to_owned();
                        }
                        bytes.extend(b"; filename=\"");
                        bytes.extend(quoted(name.as_bytes()));
                        bytes.extend(format!("\"\r\nContent-Type: {kind}\r\n\r\n").as_bytes());
                        if known.is_some() {
                            pieces.push(Piece::Bytes(std::mem::take(&mut bytes)));
                            pieces.push(Piece::File(*number));
                        }
                    }
                }
                bytes.extend(b"\r\n");
            }
            bytes.extend(format!("--{boundary}--\r\n").as_bytes());
            format!("multipart/form-data; boundary={boundary}")
        }
    };
    pieces.push(Piece::Bytes(bytes));
    Body { kind, pieces }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(name: &str, value: &str) -> Entry {
        Entry {
            name: name.into(),
            value: Value::Text(value.into()),
        }
    }

    fn shown(body: &Body) -> String {
        let show = |piece: &Piece| match piece {
            Piece::Bytes(bytes) => String::from_utf8(bytes.clone()).unwrap(),
            Piece::File(number) => format!("<{number}>"),
        };
        body.pieces.iter().map(show).collect()
    }

    #[test]
    fn writes_queries() {
        let entries = [text("a b", "ı&=+~"), text("", "*-._"), text("x", "1\r\n2")];
        assert_eq!(query(&entries), "a+b=%C4%B1%26%3D%2B%7E&=*-._&x=1%0D%0A2");
        assert_eq!(query(&[]), "");
    }

    #[test]
    fn writes_parts() {
        let file = |name: &str, number| Entry {
            name: name.into(),
            value: Value::File(number),
        };
        let entries = [text("a\"\r\nX: 1", "v\r\nw"), file("f", 7), file("none", 0)];
        let files =
            |number| (number == 7).then(|| ("ü\"\n.txt".into(), "text/plain\r\nX: 1".into()));
        let body = body(Encoding::Multipart, &entries, "B", files);
        assert_eq!(body.kind, "multipart/form-data; boundary=B");
        assert_eq!(
            shown(&body),
            "--B\r\nContent-Disposition: form-data; name=\"a%22%0D%0AX: 1\"\r\n\r\nv\r\nw\r\n\
             --B\r\nContent-Disposition: form-data; name=\"f\"; filename=\"ü%22%0A.txt\"\r\n\
             Content-Type: application/octet-stream\r\n\r\n<7>\r\n\
             --B\r\nContent-Disposition: form-data; name=\"none\"; filename=\"\"\r\n\
             Content-Type: application/octet-stream\r\n\r\n\r\n--B--\r\n"
        );
    }

    #[test]
    fn writes_plain_text() {
        let body = body(Encoding::Plain, &[text("a", "b c")], "", |_| None);
        assert_eq!(
            (shown(&body).as_str(), &*body.kind),
            ("a=b c\r\n", "text/plain")
        );
        assert_ne!(boundary(), boundary());
    }
}
