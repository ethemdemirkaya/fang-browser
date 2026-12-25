//! From bytes to text: finds out the encoding of pages, style sheets and scripts.

use encoding_rs::{Decoder, Encoding, UTF_8, WINDOWS_1252};

/// The start of a page, where it can name its encoding.
const HEAD: usize = 1024;

/// Decodes text using, in order: byte order mark, HTTP header, `<meta>` or `@charset`, a guess.
pub fn decode(bytes: &[u8], content_type: &str) -> String {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(HEAD)]);
    let encoding = charset(content_type).or_else(|| charset(&head));
    decode_as(bytes, encoding, WINDOWS_1252)
}

/// The same for a script, which cannot name its encoding. `page` is the encoding of the page.
pub fn decode_script(bytes: &[u8], content_type: &str, page: &'static Encoding) -> String {
    decode_as(bytes, charset(content_type), page)
}

fn decode_as(bytes: &[u8], known: Option<&'static Encoding>, other: &'static Encoding) -> String {
    let encoding = known.unwrap_or_else(|| {
        if std::str::from_utf8(bytes).is_ok() {
            UTF_8
        } else {
            other
        }
    });
    encoding.decode(bytes).0.into_owned()
}

/// The encoding that a `Content-Type` names.
pub fn charset(text: &str) -> Option<&'static Encoding> {
    let lower = text.to_ascii_lowercase();
    let at = lower.find("charset=")? + "charset=".len();
    let name = lower[at..].trim_start_matches(['"', '\'']);
    let end = name
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':')))
        .unwrap_or(name.len());
    Encoding::for_label(&name.as_bytes()[..end])
}

/// Decodes a page while it arrives.
pub struct Reader {
    kind: String,
    /// Bytes that wait until the encoding is known.
    waiting: Vec<u8>,
    /// The start had no name of an encoding.
    guesses: bool,
    decoder: Option<Decoder>,
}

impl Reader {
    pub fn new(kind: String) -> Self {
        Self {
            kind,
            waiting: Vec::new(),
            guesses: false,
            decoder: None,
        }
    }

    pub fn encoding(&self) -> &'static Encoding {
        self.decoder.as_ref().map_or(UTF_8, Decoder::encoding)
    }

    /// The next piece as text. `last`: nothing comes after it. Text may be kept back for later.
    pub fn read(&mut self, bytes: &[u8], last: bool) -> String {
        let mut text = String::new();
        if let Some(decoder) = &mut self.decoder {
            decode_piece(decoder, bytes, last, &mut text);
            return text;
        }
        self.waiting.extend(bytes);
        if !self.guesses {
            let head = &self.waiting[..self.waiting.len().min(HEAD)];
            let head = String::from_utf8_lossy(head);
            let known = charset(&self.kind).or_else(|| charset(&head));
            // Nothing that names an encoding comes after these tags.
            let ends = ["</head", "<body", "<p", "<div"];
            self.guesses =
                last || self.waiting.len() >= HEAD || ends.iter().any(|tag| head.contains(tag));
            if let Some(known) = known {
                self.start(known, last, &mut text);
                return text;
            }
        }
        if self.guesses {
            // Letters without accents are the same in all encodings that can be guessed.
            let plain = self.waiting.iter().position(|byte| !byte.is_ascii());
            let plain = plain.unwrap_or(self.waiting.len());
            text.extend(self.waiting.drain(..plain).map(char::from));
            let is_utf8 = match std::str::from_utf8(&self.waiting) {
                Ok(_) => true,
                Err(error) => error.valid_up_to() > 0 || error.error_len().is_none(),
            };
            // The first sign with an accent decides. It can be cut in the middle.
            if self.waiting.len() >= 4 || last {
                let guess = if is_utf8 { UTF_8 } else { WINDOWS_1252 };
                self.start(guess, last, &mut text);
            }
        }
        text
    }

    fn start(&mut self, encoding: &'static Encoding, last: bool, text: &mut String) {
        let decoder = self.decoder.insert(encoding.new_decoder());
        decode_piece(decoder, &std::mem::take(&mut self.waiting), last, text);
    }
}

fn decode_piece(decoder: &mut Decoder, bytes: &[u8], last: bool, text: &mut String) {
    if let Some(room) = decoder.max_utf8_buffer_length(bytes.len()) {
        text.reserve(room);
        let _ = decoder.decode_to_string(bytes, text, last);
        text.shrink_to_fit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads in pieces of this size.
    fn read(kind: &str, bytes: &[u8], size: usize) -> (String, &'static str) {
        let mut reader = Reader::new(kind.into());
        let pieces = bytes.chunks(size).map(|piece| reader.read(piece, false));
        let mut text: String = pieces.collect();
        text += &reader.read(&[], true);
        (text, reader.encoding().name())
    }

    #[test]
    fn decodes_turkish_pages_in_pieces() {
        let old = b"<title>I\xfe\xfdk</title>";
        let long = [&b"x".repeat(2000)[..], old].concat();
        for size in [1, 3, 5000] {
            for (kind, body, encoding) in [
                ("text/html; charset=utf-8", "Işık".as_bytes(), "UTF-8"),
                ("text/html", "Işık".as_bytes(), "UTF-8"),
                ("text/html", "\u{feff}Işık".as_bytes(), "UTF-8"),
                ("text/html;charset=iso-8859-9", old, "windows-1254"),
                (
                    "",
                    b"<meta charset='windows-1254'>I\xfe\xfdk",
                    "windows-1254",
                ),
            ] {
                let (text, found) = read(kind, body, size);
                assert!(
                    text.contains("Işık") && !text.contains('\u{feff}'),
                    "{text}"
                );
                assert_eq!(found, encoding);
            }
            let (text, found) = read("text/html", &long, size);
            assert!(text.contains("Iþýk"));
            assert_eq!(found, "windows-1252");
        }
    }

    #[test]
    fn shows_the_start_before_the_encoding_is_sure() {
        let mut reader = Reader::new("text/html".into());
        assert_eq!(reader.read(b"<title>x</title>", false), "");
        assert_eq!(
            reader.read(b"<body>y\xc4", false),
            "<title>x</title><body>y"
        );
        assert_eq!(reader.read(b"\xb1z", false), "");
        assert_eq!(reader.read(b"", true), "ız");
    }

    #[test]
    fn scripts_have_the_encoding_of_their_page() {
        let text = b"'charset=utf-16 \xfe'";
        assert!(decode_script(text, "", WINDOWS_1252).contains('þ'));
        let known = decode_script(text, "text/javascript; charset=iso-8859-9", UTF_8);
        assert!(known.contains('ş'));
        assert!(decode_script("ş".as_bytes(), "", WINDOWS_1252).contains('ş'));
    }
}
