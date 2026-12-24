//! Reads HTTP/1.1 responses.

use crate::date;
use crate::error::Error;
use flate2::read::{DeflateDecoder, MultiGzDecoder, ZlibDecoder};
use std::io::{self, BufRead, Read};

const MAX_LINE: u64 = 64 * 1024;
const MAX_HEAD: usize = 256 * 1024;
const MAX_HEADERS: usize = 200;
const MAX_ENCODINGS: usize = 3;
const PIECE: usize = 16 * 1024;

pub(crate) type Headers = Vec<(String, String)>;

/// Status, headers and body.
#[derive(Debug)]
pub(crate) struct Parts {
    pub status: u16,
    pub headers: Headers,
    pub body: Vec<u8>,
}

/// Follows a body while it arrives.
pub(crate) trait Watch {
    /// Whether [`Watch::piece`] gets the body, however long it is. Otherwise it is kept in
    /// memory.
    fn takes(&self, status: u16, headers: &Headers) -> bool;
    fn piece(&self, piece: &[u8]) -> io::Result<()>;
    /// Sees the body so far whenever more of it arrived.
    fn show(&self, status: u16, headers: &Headers, body: &[u8]);
}

pub(crate) fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    all(headers, name).next()
}

pub(crate) fn all<'a>(
    headers: &'a [(String, String)],
    name: &str,
) -> impl Iterator<Item = &'a str> {
    headers
        .iter()
        .filter(move |(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

/// The words of a header that holds a list, over all its lines.
pub(crate) fn words<'a>(
    headers: &'a [(String, String)],
    name: &str,
) -> impl Iterator<Item = &'a str> {
    all(headers, name)
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .filter(|word| !word.is_empty())
}

/// What proves that a file is still the same, byte for byte, when a download goes on. A weak
/// `ETag` does not, and neither does a file that changed just before it was sent.
pub fn strong_validator(headers: &[(String, String)]) -> Option<&str> {
    if let Some(tag) = header(headers, "etag") {
        let whole = tag.len() > 2 && tag.starts_with('"') && tag.ends_with('"');
        return Some(tag).filter(|_| whole);
    }
    let changed = header(headers, "last-modified")?;
    let sent = date::parse(header(headers, "date")?)?;
    (date::parse(changed)? + 60 <= sent).then_some(changed)
}

fn bad(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn line(input: &mut impl BufRead) -> io::Result<String> {
    let mut bytes = Vec::new();
    input.take(MAX_LINE).read_until(b'\n', &mut bytes)?;
    if bytes.is_empty() {
        // The connection ended between two lines, or before the answer.
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if bytes.pop() != Some(b'\n') {
        return Err(bad("incomplete or too long line"));
    }
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    // Header bytes outside ASCII are Latin-1.
    Ok(bytes.into_iter().map(char::from).collect())
}

/// Reads one response. The flag tells whether the connection can be used again.
/// `bodiless` is for answers to HEAD, `limit` is for the body after decompression.
pub(crate) fn read(
    input: &mut impl BufRead,
    bodiless: bool,
    limit: u64,
    watch: &dyn Watch,
) -> io::Result<(Parts, bool)> {
    let mut hints = 0;
    let (version, status, headers) = loop {
        let (version, status, headers) = head(input)?;
        if !(100..200).contains(&status) {
            break (version, status, headers);
        }
        hints += 1;
        if status == 101 || hints > 10 {
            return Err(bad("unexpected status"));
        }
    };
    let mut keep = version >= 1
        && !words(&headers, "connection").any(|word| word.eq_ignore_ascii_case("close"));

    let kind = if bodiless || matches!(status, 204 | 304) {
        Framing::Length(0)
    } else if header(&headers, "transfer-encoding").is_some() {
        // Only one meaning is safe. Servers and proxies that disagree about the end of a
        // response let an attacker slip in a second one.
        if !words(&headers, "transfer-encoding").eq(["chunked"]) {
            return Err(bad("unsupported transfer encoding"));
        }
        keep &= header(&headers, "content-length").is_none();
        Framing::Chunked {
            left: 0,
            started: false,
        }
    } else if let Some(length) = header(&headers, "content-length") {
        let mut lengths = words(&headers, "content-length");
        if length.is_empty() || !lengths.all(|other| Some(other) == length.split(',').next()) {
            return Err(bad("conflicting content lengths"));
        }
        let length = length.split(',').next().unwrap_or("");
        if !length.bytes().all(|b| b.is_ascii_digit()) {
            return Err(bad("bad content length"));
        }
        Framing::Length(length.parse().map_err(|_| bad("bad content length"))?)
    } else {
        keep = false;
        Framing::UntilClose
    };

    let takes = !bodiless && watch.takes(status, &headers);
    let mut raw = Body {
        input,
        framing: kind,
        read: 0,
        limit: if takes { u64::MAX } else { limit },
    };
    let body = if matches!(raw.framing, Framing::Length(0)) {
        Vec::new()
    } else {
        body(&mut raw, status, &headers, limit, takes, watch)?
    };
    // A decoder can stop before the end of the stream. Read the small rest, or give up
    // the connection.
    keep = keep
        && raw.framing.ended()
            | matches!(
                (&mut raw).take(1024).read_to_end(&mut Vec::new()),
                Ok(0..1024)
            );
    let parts = Parts {
        status,
        headers,
        body,
    };
    Ok((parts, keep))
}

fn head(input: &mut impl BufRead) -> io::Result<(u8, u16, Headers)> {
    let first = line(input)?;
    let (version, status) = first
        .strip_prefix("HTTP/1.")
        .and_then(|rest| {
            let mut words = rest.split(' ');
            let version = words.next()?.parse().ok()?;
            let status = words.next().filter(|code| code.len() == 3)?.parse().ok()?;
            Some((version, status))
        })
        .ok_or_else(|| bad("not an HTTP/1 response"))?;
    let mut headers = Vec::new();
    let mut size = 0;
    loop {
        let line = line(input)?;
        if line.is_empty() {
            return Ok((version, status, headers));
        }
        size += line.len();
        if headers.len() == MAX_HEADERS || size > MAX_HEAD {
            return Err(bad("too many headers"));
        }
        let (key, value) = line.split_once(':').ok_or_else(|| bad("bad header"))?;
        headers.push((key.to_owned(), value.trim().to_owned()));
    }
}

/// Undoes `Content-Encoding`. The result goes to `watch` in pieces if it takes them. Otherwise
/// it is returned, and the size limit applies.
pub(crate) fn body(
    raw: impl Read,
    status: u16,
    headers: &Headers,
    limit: u64,
    takes: bool,
    watch: &dyn Watch,
) -> io::Result<Vec<u8>> {
    let encodings: Vec<_> = words(headers, "content-encoding")
        .map(str::to_ascii_lowercase)
        .filter(|name| name != "identity")
        .collect();
    if encodings.len() > MAX_ENCODINGS {
        return Err(bad("too many content encodings"));
    }
    if encodings.is_empty() && !takes {
        let length = header(headers, "content-length").and_then(|text| text.parse::<u64>().ok());
        if length.is_some_and(|length| length > limit) {
            return Err(Error::TooLarge(limit).into());
        }
    }
    let mut input: Box<dyn Read + '_> = Box::new(raw);
    // The last encoding in the header was applied last.
    for name in encodings.iter().rev() {
        input = match name.as_str() {
            "gzip" | "x-gzip" => Box::new(MultiGzDecoder::new(input)),
            "br" => Box::new(brotli_decompressor::Decompressor::new(input, 4096)),
            "deflate" => inflate(input)?,
            _ => return Err(bad("unsupported content encoding")),
        };
    }
    let mut body = Vec::new();
    let mut piece = [0; PIECE];
    loop {
        let read = match input.read(&mut piece) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if read == 0 {
            break;
        }
        if takes {
            watch.piece(&piece[..read])?;
            continue;
        }
        body.extend_from_slice(&piece[..read]);
        if body.len() as u64 > limit {
            return Err(Error::TooLarge(limit).into());
        }
        watch.show(status, headers, &body);
    }
    // The vector grows in big steps. Bodies live long enough to give the rest back.
    body.shrink_to_fit();
    Ok(body)
}

/// The standard means zlib by "deflate", but some servers send the bare format.
fn inflate<'a>(mut input: Box<dyn Read + 'a>) -> io::Result<Box<dyn Read + 'a>> {
    let mut start = Vec::with_capacity(2);
    (&mut input).take(2).read_to_end(&mut start)?;
    let zlib = matches!(start[..], [a, b] if a & 15 == 8 && u16::from_be_bytes([a, b]) % 31 == 0);
    let input = io::Cursor::new(start).chain(input);
    Ok(if zlib {
        Box::new(ZlibDecoder::new(input))
    } else {
        Box::new(DeflateDecoder::new(input))
    })
}

enum Framing {
    Length(u64),
    /// `left` counts the rest of the current chunk.
    Chunked {
        left: u64,
        started: bool,
    },
    /// The body ends when the connection closes.
    UntilClose,
    Done,
}

impl Framing {
    fn ended(&self) -> bool {
        matches!(self, Self::Done | Self::Length(0))
    }
}

/// The bytes of one body, without its framing.
struct Body<'a, R> {
    input: &'a mut R,
    framing: Framing,
    read: u64,
    limit: u64,
}

impl<R: BufRead> Read for Body<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let left = match &mut self.framing {
            Framing::Done => 0,
            Framing::Length(left) => *left,
            Framing::Chunked { left: 0, started } => {
                if *started && !line(self.input)?.is_empty() {
                    return Err(bad("bad chunk end"));
                }
                let size = chunk_size(&line(self.input)?)?;
                if size == 0 {
                    trailers(self.input)?;
                    self.framing = Framing::Done;
                } else {
                    self.framing = Framing::Chunked {
                        left: size,
                        started: true,
                    };
                }
                size
            }
            Framing::Chunked { left, .. } => *left,
            Framing::UntilClose => u64::MAX,
        };
        if left == 0 {
            return Ok(0);
        }
        let read = match self.input.take(left).read(buffer) {
            // Many servers skip the TLS goodbye.
            Err(error)
                if error.kind() == io::ErrorKind::UnexpectedEof
                    && matches!(self.framing, Framing::UntilClose) =>
            {
                0
            }
            result => result?,
        };
        match &mut self.framing {
            Framing::Length(left) | Framing::Chunked { left, .. } => {
                if read == 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                *left -= read as u64;
            }
            _ => {}
        }
        // Compressed data that unpacks to nothing must not run forever either.
        self.read += read as u64;
        if self.read > self.limit.saturating_add(64 * 1024) {
            return Err(Error::TooLarge(self.limit).into());
        }
        Ok(read)
    }
}

fn chunk_size(line: &str) -> io::Result<u64> {
    let size = line.split(';').next().unwrap_or("").trim();
    if size.is_empty() || !size.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad("bad chunk size"));
    }
    u64::from_str_radix(size, 16).map_err(|_| bad("bad chunk size"))
}

fn trailers(input: &mut impl BufRead) -> io::Result<()> {
    for _ in 0..MAX_HEADERS {
        if line(input)?.is_empty() {
            return Ok(());
        }
    }
    Err(bad("too many trailers"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;

    const LIMIT: u64 = 1024 * 1024;

    /// Takes nothing.
    pub(crate) struct Nobody;

    impl Watch for Nobody {
        fn takes(&self, _: u16, _: &Headers) -> bool {
            false
        }

        fn piece(&self, _: &[u8]) -> io::Result<()> {
            Ok(())
        }

        fn show(&self, _: u16, _: &Headers, _: &[u8]) {}
    }

    fn full(mut response: &[u8]) -> io::Result<(Parts, bool)> {
        read(&mut response, false, LIMIT, &Nobody)
    }

    fn body(response: &[u8]) -> io::Result<Vec<u8>> {
        full(response).map(|(parts, _)| parts.body)
    }

    fn encoded(name: &str, data: &[u8]) -> Vec<u8> {
        let mut out = format!("HTTP/1.1 200 OK\r\nContent-Encoding: {name}\r\n\r\n").into_bytes();
        out.extend(data);
        out
    }

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn reads_bodies() {
        assert_eq!(
            body(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nabc").unwrap(),
            b"ab"
        );
        assert_eq!(body(b"HTTP/1.0 200 OK\r\n\r\nabc").unwrap(), b"abc");
        assert_eq!(
            body(b"HTTP/1.1 200\r\nTransfer-Encoding: chunked\r\n\r\n3;x\r\nabc\r\nA\r\n0123456789\r\n0\r\n\r\n")
                .unwrap(),
            b"abc0123456789"
        );
        let early = b"HTTP/1.1 103 Early Hints\r\nLink: x\r\n\r\nHTTP/1.1 204 No\r\n\r\n";
        assert_eq!(full(&early[..]).unwrap().0.status, 204);
    }

    #[test]
    fn trusts_only_strong_validators() {
        let check = |lines: &[(&str, &str)]| {
            let own = lines.iter().map(|(a, b)| ((*a).into(), (*b).into()));
            strong_validator(&own.collect::<Headers>()).map(str::to_owned)
        };
        let (old, new) = (
            "Sun, 06 Nov 1994 08:49:37 GMT",
            "Sun, 06 Nov 1994 08:50:37 GMT",
        );
        assert_eq!(check(&[("ETag", "\"a\"")]).as_deref(), Some("\"a\""));
        assert_eq!(
            check(&[("Date", new), ("Last-Modified", old)]).as_deref(),
            Some(old)
        );
        for weak in [
            &[("ETag", "W/\"a\""), ("Date", new), ("Last-Modified", old)][..],
            &[("ETag", "\"")],
            &[("ETag", "a")],
            &[("Last-Modified", old)],
            &[("Date", old), ("Last-Modified", old)],
            &[],
        ] {
            assert_eq!(check(weak), None, "{weak:?}");
        }
    }

    #[test]
    fn unpacks_and_limits_size() {
        let text = "çok".as_bytes();
        let one = gzip(text);
        assert_eq!(body(&encoded("gzip", &one)).unwrap(), text);
        assert_eq!(body(&encoded("gzip, gzip", &gzip(&one))).unwrap(), text);
        for zlib in [true, false] {
            let mut data = Vec::new();
            if zlib {
                let mut encoder = flate2::write::ZlibEncoder::new(&mut data, Compression::best());
                encoder.write_all(text).unwrap();
            } else {
                let mut encoder =
                    flate2::write::DeflateEncoder::new(&mut data, Compression::best());
                encoder.write_all(text).unwrap();
            }
            assert_eq!(body(&encoded("deflate", &data)).unwrap(), text);
        }
        // An uncompressed brotli stream: window, one stored block, the end.
        let brotli = [0x0b, 0x02, 0x80, b'h', b'e', b'l', b'l', b'o', 0x03];
        assert_eq!(body(&encoded("br", &brotli)).unwrap(), b"hello");
        assert!(body(&encoded("br", &brotli[..6])).is_err());

        let large = encoded("gzip", &gzip(&vec![0; LIMIT as usize + 1]));
        let error = Error::from(body(&large).unwrap_err());
        assert_eq!(error, Error::TooLarge(LIMIT));
        let large = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", LIMIT + 1);
        let error = Error::from(body(large.as_bytes()).unwrap_err());
        assert_eq!(error, Error::TooLarge(LIMIT));
        // Endless input that unpacks to nothing.
        let empty = gzip(b"").repeat(LIMIT as usize / 10);
        let error = Error::from(body(&encoded("gzip", &empty)).unwrap_err());
        assert_eq!(error, Error::TooLarge(LIMIT));
    }

    #[test]
    fn knows_when_a_connection_can_stay_open() {
        let keep = |text: &str| full(text.as_bytes()).unwrap().1;
        assert!(keep("HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\nx"));
        assert!(keep("HTTP/1.1 304 Not Modified\r\n\r\n"));
        assert!(keep(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\nx\r\n0\r\nA: b\r\n\r\n"
        ));
        for text in [
            "HTTP/1.1 200 OK\r\n\r\nx",
            "HTTP/1.0 200 OK\r\nContent-Length: 1\r\n\r\nx",
            "HTTP/1.1 200 OK\r\nConnection: x, Close\r\nContent-Length: 1\r\n\r\nx",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 9\r\n\r\n0\r\n\r\n",
        ] {
            assert!(!keep(text), "{text}");
        }
        // The decoder stops at the end of the gzip data, before the last chunk.
        let packed = gzip(b"x");
        let mut text = b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\n\
            Transfer-Encoding: chunked\r\n\r\n"
            .to_vec();
        text.extend(format!("{:x}\r\n", packed.len()).bytes());
        text.extend(packed);
        text.extend(b"\r\n0\r\n\r\n");
        assert!(full(&text).unwrap().1);
    }

    #[test]
    fn rejects_broken_responses() {
        for response in [
            &b""[..],
            b"HTTP/1.1",
            b"SSH-2.0\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nbad\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nabc",
            b"HTTP/1.1 200 OK\r\nContent-Length: -1\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nab",
            b"HTTP/1.1 200 OK\r\nContent-Encoding: zstd\r\n\r\nx",
            b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nab",
            b"HTTP/1.1 200 OK\r\nContent-Length: +1\r\n\r\na",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, chunked\r\n\r\n0\r\n\r\n",
            b"HTTP/1.1 101 Switching Protocols\r\n\r\n",
        ] {
            assert!(
                body(response).is_err(),
                "{:?}",
                String::from_utf8_lossy(response)
            );
        }
    }
}
