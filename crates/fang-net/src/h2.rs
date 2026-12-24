//! A small HTTP/2 client (RFC 9113): many requests at the same time on one connection.
//!
//! Every connection has one thread that reads. Threads with a request write their own
//! frames, then wait until the reader has something for them.

use crate::error::{Error, Result};
use crate::hpack;
use crate::http::{self, Headers, Parts, Watch};
use crate::request::Cancel;
use crate::stream::{Deadline, POLL, SILENCE};
use rustls::ClientConnection;
use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
/// The smallest limit that the protocol allows, used in both directions.
const FRAME: usize = 16 * 1024;
const DEFAULT_WINDOW: i64 = 65_535;
const MAX_WINDOW: i64 = 0x7fff_ffff;
/// How much a server may send before a request has read it.
const STREAM_WINDOW: i64 = 1024 * 1024;
const CONNECTION_WINDOW: i64 = 4 * 1024 * 1024;
const MAX_STREAMS: usize = 100;
const MAX_BLOCK: usize = 256 * 1024;
/// Frames in a row that ask for work but bring nothing.
const MAX_IDLE_FRAMES: u32 = 1000;
/// How often the reader looks whether it is still needed.
const TICK: Duration = Duration::from_secs(1);
/// A server that takes no data for this long blocks all requests, so it is given up.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

mod frame {
    pub const DATA: u8 = 0;
    pub const HEADERS: u8 = 1;
    pub const RESET: u8 = 3;
    pub const SETTINGS: u8 = 4;
    pub const PUSH: u8 = 5;
    pub const PING: u8 = 6;
    pub const GOAWAY: u8 = 7;
    pub const WINDOW: u8 = 8;
    pub const CONTINUATION: u8 = 9;

    pub const END_STREAM: u8 = 1;
    pub const ACK: u8 = 1;
    pub const END_HEADERS: u8 = 4;
    pub const PADDED: u8 = 8;
    pub const PRIORITY: u8 = 32;
}

const REFUSED: u32 = 7;
const CANCEL: u32 = 8;

/// A failed request. `untouched` means that the server did not act on it.
#[derive(Debug)]
pub(crate) struct Failure {
    pub error: Error,
    pub untouched: bool,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self {
            error,
            untouched: false,
        }
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Error::from(error).into()
    }
}

pub(crate) struct Connection {
    tcp: TcpStream,
    state: Mutex<State>,
    changed: Condvar,
}

struct State {
    /// Nothing in tests.
    tls: Option<ClientConnection>,
    streams: HashMap<u32, Stream>,
    next: u32,
    decoder: hpack::Decoder,
    /// Received bytes that are not a whole frame yet.
    input: Vec<u8>,
    /// Headers that continue in the next frame: stream, flags and block.
    block: Option<(u32, u8, Vec<u8>)>,
    idle_frames: u32,
    send_window: i64,
    receive_window: i64,
    /// Bytes that were read, but not reported to the server yet.
    unreported: i64,
    max_streams: usize,
    peer_window: i64,
    peer_frame: usize,
    /// No new requests, but running ones can finish.
    draining: bool,
    dead: Option<Error>,
    last_used: Instant,
}

struct Stream {
    /// Waits here until the request takes it.
    head: Option<(u16, Headers)>,
    /// The head has arrived. What follows is the body.
    answered: bool,
    data: VecDeque<u8>,
    ended: bool,
    failed: Option<(Error, bool)>,
    send_window: i64,
    receive_window: i64,
    unreported: i64,
    heard: Instant,
}

impl Connection {
    /// Takes over a connection whose server agreed to HTTP/2.
    pub fn start(
        tcp: TcpStream,
        tls: Option<ClientConnection>,
        idle_time: Duration,
    ) -> Result<Arc<Self>> {
        tcp.set_write_timeout(Some(WRITE_TIMEOUT))?;
        tcp.set_read_timeout(Some(TICK))?;
        let connection = Arc::new(Self {
            tcp,
            state: Mutex::new(State {
                tls,
                streams: HashMap::new(),
                next: 1,
                decoder: hpack::Decoder::new(),
                input: Vec::new(),
                block: None,
                idle_frames: 0,
                send_window: DEFAULT_WINDOW,
                receive_window: CONNECTION_WINDOW,
                unreported: 0,
                max_streams: MAX_STREAMS,
                peer_window: DEFAULT_WINDOW,
                peer_frame: FRAME,
                draining: false,
                dead: None,
                last_used: Instant::now(),
            }),
            changed: Condvar::new(),
        });
        let mut hello = PREFACE.to_vec();
        let mut settings = Vec::new();
        for (id, value) in [
            (2u16, 0), // no push
            (3, 0),    // so no streams from the server
            (4, STREAM_WINDOW as u32),
            (6, MAX_BLOCK as u32),
        ] {
            settings.extend(id.to_be_bytes());
            settings.extend(value.to_be_bytes());
        }
        put_frame(&mut hello, frame::SETTINGS, 0, 0, &settings);
        let more = (CONNECTION_WINDOW - DEFAULT_WINDOW) as u32;
        put_frame(&mut hello, frame::WINDOW, 0, 0, &more.to_be_bytes());
        connection.state().send(&connection.tcp, &hello)?;

        let reader = connection.clone();
        std::thread::Builder::new()
            .name("fang-h2".into())
            .stack_size(256 * 1024)
            .spawn(move || reader.read_all(idle_time))?;
        Ok(connection)
    }

    /// Whether new requests can use this connection.
    pub fn is_open(&self) -> bool {
        let state = self.state();
        state.dead.is_none() && !state.draining
    }

    pub fn is_idle(&self) -> bool {
        self.state().streams.is_empty()
    }

    /// Whether no request was ever sent. Stream numbers start at 1.
    pub fn is_unused(&self) -> bool {
        self.state().next == 1
    }

    /// Closes the connection when the running requests are done.
    pub fn close(&self) {
        self.state().draining = true;
    }

    /// Sends one request and reads its answer.
    pub fn request(
        self: &Arc<Self>,
        head: &[(&str, &str)],
        body: &[u8],
        limit: u64,
        cancel: &Cancel,
        deadline: &Deadline,
        watch: &dyn Watch,
    ) -> std::result::Result<Parts, Failure> {
        let mut state = self.state();
        while state.streams.len() >= state.max_streams {
            state.check_open()?;
            state = self.wait(state, cancel, deadline)?;
        }
        state.check_open()?;
        let id = state.open(&self.tcp, head, body.is_empty())?;
        drop(state);
        let mut stream = Reader {
            connection: self,
            id,
            cancel,
            deadline,
            left: limit.saturating_add(64 * 1024),
            limit,
        };
        let mut result = self.exchange(&mut stream, head, body, watch);
        if let Err(failure) = &mut result {
            let mut state = self.state();
            // After silence nobody knows if the connection still works.
            state.draining |= failure.error == Error::Timeout;
            let failed = state
                .streams
                .get(&id)
                .and_then(|stream| stream.failed.as_ref());
            failure.untouched |= failed.is_some_and(|(_, untouched)| *untouched);
        }
        result
    }

    fn exchange(
        &self,
        stream: &mut Reader,
        head: &[(&str, &str)],
        body: &[u8],
        watch: &dyn Watch,
    ) -> std::result::Result<Parts, Failure> {
        stream.send_body(body)?;
        let mut state = self.state();
        let (status, headers) = loop {
            let stream_state = state.stream(stream.id)?;
            if let Some(head) = stream_state.head.take() {
                break head;
            }
            stream_state.check()?;
            state = self.wait(state, stream.cancel, stream.deadline)?;
        };
        drop(state);
        let bodiless = head.contains(&(":method", "HEAD")) || matches!(status, 204 | 304);
        let body = if bodiless {
            Vec::new()
        } else {
            let takes = watch.takes(status, &headers);
            if takes {
                stream.left = u64::MAX;
            }
            let start = stream.left;
            let limit = stream.limit;
            let body = http::body(&mut *stream, status, &headers, limit, takes, watch)?;
            // Read what a decoder left behind, to see that the answer is complete.
            let rest = io::copy(&mut (&mut *stream).take(1024), &mut io::sink())?;
            let length = http::header(&headers, "content-length").filter(|_| rest < 1024);
            if length.is_some_and(|length| length.parse() != Ok(start - stream.left)) {
                return Err(protocol("wrong content length").into());
            }
            body
        };
        Ok(Parts {
            status,
            headers,
            body,
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(
        &self,
        state: MutexGuard<'a, State>,
        cancel: &Cancel,
        deadline: &Deadline,
    ) -> Result<MutexGuard<'a, State>> {
        cancel.check()?;
        if deadline.left().is_zero() {
            return Err(Error::Timeout);
        }
        let waited = self.changed.wait_timeout(state, POLL);
        Ok(waited.unwrap_or_else(PoisonError::into_inner).0)
    }

    /// The reading thread. It ends when the connection breaks or nobody needs it.
    fn read_all(&self, idle_time: Duration) {
        let mut buffer = vec![0; 16 * 1024];
        // The first frames can arrive together with the end of the TLS handshake.
        let mut received = 0;
        let error = loop {
            let mut state = self.state();
            if let Err(error) = state.receive(&self.tcp, &buffer[..received]) {
                break error;
            }
            let quiet = state.streams.is_empty();
            if quiet && (state.draining || state.last_used.elapsed() >= idle_time) {
                break Error::Io("the connection was idle".into());
            }
            drop(state);
            self.changed.notify_all();
            // Peeking makes sure that a wait that times out cannot lose data.
            received = match self
                .tcp
                .peek(&mut [0])
                .and_then(|_| (&self.tcp).read(&mut buffer))
            {
                Ok(0) => break Error::Io("the server closed it".into()),
                Ok(received) => received,
                Err(error) => match error.kind() {
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => 0,
                    _ => break error.into(),
                },
            };
        };
        let mut state = self.state();
        if state.dead.is_none() {
            let mut goodbye = Vec::new();
            let code = u32::from(matches!(error, Error::Protocol(_)));
            let mut payload = 0u32.to_be_bytes().to_vec();
            payload.extend(code.to_be_bytes());
            put_frame(&mut goodbye, frame::GOAWAY, 0, 0, &payload);
            let _ = state.send(&self.tcp, &goodbye);
        }
        state.die(error);
        let _ = self.tcp.shutdown(Shutdown::Both);
        drop(state);
        self.changed.notify_all();
    }
}

/// The side of a request that reads the body. Dropping it ends the stream.
struct Reader<'a> {
    connection: &'a Connection,
    id: u32,
    cancel: &'a Cancel,
    deadline: &'a Deadline,
    /// Bytes that the server may still send, before decompression.
    left: u64,
    limit: u64,
}

impl Reader<'_> {
    fn send_body(&mut self, mut body: &[u8]) -> Result<()> {
        let tcp = &self.connection.tcp;
        let mut state = self.connection.state();
        while !body.is_empty() {
            let window = state.send_window.min(state.stream(self.id)?.send_window);
            let stream = state.stream(self.id)?;
            stream.check()?;
            if stream.ended {
                // The server answered without the rest, and that is allowed.
                return Ok(());
            }
            if window <= 0 {
                state = self.connection.wait(state, self.cancel, self.deadline)?;
                continue;
            }
            self.cancel.check()?;
            let size = body.len().min(window as usize).min(state.peer_frame);
            let (piece, rest) = body.split_at(size);
            body = rest;
            let stream = state.stream(self.id)?;
            stream.send_window -= size as i64;
            stream.heard = Instant::now();
            state.send_window -= size as i64;
            // Now the server has a reason to send window updates.
            state.idle_frames = 0;
            let flags = if body.is_empty() {
                frame::END_STREAM
            } else {
                0
            };
            let mut out = Vec::with_capacity(size + 9);
            put_frame(&mut out, frame::DATA, flags, self.id, piece);
            state.send(tcp, &out)?;
            // Give other requests a turn.
            drop(state);
            state = self.connection.state();
        }
        Ok(())
    }
}

impl Read for Reader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let mut state = self.connection.state();
        loop {
            let stream = state.stream(self.id)?;
            if !stream.data.is_empty() {
                break;
            }
            if stream.ended {
                return Ok(0);
            }
            stream.check()?;
            state = self.connection.wait(state, self.cancel, self.deadline)?;
        }
        let read = state.stream(self.id)?.data.read(buffer)?;
        state.consumed(&self.connection.tcp, self.id, read as i64)?;
        self.left = self
            .left
            .checked_sub(read as u64)
            .ok_or(Error::TooLarge(self.limit))?;
        Ok(read)
    }
}

impl Drop for Reader<'_> {
    fn drop(&mut self) {
        let tcp = &self.connection.tcp;
        let mut state = self.connection.state();
        if let Some(stream) = state.streams.remove(&self.id) {
            state.last_used = Instant::now();
            let _ = state.consumed(tcp, 0, stream.data.len() as i64);
            if !stream.ended && stream.failed.is_none() && state.dead.is_none() {
                let mut out = Vec::new();
                put_frame(&mut out, frame::RESET, 0, self.id, &CANCEL.to_be_bytes());
                let _ = state.send(tcp, &out);
            }
        }
        drop(state);
        self.connection.changed.notify_all();
    }
}

impl Stream {
    /// Whether it makes sense to wait for more.
    fn check(&self) -> Result<()> {
        if let Some((error, _)) = &self.failed {
            return Err(error.clone());
        }
        if self.ended && !self.answered {
            return Err(protocol("an answer without headers"));
        }
        if self.heard.elapsed() > SILENCE {
            return Err(Error::Timeout);
        }
        Ok(())
    }

    fn fail(&mut self, error: Error, untouched: bool) {
        // A complete answer stays valid, whatever happens later.
        if !self.ended {
            self.failed.get_or_insert((error, untouched));
        }
    }
}

impl State {
    fn stream(&mut self, id: u32) -> Result<&mut Stream> {
        self.streams
            .get_mut(&id)
            .ok_or_else(|| protocol("lost stream"))
    }

    fn check_open(&self) -> std::result::Result<(), Failure> {
        let error = match &self.dead {
            Some(error) => error.clone(),
            None if self.draining => Error::Io("the server closes the connection".into()),
            None => return Ok(()),
        };
        Err(Failure {
            error,
            untouched: true,
        })
    }

    fn open(
        &mut self,
        tcp: &TcpStream,
        head: &[(&str, &str)],
        end: bool,
    ) -> std::result::Result<u32, Failure> {
        let id = self.next;
        self.next += 2;
        // Numbers run out after a billion requests. The next one opens a new connection.
        self.draining |= self.next > 0x7fff_0000;
        let block = hpack::encode(head.iter().copied());
        let mut out = Vec::new();
        let mut pieces = block.chunks(self.peer_frame.min(FRAME)).peekable();
        let mut kind = frame::HEADERS;
        while let Some(piece) = pieces.next() {
            let mut flags = 0;
            if pieces.peek().is_none() {
                flags |= frame::END_HEADERS;
            }
            if kind == frame::HEADERS && end {
                flags |= frame::END_STREAM;
            }
            put_frame(&mut out, kind, flags, id, piece);
            kind = frame::CONTINUATION;
        }
        self.streams.insert(
            id,
            Stream {
                head: None,
                answered: false,
                data: VecDeque::new(),
                ended: false,
                failed: None,
                send_window: self.peer_window,
                receive_window: STREAM_WINDOW,
                unreported: 0,
                heard: Instant::now(),
            },
        );
        self.last_used = Instant::now();
        if let Err(error) = self.send(tcp, &out) {
            self.streams.remove(&id);
            return Err(error.into());
        }
        Ok(id)
    }

    /// Writes whole frames. A failure in the middle of a frame ends the connection.
    fn send(&mut self, tcp: &TcpStream, bytes: &[u8]) -> Result<()> {
        if let Some(error) = &self.dead {
            return Err(error.clone());
        }
        let result = self.write(tcp, bytes).map_err(Error::from);
        if let Err(error) = &result {
            self.die(error.clone());
        }
        result
    }

    fn write(&mut self, mut tcp: &TcpStream, bytes: &[u8]) -> io::Result<()> {
        let Some(tls) = &mut self.tls else {
            return tcp.write_all(bytes);
        };
        for piece in bytes.chunks(FRAME) {
            tls.writer().write_all(piece)?;
            while tls.wants_write() {
                tls.write_tls(&mut tcp)?;
            }
        }
        Ok(())
    }

    fn die(&mut self, error: Error) {
        for stream in self.streams.values_mut() {
            stream.fail(error.clone(), false);
        }
        self.dead.get_or_insert(error);
    }

    /// Handles bytes from the socket.
    fn receive(&mut self, tcp: &TcpStream, mut bytes: &[u8]) -> Result<()> {
        if let Some(error) = &self.dead {
            return Err(error.clone());
        }
        let result = (|| {
            loop {
                if let Some(tls) = &mut self.tls {
                    if !bytes.is_empty() && tls.read_tls(&mut bytes)? == 0 {
                        return Err(Error::Io("the server closed it".into()));
                    }
                    let state = tls.process_new_packets()?;
                    let start = self.input.len();
                    self.input
                        .resize(start + state.plaintext_bytes_to_read(), 0);
                    tls.reader().read_exact(&mut self.input[start..])?;
                } else {
                    self.input.extend(bytes);
                    bytes = &[];
                }
                self.frames(tcp)?;
                if bytes.is_empty() {
                    // TLS itself can have something to say, such as a new key.
                    return self.send(tcp, &[]);
                }
            }
        })();
        if let Err(error) = &result {
            // Tell the server why, then stop.
            if let Error::Protocol(_) = error {
                let mut out = Vec::new();
                put_frame(&mut out, frame::GOAWAY, 0, 0, &[0, 0, 0, 0, 0, 0, 0, 1]);
                let _ = self.send(tcp, &out);
            }
            self.die(error.clone());
        }
        result
    }

    fn frames(&mut self, tcp: &TcpStream) -> Result<()> {
        let mut input = std::mem::take(&mut self.input);
        let mut at = 0;
        while let Some(head) = input.get(at..at + 9) {
            let length = u32::from_be_bytes([0, head[0], head[1], head[2]]) as usize;
            if length > FRAME {
                return Err(protocol("too large frame"));
            }
            let (kind, flags) = (head[3], head[4]);
            let id = number(&head[5..9]) & 0x7fff_ffff;
            let Some(payload) = input.get(at + 9..at + 9 + length) else {
                break;
            };
            self.frame(tcp, kind, flags, id, payload)?;
            at += 9 + length;
        }
        input.drain(..at);
        if input.is_empty() {
            input = Vec::new();
        }
        self.input = input;
        Ok(())
    }

    fn frame(
        &mut self,
        tcp: &TcpStream,
        kind: u8,
        flags: u8,
        id: u32,
        payload: &[u8],
    ) -> Result<()> {
        if self.block.is_some() && kind != frame::CONTINUATION {
            return Err(protocol("interrupted headers"));
        }
        // Everything that brings no part of an answer is counted. Without this, a server
        // could keep the reader busy for free.
        self.idle_frames += 1;
        if self.idle_frames > MAX_IDLE_FRAMES {
            return Err(protocol("too many empty frames"));
        }
        match kind {
            frame::DATA => self.data(tcp, flags, id, payload),
            frame::HEADERS => {
                let mut block = unpad(flags, payload)?;
                if flags & frame::PRIORITY != 0 {
                    block = block.get(5..).ok_or_else(|| protocol("short frame"))?;
                }
                self.headers(tcp, id, flags, block.to_vec())
            }
            frame::CONTINUATION => {
                let (stream, first, mut block) = self
                    .block
                    .take()
                    .filter(|(stream, ..)| *stream == id)
                    .ok_or_else(|| protocol("unexpected headers"))?;
                block.extend(payload);
                self.headers(tcp, stream, first | (flags & frame::END_HEADERS), block)
            }
            frame::RESET => {
                let code = number(exactly(payload, 4)?);
                if id == 0 {
                    return Err(protocol("reset without stream"));
                }
                if let Some(stream) = self.streams.get_mut(&id) {
                    let error = protocol(&format!("the server gave up, code {code}"));
                    stream.fail(error, code == REFUSED);
                }
                Ok(())
            }
            frame::SETTINGS => self.settings(tcp, flags, id, payload),
            frame::PUSH => Err(protocol("push was not allowed")),
            frame::PING => {
                exactly(payload, 8)?;
                if id != 0 {
                    return Err(protocol("ping with stream"));
                }
                if flags & frame::ACK == 0 {
                    let mut out = Vec::new();
                    put_frame(&mut out, frame::PING, frame::ACK, 0, payload);
                    self.send(tcp, &out)?;
                }
                Ok(())
            }
            frame::GOAWAY => {
                let last = number(payload.get(..4).ok_or_else(|| protocol("short frame"))?);
                self.draining = true;
                for (id, stream) in &mut self.streams {
                    if *id > last & 0x7fff_ffff {
                        stream.fail(Error::Io("the server closes the connection".into()), true);
                    }
                }
                Ok(())
            }
            frame::WINDOW => {
                let more = i64::from(number(exactly(payload, 4)?) & 0x7fff_ffff);
                let window = if id == 0 {
                    &mut self.send_window
                } else if let Some(stream) = self.streams.get_mut(&id) {
                    &mut stream.send_window
                } else {
                    return Ok(());
                };
                *window += more;
                if more == 0 || *window > MAX_WINDOW {
                    return Err(protocol("bad window"));
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn data(&mut self, tcp: &TcpStream, flags: u8, id: u32, payload: &[u8]) -> Result<()> {
        if id == 0 || id & 1 == 0 || id >= self.next {
            return Err(protocol("data without request"));
        }
        let size = payload.len() as i64;
        self.receive_window -= size;
        if self.receive_window < 0 {
            return Err(protocol("more data than allowed"));
        }
        let data = unpad(flags, payload)?;
        let Some(stream) = self.streams.get_mut(&id) else {
            // We gave this stream up, but the server did not know yet.
            return self.consumed(tcp, 0, size);
        };
        stream.receive_window -= size;
        if stream.receive_window < 0 || stream.ended || !stream.answered {
            return Err(protocol("unexpected data"));
        }
        if !data.is_empty() {
            self.idle_frames = 0;
        }
        stream.heard = Instant::now();
        stream.data.extend(data);
        stream.ended = flags & frame::END_STREAM != 0;
        self.consumed(tcp, id, size - data.len() as i64)
    }

    /// Lets the server send more after a request has read its data. Id 0 is for data
    /// that no request wants.
    fn consumed(&mut self, tcp: &TcpStream, id: u32, size: i64) -> Result<()> {
        // An answer that arrived in full can still be read from a closed connection.
        if size == 0 || self.dead.is_some() {
            return Ok(());
        }
        let mut out = Vec::new();
        let mut report = |unreported: &mut i64, window: &mut i64, limit: i64, id| {
            *unreported += size;
            // Not for every small read.
            if *unreported >= limit / 4 {
                let more = *unreported as u32;
                put_frame(&mut out, frame::WINDOW, 0, id, &more.to_be_bytes());
                *window += *unreported;
                *unreported = 0;
            }
        };
        report(
            &mut self.unreported,
            &mut self.receive_window,
            CONNECTION_WINDOW,
            0,
        );
        if let Some(stream) = self.streams.get_mut(&id).filter(|stream| !stream.ended) {
            report(
                &mut stream.unreported,
                &mut stream.receive_window,
                STREAM_WINDOW,
                id,
            );
        }
        if out.is_empty() {
            return Ok(());
        }
        self.send(tcp, &out)
    }

    fn headers(&mut self, tcp: &TcpStream, id: u32, flags: u8, block: Vec<u8>) -> Result<()> {
        if id & 1 == 0 || id >= self.next {
            return Err(protocol("headers without request"));
        }
        if block.len() > MAX_BLOCK {
            return Err(protocol("too large headers"));
        }
        if flags & frame::END_HEADERS == 0 {
            self.block = Some((id, flags, block));
            return Ok(());
        }
        // Always unpack, because later blocks depend on it.
        let list = self
            .decoder
            .decode(&block)
            .map_err(|_| protocol("damaged headers"))?;
        let Some(stream) = self.streams.get_mut(&id) else {
            return Ok(());
        };
        if stream.failed.is_some() {
            return Ok(());
        }
        if stream.ended {
            return Err(protocol("headers after the end"));
        }
        stream.heard = Instant::now();
        let end = flags & frame::END_STREAM != 0;
        let result = if stream.answered {
            // Headers after the body have no use here.
            if end {
                Ok(None)
            } else {
                Err("trailers without end")
            }
        } else {
            match response_head(list) {
                // Only a hint. The real answer comes later.
                Ok((status, _)) if status < 200 && end => Err("no final answer"),
                Ok((status, _)) if status < 200 => Ok(None),
                other => other.map(Some),
            }
        };
        match result {
            Ok(head) => {
                if let Some(head) = head {
                    self.idle_frames = 0;
                    stream.head = Some(head);
                    stream.answered = true;
                }
                stream.ended = end;
                Ok(())
            }
            Err(why) => {
                // Only this answer is broken, the connection is fine.
                stream.fail(protocol(why), false);
                let mut out = Vec::new();
                put_frame(&mut out, frame::RESET, 0, id, &1u32.to_be_bytes());
                self.send(tcp, &out)
            }
        }
    }

    fn settings(&mut self, tcp: &TcpStream, flags: u8, id: u32, payload: &[u8]) -> Result<()> {
        if id != 0 || !payload.len().is_multiple_of(6) {
            return Err(protocol("bad settings"));
        }
        if flags & frame::ACK != 0 {
            return Ok(());
        }
        for setting in payload.as_chunks::<6>().0 {
            let value = number(&setting[2..]);
            match u16::from_be_bytes([setting[0], setting[1]]) {
                3 => self.max_streams = (value as usize).min(MAX_STREAMS),
                4 => {
                    let value = i64::from(value);
                    if value > MAX_WINDOW {
                        return Err(protocol("bad window"));
                    }
                    // The difference also counts for running requests.
                    for stream in self.streams.values_mut() {
                        stream.send_window += value - self.peer_window;
                    }
                    self.peer_window = value;
                }
                5 => {
                    if !(16_384..=16_777_215).contains(&value) {
                        return Err(protocol("bad frame size"));
                    }
                    self.peer_frame = (value as usize).min(FRAME);
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        put_frame(&mut out, frame::SETTINGS, frame::ACK, 0, &[]);
        self.send(tcp, &out)
    }
}

fn response_head(list: Headers) -> std::result::Result<(u16, Headers), &'static str> {
    let mut status = None;
    let mut headers = Headers::with_capacity(list.len());
    for (name, value) in list {
        if name == ":status" && status.is_none() && headers.is_empty() && value.len() == 3 {
            status = value.parse().ok();
        } else if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_graphic() && b != b':' && !b.is_ascii_uppercase())
            || value.contains(['\r', '\n', '\0'])
        {
            return Err("bad header");
        } else {
            headers.push((name, value.trim().to_owned()));
        }
    }
    let status = status.filter(|status| (100..1000).contains(status) && *status != 101);
    Ok((status.ok_or("no status")?, headers))
}

fn protocol(why: &str) -> Error {
    Error::Protocol(why.into())
}

fn number(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0, |number, byte| number << 8 | u32::from(*byte))
}

fn exactly(payload: &[u8], length: usize) -> Result<&[u8]> {
    if payload.len() != length {
        return Err(protocol("wrong frame size"));
    }
    Ok(payload)
}

fn unpad(flags: u8, payload: &[u8]) -> Result<&[u8]> {
    if flags & frame::PADDED == 0 {
        return Ok(payload);
    }
    payload
        .split_first()
        .and_then(|(padding, rest)| rest.get(..rest.len().checked_sub(*padding as usize)?))
        .ok_or_else(|| protocol("bad padding"))
}

fn put_frame(out: &mut Vec<u8>, kind: u8, flags: u8, id: u32, payload: &[u8]) {
    out.extend(&(payload.len() as u32).to_be_bytes()[1..]);
    out.extend([kind, flags]);
    out.extend(id.to_be_bytes());
    out.extend(payload);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// The other side of a connection, without TLS.
    struct Server {
        tcp: TcpStream,
        decoder: hpack::Decoder,
    }

    type Frame = (u8, u8, u32, Vec<u8>);

    impl Server {
        fn read(&mut self) -> Option<Frame> {
            let mut head = [0; 9];
            self.tcp.read_exact(&mut head).ok()?;
            let mut payload = vec![0; number(&head[..3]) as usize];
            self.tcp.read_exact(&mut payload).ok()?;
            Some((head[3], head[4], number(&head[5..]), payload))
        }

        fn write(&mut self, kind: u8, flags: u8, id: u32, payload: &[u8]) {
            let mut out = Vec::new();
            put_frame(&mut out, kind, flags, id, payload);
            let _ = self.tcp.write_all(&out);
        }

        /// The next request: its stream and path.
        fn accept(&mut self) -> (u32, String) {
            loop {
                let (kind, _, id, payload) = self.read().expect("a request");
                if kind == frame::HEADERS {
                    let headers = self.decoder.decode(&payload).unwrap();
                    return (id, http::header(&headers, ":path").unwrap().into());
                }
            }
        }

        fn head(&mut self, id: u32, flags: u8, headers: &[(&str, &str)]) {
            let block = hpack::encode(headers.iter().copied());
            self.write(frame::HEADERS, flags | frame::END_HEADERS, id, &block);
        }

        fn answer(&mut self, id: u32, body: &str) {
            self.head(id, 0, &[(":status", "200")]);
            self.write(frame::DATA, frame::END_STREAM, id, body.as_bytes());
        }
    }

    fn start(
        run: impl FnOnce(&mut Server) + Send + 'static,
    ) -> (Arc<Connection>, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let tcp = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let connection = Connection::start(tcp, None, Duration::from_secs(30)).unwrap();
        let (tcp, _) = listener.accept().unwrap();
        let thread = std::thread::spawn(move || {
            let mut server = Server {
                tcp,
                decoder: hpack::Decoder::new(),
            };
            let mut preface = [0; 24];
            server.tcp.read_exact(&mut preface).unwrap();
            assert_eq!(preface, PREFACE);
            assert_eq!(server.read().unwrap().0, frame::SETTINGS);
            server.write(frame::SETTINGS, 0, 0, &[]);
            run(&mut server);
            // Closing with unread data would destroy what the client did not read yet.
            let _ = server.tcp.shutdown(Shutdown::Write);
            while server.read().is_some() {}
        });
        (connection, thread)
    }

    fn send(
        connection: &Arc<Connection>,
        path: &str,
        body: &[u8],
    ) -> std::result::Result<Parts, Failure> {
        let head = [(":method", "GET"), (":path", path)];
        let deadline = Instant::now() + Duration::from_secs(5);
        connection.request(
            &head,
            body,
            8 << 20,
            &Cancel::new(),
            &Deadline::new(deadline),
            &http::tests::Nobody,
        )
    }

    /// What happens to one request if the server sends these frames after it.
    fn after(run: impl FnOnce(&mut Server, u32) + Send + 'static) -> Failure {
        let (connection, _thread) = start(move |server| {
            let (id, _) = server.accept();
            run(server, id);
            while server.read().is_some() {}
        });
        send(&connection, "/", b"").unwrap_err()
    }

    #[test]
    fn mixes_requests() {
        let (connection, thread) = start(|server| {
            let mut waiting = [server.accept(), server.accept()];
            waiting.sort_by(|a, b| b.1.cmp(&a.1));
            // The answers come in pieces and in turns.
            for (id, _) in &waiting {
                server.head(*id, 0, &[(":status", "103"), ("link", "x")]);
                server.head(*id, 0, &[(":status", "200"), ("x-a", "b")]);
            }
            for (id, path) in &waiting {
                // With three bytes of padding.
                let padded = [&[3], path.as_bytes(), &[0; 3]].concat();
                server.write(frame::DATA, frame::PADDED, *id, &padded);
            }
            server.write(frame::DATA, frame::END_STREAM, waiting[1].0, b"!");
            server.head(waiting[0].0, frame::END_STREAM, &[("x-trailer", "1")]);
            let (id, _) = server.accept();
            server.head(id, frame::END_STREAM, &[(":status", "404")]);
        });
        std::thread::scope(|scope| {
            let one = scope.spawn(|| send(&connection, "/1", b"").unwrap());
            let two = scope.spawn(|| send(&connection, "/2", b"").unwrap());
            let (one, two) = (one.join().unwrap(), two.join().unwrap());
            assert_eq!((one.status, &one.body[..]), (200, &b"/1!"[..]));
            assert_eq!(two.body, b"/2");
            assert_eq!(http::header(&one.headers, "x-a"), Some("b"));
        });
        let missing = send(&connection, "/3", b"").unwrap();
        assert_eq!((missing.status, missing.body.len()), (404, 0));
        thread.join().unwrap();
    }

    #[test]
    fn hands_on_long_bodies_in_pieces() {
        struct Count(std::cell::Cell<usize>);
        impl Watch for Count {
            fn takes(&self, _: u16, _: &Headers) -> bool {
                true
            }
            fn piece(&self, piece: &[u8]) -> io::Result<()> {
                self.0.set(self.0.get() + piece.len());
                Ok(())
            }
            fn show(&self, _: u16, _: &Headers, _: &[u8]) {}
        }
        let (connection, _thread) = start(|server| {
            let (id, _) = server.accept();
            server.head(id, 0, &[(":status", "200")]);
            for _ in 0..50 {
                server.write(frame::DATA, 0, id, &[7; 16_000]);
            }
            server.write(frame::DATA, frame::END_STREAM, id, &[]);
        });
        let count = Count(Default::default());
        // Neither the limit nor the deadline is for bodies that are taken.
        let deadline = Deadline::new(Instant::now() + Duration::from_secs(5));
        let head = [(":method", "GET"), (":path", "/")];
        let cancel = Cancel::new();
        let parts = connection.request(&head, b"", 1000, &cancel, &deadline, &count);
        assert!(parts.unwrap().body.is_empty());
        assert_eq!(count.0.get(), 800_000);
    }

    #[test]
    fn respects_windows() {
        let size = 5 << 20;
        let (connection, thread) = start(move |server| {
            // Small windows for the upload. The connection starts with 65535 bytes.
            server.write(frame::SETTINGS, 0, 0, &[0, 4, 0, 0, 0, 10]);
            let (id, _) = server.accept();
            let mut body = Vec::new();
            loop {
                let (kind, flags, _, payload) = server.read().unwrap();
                if kind != frame::DATA {
                    continue;
                }
                // The first piece can be older than our settings.
                body.extend(payload);
                if flags & frame::END_STREAM != 0 {
                    break;
                }
                server.write(frame::WINDOW, 0, id, &100_000u32.to_be_bytes());
                server.write(frame::WINDOW, 0, 0, &100_000u32.to_be_bytes());
            }
            assert_eq!(body, vec![7; 200_000]);
            // The download is larger than both windows of the client.
            server.head(
                id,
                0,
                &[(":status", "200"), ("content-length", &size.to_string())],
            );
            let (mut stream, mut all) = (STREAM_WINDOW, CONNECTION_WINDOW);
            let mut left = size as i64;
            while left > 0 {
                let piece = left.min(FRAME as i64).min(stream).min(all);
                if piece == 0 {
                    let (kind, _, to, payload) = server.read().unwrap();
                    if kind == frame::WINDOW {
                        let more = i64::from(number(&payload));
                        *if to == 0 { &mut all } else { &mut stream } += more;
                    }
                    continue;
                }
                (left, stream, all) = (left - piece, stream - piece, all - piece);
                let flags = if left == 0 { frame::END_STREAM } else { 0 };
                server.write(frame::DATA, flags, id, &vec![1; piece as usize]);
            }
        });
        let parts = send(&connection, "/", &[7; 200_000]).unwrap();
        assert_eq!(parts.body.len(), size);
        thread.join().unwrap();
    }

    #[test]
    fn stops_one_request_only() {
        let (connection, thread) = start(|server| {
            let (first, _) = server.accept();
            server.head(first, 0, &[(":status", "200")]);
            loop {
                let (kind, _, id, payload) = server.read().unwrap();
                if kind == frame::RESET {
                    assert_eq!((id, number(&payload)), (first, CANCEL));
                    break;
                }
            }
            // Data that was already on its way.
            server.write(frame::DATA, 0, first, b"late");
            let (second, _) = server.accept();
            server.answer(second, "ok");
        });
        let cancel = Cancel::new();
        std::thread::scope(|scope| {
            let running = scope.spawn(|| {
                let deadline = Instant::now() + Duration::from_secs(5);
                connection.request(
                    &[(":path", "/")],
                    b"",
                    100,
                    &cancel,
                    &Deadline::new(deadline),
                    &http::tests::Nobody,
                )
            });
            std::thread::sleep(Duration::from_millis(100));
            cancel.cancel();
            let failure = running.join().unwrap().unwrap_err();
            assert_eq!(failure.error, Error::Cancelled);
        });
        assert_eq!(send(&connection, "/", b"").unwrap().body, b"ok");
        thread.join().unwrap();
    }

    #[test]
    fn tells_which_requests_can_be_repeated() {
        let refused = after(|server, id| {
            server.write(frame::RESET, 0, id, &REFUSED.to_be_bytes());
        });
        assert!(refused.untouched);
        let goodbye = after(|server, _| server.write(frame::GOAWAY, 0, 0, &[0; 8]));
        assert!(goodbye.untouched);
        let reset = after(|server, id| server.write(frame::RESET, 0, id, &[0, 0, 0, 2]));
        assert!(!reset.untouched);
        let closed = after(|server, _| server.tcp.shutdown(Shutdown::Both).unwrap());
        assert!(!closed.untouched);
    }

    #[test]
    fn survives_hostile_servers() {
        type Attack = fn(&mut Server, u32);
        let attacks: &[(&str, Attack)] = &[
            ("large frame", |s, _| s.write(9, 0, 0, &vec![0; FRAME + 1])),
            ("push", |s, id| s.write(frame::PUSH, 0, id, &[0; 8])),
            ("bad padding", |s, id| {
                s.head(id, 0, &[(":status", "200")]);
                s.write(frame::DATA, frame::PADDED, id, &[9, 1]);
            }),
            ("data before headers", |s, id| {
                s.write(frame::DATA, 0, id, b"x")
            }),
            ("data for the future", |s, id| {
                s.write(frame::DATA, 0, id + 2, b"x")
            }),
            ("damaged headers", |s, id| {
                s.write(frame::HEADERS, frame::END_HEADERS, id, &[0x80]);
            }),
            ("no status", |s, id| s.head(id, 0, &[("a", "b")])),
            ("line break", |s, id| {
                s.head(id, 0, &[(":status", "200"), ("a", "b\r\nc: d")]);
            }),
            ("interrupted headers", |s, id| {
                s.write(frame::HEADERS, 0, id, &[]);
                s.write(frame::PING, 0, 0, &[0; 8]);
            }),
            ("endless headers", |s, id| {
                s.write(frame::HEADERS, 0, id, &[]);
                for _ in 0..2000 {
                    s.write(frame::CONTINUATION, 0, id, &[]);
                }
            }),
            ("ping flood", |s, _| {
                for _ in 0..2000 {
                    s.write(frame::PING, 0, 0, &[0; 8]);
                }
            }),
            ("window overflow", |s, _| {
                s.write(frame::WINDOW, 0, 0, &0x7fff_ffffu32.to_be_bytes());
            }),
            ("bad settings", |s, _| {
                s.write(frame::SETTINGS, 0, 0, &[0; 5])
            }),
            ("wrong length", |s, id| {
                s.head(id, 0, &[(":status", "200"), ("content-length", "5")]);
                s.write(frame::DATA, frame::END_STREAM, id, b"abc");
            }),
            ("too much data", |s, id| {
                s.head(id, 0, &[(":status", "200"), ("content-encoding", "gzip")]);
                for _ in 0..600 {
                    s.write(frame::DATA, 0, id, &[0; FRAME]);
                }
            }),
        ];
        for (name, attack) in attacks {
            let failure = after(*attack);
            let expected = matches!(failure.error, Error::Protocol(_));
            assert!(expected, "{name}: {:?}", failure.error);
        }
    }
}
