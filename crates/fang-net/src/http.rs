//! Reads HTTP/1.1 responses.

use flate2::read::MultiGzDecoder;
use std::io::{self, BufRead, Read};

const MAX_LINE: u64 = 64 * 1024;
const MAX_HEADERS: usize = 200;
/// Limit after decompression, so a small response cannot fill the memory.
const MAX_BODY: u64 = 32 * 1024 * 1024;

/// Status, headers and body.
pub(crate) type Parts = (u16, Vec<(String, String)>, Vec<u8>);

pub(crate) fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn bad(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn line(input: &mut impl BufRead) -> io::Result<String> {
    let mut bytes = Vec::new();
    input.take(MAX_LINE).read_until(b'\n', &mut bytes)?;
    if bytes.pop() != Some(b'\n') {
        return Err(bad("incomplete or too long line"));
    }
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    // Header bytes outside ASCII are Latin-1.
    Ok(bytes.into_iter().map(char::from).collect())
}

pub(crate) fn read(mut input: impl BufRead) -> io::Result<Parts> {
    let (status, headers) = loop {
        let (status, headers) = head(&mut input)?;
        if !(100..200).contains(&status) {
            break (status, headers);
        }
    };
    let compressed = match header(&headers, "content-encoding") {
        None => false,
        Some(name) if name.eq_ignore_ascii_case("identity") => false,
        Some(name) if name.to_ascii_lowercase().ends_with("gzip") => true,
        Some(_) => return Err(bad("unsupported content encoding")),
    };
    let empty = matches!(status, 204 | 304);
    let chunked = header(&headers, "transfer-encoding")
        .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"));
    let body = if empty {
        Vec::new()
    } else if chunked {
        decode(Chunked::new(input), compressed)?
    } else if let Some(length) = header(&headers, "content-length") {
        let length = length
            .trim()
            .parse()
            .map_err(|_| bad("bad content length"))?;
        let exact = Exact {
            input,
            left: length,
        };
        decode(exact, compressed)?
    } else {
        decode(CloseEnds(input), compressed)?
    };
    Ok((status, headers, body))
}

fn head(input: &mut impl BufRead) -> io::Result<(u16, Vec<(String, String)>)> {
    let first = line(input)?;
    let status = first
        .strip_prefix("HTTP/1.")
        .and_then(|rest| rest.split(' ').nth(1))
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| bad("not an HTTP/1 response"))?;
    let mut headers = Vec::new();
    loop {
        let line = line(input)?;
        if line.is_empty() {
            return Ok((status, headers));
        }
        if headers.len() == MAX_HEADERS {
            return Err(bad("too many headers"));
        }
        let (key, value) = line.split_once(':').ok_or_else(|| bad("bad header"))?;
        headers.push((key.to_owned(), value.trim().to_owned()));
    }
}

fn decode(input: impl Read, compressed: bool) -> io::Result<Vec<u8>> {
    let mut body = Vec::new();
    if compressed {
        MultiGzDecoder::new(input)
            .take(MAX_BODY + 1)
            .read_to_end(&mut body)?;
    } else {
        input.take(MAX_BODY + 1).read_to_end(&mut body)?;
    }
    if body.len() as u64 > MAX_BODY {
        return Err(bad("page is too large"));
    }
    Ok(body)
}

/// A body with a known length. Ending early is an error.
struct Exact<R> {
    input: R,
    left: u64,
}

impl<R: Read> Read for Exact<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = (&mut self.input).take(self.left).read(buffer)?;
        if read == 0 && self.left > 0 && !buffer.is_empty() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.left -= read as u64;
        Ok(read)
    }
}

/// A body that ends when the connection closes. Many servers skip the TLS goodbye.
struct CloseEnds<R>(R);

impl<R: Read> Read for CloseEnds<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self.0.read(buffer) {
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(0),
            result => result,
        }
    }
}

struct Chunked<R> {
    input: R,
    left: u64,
    started: bool,
    done: bool,
}

impl<R: BufRead> Chunked<R> {
    fn new(input: R) -> Self {
        Self {
            input,
            left: 0,
            started: false,
            done: false,
        }
    }
}

impl<R: BufRead> Read for Chunked<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.done || buffer.is_empty() {
            return Ok(0);
        }
        if self.left == 0 {
            if self.started && !line(&mut self.input)?.is_empty() {
                return Err(bad("bad chunk end"));
            }
            self.started = true;
            let size = line(&mut self.input)?;
            let size = size.split(';').next().unwrap_or("").trim();
            if size.starts_with('+') {
                return Err(bad("bad chunk size"));
            }
            self.left = u64::from_str_radix(size, 16).map_err(|_| bad("bad chunk size"))?;
            if self.left == 0 {
                self.done = true;
                return Ok(0);
            }
        }
        let read = (&mut self.input).take(self.left).read(buffer)?;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.left -= read as u64;
        Ok(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;

    fn body(response: &[u8]) -> io::Result<Vec<u8>> {
        read(response).map(|(_, _, body)| body)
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
        assert_eq!(read(&early[..]).unwrap().0, 204);
    }

    #[test]
    fn unpacks_gzip_and_limits_size() {
        let pack = |data: &[u8]| {
            let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
            encoder.write_all(data).unwrap();
            let mut out = b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\n\r\n".to_vec();
            out.extend(encoder.finish().unwrap());
            out
        };
        assert_eq!(body(&pack("çok".as_bytes())).unwrap(), "çok".as_bytes());
        assert!(body(&pack(&vec![0; MAX_BODY as usize + 1])).is_err());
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
            b"HTTP/1.1 200 OK\r\nContent-Encoding: br\r\n\r\nx",
        ] {
            assert!(
                body(response).is_err(),
                "{:?}",
                String::from_utf8_lossy(response)
            );
        }
    }
}
