//! Connections: DNS, TCP and TLS, each with a time limit.

use crate::error::{Error, Result};
use crate::request::Cancel;
use rustls::client::Resumption;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned, pki_types::ServerName};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};
use url::{Host, Url};

/// How long to try one address of a host if there is another one.
const ADDRESS_TIMEOUT: Duration = Duration::from_secs(4);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// A server that sends nothing for this long is given up.
pub(crate) const SILENCE: Duration = Duration::from_secs(20);
/// How often a waiting thread looks whether it was cancelled.
pub(crate) const POLL: Duration = Duration::from_millis(50);

/// A socket that respects the deadline of the running request, also when the
/// server sends one byte at a time, and that stops when the request is cancelled.
pub(crate) struct Wire {
    pub tcp: TcpStream,
    pub deadline: Instant,
    pub cancel: Cancel,
}

impl Wire {
    /// The time that may still pass before the request fails.
    fn patience(&self) -> io::Result<Duration> {
        self.cancel.check()?;
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        // Windows rounds down to milliseconds, and zero would mean "forever".
        Ok(left.clamp(Duration::from_millis(1), SILENCE))
    }
}

impl Read for Wire {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        // On Windows nothing wakes a thread that waits for a socket, so it waits in small
        // steps. Peeking makes sure that a step that times out cannot lose data.
        let start = Instant::now();
        loop {
            let left = self.patience()?;
            self.tcp.set_read_timeout(Some(left.min(POLL)))?;
            match self.tcp.peek(&mut [0]) {
                Ok(_) => return self.tcp.read(buffer),
                Err(error) if is_timeout(&error) && start.elapsed() < SILENCE => {}
                Err(error) => return Err(error),
            }
        }
    }
}

impl Write for Wire {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.tcp.set_write_timeout(Some(self.patience()?))?;
        // Small pieces, so that a large upload can be stopped.
        self.tcp.write(&buffer[..buffer.len().min(64 * 1024)])
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn is_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    )
}

pub(crate) enum Stream {
    Plain(Wire),
    Tls(Box<StreamOwned<ClientConnection, Wire>>),
}

impl Stream {
    pub fn wire(&mut self) -> &mut Wire {
        match self {
            Self::Plain(wire) => wire,
            Self::Tls(tls) => &mut tls.sock,
        }
    }

    /// Whether the server chose HTTP/2 during the TLS handshake.
    pub fn is_h2(&self) -> bool {
        matches!(self, Self::Tls(tls) if tls.conn.alpn_protocol() == Some(b"h2"))
    }

    pub fn into_parts(self) -> (TcpStream, Option<ClientConnection>) {
        match self {
            Self::Plain(wire) => (wire.tcp, None),
            Self::Tls(tls) => {
                let (connection, wire) = tls.into_parts();
                (wire.tcp, Some(connection))
            }
        }
    }

    /// False if the server closed the connection, or sent something nobody asked for.
    /// Such bytes could be taken for the answer to the next request.
    pub fn is_quiet(&mut self) -> bool {
        if let Self::Tls(tls) = self {
            let clean = tls
                .conn
                .process_new_packets()
                .is_ok_and(|state| state.plaintext_bytes_to_read() == 0);
            if !clean {
                return false;
            }
        }
        let tcp = &self.wire().tcp;
        let quiet = tcp.set_nonblocking(true).is_ok()
            && tcp
                .peek(&mut [0])
                .is_err_and(|error| error.kind() == io::ErrorKind::WouldBlock);
        quiet && tcp.set_nonblocking(false).is_ok()
    }
}

impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(wire) => wire.read(buffer),
            Self::Tls(tls) => tls.read(buffer),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(wire) => wire.write(buffer),
            Self::Tls(tls) => tls.write(buffer),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(wire) => wire.flush(),
            Self::Tls(tls) => tls.flush(),
        }
    }
}

/// Opens a connection for `url`, and proves who the server is if it is https.
pub(crate) fn open(
    url: &Url,
    config: impl FnOnce() -> Arc<ClientConfig>,
    cancel: &Cancel,
    deadline: Instant,
) -> Result<Stream> {
    let wire = Wire {
        tcp: connect(url, cancel, deadline)?,
        deadline,
        cancel: cancel.clone(),
    };
    if url.scheme() != "https" {
        return Ok(Stream::Plain(wire));
    }
    // IPv6 hosts are written in brackets in addresses, but not in certificates.
    let host = url.host_str().unwrap_or("").trim_matches(['[', ']']);
    let name = ServerName::try_from(host.to_owned())
        .map_err(|_| Error::Address("the host name is not valid"))?;
    let connection = ClientConnection::new(config(), name)?;
    let mut tls = StreamOwned::new(connection, wire);
    while tls.conn.is_handshaking() {
        let (read, written) = tls.conn.complete_io(&mut tls.sock)?;
        if read == 0 && written == 0 {
            return Err(Error::Tls("the server closed the connection".into()));
        }
    }
    Ok(Stream::Tls(Box::new(tls)))
}

/// Windows cannot interrupt a DNS lookup or a connection attempt. They run on a small
/// thread of their own, so that a cancelled request returns at once.
fn connect(url: &Url, cancel: &Cancel, deadline: Instant) -> Result<TcpStream> {
    let port = url.port_or_known_default().unwrap_or(443);
    let host = match url.host() {
        Some(Host::Ipv4(ip)) => Target::Address((ip, port).into()),
        Some(Host::Ipv6(ip)) => Target::Address((ip, port).into()),
        Some(Host::Domain(name)) => Target::Name(name.to_owned(), port),
        None => return Err(Error::Address("it has no host")),
    };
    let deadline = deadline.min(Instant::now() + CONNECT_TIMEOUT);
    let (sender, receiver) = mpsc::sync_channel(1);
    let stop = cancel.clone();
    std::thread::Builder::new()
        .name("fang-connect".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let _ = sender.send(try_all(host, &stop, deadline));
        })?;
    loop {
        cancel.check()?;
        match receiver.recv_timeout(POLL) {
            Ok(result) => {
                let tcp = result?;
                tcp.set_nodelay(true)?;
                return Ok(tcp);
            }
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
            Err(mpsc::RecvTimeoutError::Timeout) => return Err(Error::Timeout),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(Error::Connect("the connection thread stopped".into()));
            }
        }
    }
}

enum Target {
    Address(SocketAddr),
    Name(String, u16),
}

fn try_all(target: Target, cancel: &Cancel, deadline: Instant) -> Result<TcpStream> {
    let addresses: Vec<_> = match target {
        Target::Address(address) => vec![address],
        Target::Name(name, port) => match (name.as_str(), port).to_socket_addrs() {
            Ok(found) => found.take(16).collect(),
            Err(_) => return Err(Error::Dns(name)),
        },
    };
    let mut last = Error::Connect("the host has no address".into());
    for (at, address) in addresses.iter().enumerate() {
        cancel.check()?;
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Error::Timeout);
        }
        let patience = if at + 1 < addresses.len() {
            left.min(ADDRESS_TIMEOUT)
        } else {
            left
        };
        match TcpStream::connect_timeout(address, patience) {
            Ok(stream) => return Ok(stream),
            Err(error) if error.kind() == io::ErrorKind::TimedOut => last = Error::Timeout,
            Err(error) => last = Error::Connect(error.to_string()),
        }
    }
    Err(last)
}

/// TLS settings with their own memory of earlier sessions. Servers can recognise a
/// returning session, so each top-level site gets separate settings.
pub(crate) fn tls_config() -> Arc<ClientConfig> {
    static BASE: OnceLock<ClientConfig> = OnceLock::new();
    let mut config = BASE
        .get_or_init(|| {
            let roots = RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            };
            ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .expect("the provider supports the default TLS versions")
            .with_root_certificates(roots)
            .with_no_client_auth()
        })
        .clone();
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    config.resumption = Resumption::in_memory_sessions(16);
    Arc::new(config)
}
