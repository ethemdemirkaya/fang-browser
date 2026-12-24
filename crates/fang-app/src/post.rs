//! What a form sends with POST. It is built in the browser process from the entries that the
//! page process tells, and kept as long as the page can be loaded again.

use fang_forms::{Encoding, Entry, Piece, body, boundary};
use std::fs::File;
use std::io::{self, Read};
use std::path::PathBuf;

/// Everything is sent from RAM, so this limits the files of one form.
const MAX_BODY: u64 = 256 << 20;
/// Larger ones are forgotten as soon as the page is left.
const SMALL: usize = 64 << 10;

/// No `Debug`, because there can be passwords in it.
pub struct Post {
    /// The `Content-Type`.
    pub kind: String,
    parts: Vec<Part>,
    secret: bool,
}

enum Part {
    Bytes(Vec<u8>),
    File(PathBuf),
}

impl Post {
    /// `files` are those that the person chose on this page. The page only knows their numbers,
    /// which count from 1.
    pub fn new(encoding: Encoding, entries: &[Entry], files: &[PathBuf], secret: bool) -> Self {
        let file = |number: u32| files.get((number as usize).checked_sub(1)?);
        let about = |number| {
            let path = file(number)?;
            let name = path.file_name()?.to_string_lossy().into_owned();
            Some((name, mime(path).to_owned()))
        };
        let body = body(encoding, entries, &boundary(), about);
        let parts = body.pieces.into_iter().filter_map(|piece| match piece {
            Piece::Bytes(bytes) => Some(Part::Bytes(bytes)),
            Piece::File(number) => Some(Part::File(file(number)?.clone())),
        });
        Self {
            kind: body.kind,
            parts: parts.collect(),
            secret,
        }
    }

    /// Whether it should not stay in memory longer than its page.
    pub fn is_heavy(&self) -> bool {
        let mut size = 0;
        let has_file = self.parts.iter().any(|part| match part {
            Part::Bytes(bytes) => {
                size += bytes.len();
                false
            }
            Part::File(_) => true,
        });
        self.secret || has_file || size > SMALL
    }

    /// The whole body, with the files as they are now.
    pub fn read(&self) -> io::Result<Vec<u8>> {
        let mut body = Vec::new();
        for part in &self.parts {
            match part {
                Part::Bytes(bytes) => body.extend_from_slice(bytes),
                Part::File(path) => {
                    let room = MAX_BODY.saturating_sub(body.len() as u64);
                    let taken = File::open(path)?.take(room + 1).read_to_end(&mut body)?;
                    if taken as u64 > room {
                        let limit = format!("more than {} MB", MAX_BODY >> 20);
                        return Err(io::Error::other(limit));
                    }
                }
            }
        }
        Ok(body)
    }
}

/// The endings of files, with their types.
const TYPES: [(&str, &str); 22] = [
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("png", "image/png"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("avif", "image/avif"),
    ("bmp", "image/bmp"),
    ("svg", "image/svg+xml"),
    ("mp4", "video/mp4"),
    ("webm", "video/webm"),
    ("mov", "video/quicktime"),
    ("mp3", "audio/mpeg"),
    ("ogg", "audio/ogg"),
    ("wav", "audio/wav"),
    ("pdf", "application/pdf"),
    ("zip", "application/zip"),
    ("json", "application/json"),
    ("txt", "text/plain"),
    ("csv", "text/csv"),
    ("html", "text/html"),
    ("htm", "text/html"),
    ("xml", "text/xml"),
];

fn mime(path: &std::path::Path) -> &'static str {
    let ending = path.extension().unwrap_or_default().to_ascii_lowercase();
    let mut types = TYPES.iter();
    let found = types.find(|(known, _)| ending == *known);
    found.map_or("application/octet-stream", |(_, mime)| mime)
}

/// The endings that `accept` of a file field stands for. Empty means all files.
pub fn endings(accept: &str) -> Vec<String> {
    let mut found = Vec::new();
    for wanted in accept
        .split(',')
        .map(|part| part.trim().to_ascii_lowercase())
    {
        if let Some(ending) = wanted.strip_prefix('.') {
            // Nothing that means something else in a file dialog.
            if !ending.is_empty() && ending.chars().all(|c| c.is_ascii_alphanumeric()) {
                found.push(ending.to_owned());
            }
            continue;
        }
        let group = wanted.strip_suffix('*');
        let fits = TYPES.iter().filter(|(_, mime)| match group {
            Some(group) => group.ends_with('/') && mime.starts_with(group),
            None => *mime == wanted,
        });
        let before = found.len();
        found.extend(fits.map(|(ending, _)| (*ending).to_owned()));
        if found.len() == before && !wanted.is_empty() {
            // An unknown type must not hide the right files.
            return Vec::new();
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test::TempDir;
    use fang_forms::Value;

    fn file(name: &str, number: u32) -> Entry {
        Entry {
            name: name.into(),
            value: Value::File(number),
        }
    }

    #[test]
    fn puts_files_into_the_body() {
        let dir = TempDir::new();
        let path = dir.path().join("a.TXT");
        std::fs::write(&path, "inside").unwrap();
        let entries = [file("f", 1), file("other", 2), file("none", 0)];
        let post = Post::new(
            Encoding::Multipart,
            &entries,
            std::slice::from_ref(&path),
            false,
        );
        let body = String::from_utf8(post.read().unwrap()).unwrap();
        assert!(body.contains("filename=\"a.TXT\"\r\nContent-Type: text/plain\r\n\r\ninside\r\n"));
        // Numbers that nobody gave out are empty files, and folders are nobody's business.
        assert_eq!(body.matches("filename=\"\"").count(), 2);
        assert!(!body.contains(&*dir.path().to_string_lossy()));
        assert!(post.is_heavy());
        std::fs::remove_file(path).unwrap();
        assert!(post.read().is_err());
    }

    #[test]
    fn knows_what_to_forget() {
        let text = |length| Entry {
            name: "a".into(),
            value: Value::Text(vec![b'x'; length]),
        };
        let heavy =
            |length, secret| Post::new(Encoding::Url, &[text(length)], &[], secret).is_heavy();
        assert!(!heavy(10, false) && heavy(10, true) && heavy(100_000, false));
    }

    #[test]
    fn understands_accept() {
        assert_eq!(endings(".PDF, text/plain"), ["pdf", "txt"]);
        assert!(endings("image/*").contains(&"png".to_owned()));
        for all in ["", "image/*,x/unknown", "*", ".*;exe"] {
            assert!(endings(all).is_empty(), "{all}");
        }
    }
}
