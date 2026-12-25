//! Connections: DNS, TCP and TLS, each with a time limit.

use crate::certificate::Certificate;
use crate::error::{Error, ProxyProblem, Result};
use crate::proxy::ProxyKind;
use crate::request::Cancel;
use crate::resolver::{Question, Wants};
use crate::route::Route;
use crate::site::Site;
use rustls::client::Resumption;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned, pki_types::ServerName};
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};
use url::{Host, Url};

/// After this time without a connection, another attempt starts next to the first. One
/// lost packet would otherwise cost whole seconds.
const NEXT_ATTEMPT: Duration = Duration::from_millis(250);
/// When everything was tried, more attempts follow at this distance. They notice sooner
/// than the first ones when a broken line works again.
const LATE_ATTEMPT: Duration = Duration::from_secs(1);
const LATE_ATTEMPTS: usize = 10;
/// Different addresses that are tried.
const MAX_ADDRESSES: usize = 4;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// A server that sends nothing for this long is given up.
pub(crate) const SILENCE: Duration = Duration::from_secs(20);
/// How often a waiting thread looks whether it was cancelled.
pub(crate) const POLL: Duration = Duration::from_millis(50);

/// When a request fails. A body that is taken in pieces has no such end, because a large file
/// can take hours. A silent server is given up in any case.
#[derive(Clone, Debug)]
pub(crate) struct Deadline {
    pub at: Instant,
    lifted: Arc<AtomicBool>,
}

impl Deadline {
    pub fn new(at: Instant) -> Self {
        Self {
            at,
            lifted: Arc::default(),
        }
    }

    pub fn lift(&self) {
        self.lifted.store(true, Ordering::Relaxed);
    }

    pub fn left(&self) -> Duration {
        if self.lifted.load(Ordering::Relaxed) {
            return Duration::MAX;
        }
        self.at.saturating_duration_since(Instant::now())
    }
}

/// A socket that respects the deadline of the running request, also when the
/// server sends one byte at a time, and that stops when the request is cancelled.
pub(crate) struct Wire {
    pub tcp: TcpStream,
    pub deadline: Deadline,
    pub cancel: Cancel,
    /// The other end is a proxy that reads every request.
    pub forward: Option<Forward>,
}

/// What a proxy needs to know with every request that is not encrypted.
#[derive(Clone)]
pub(crate) struct Forward {
    pub authorization: Option<String>,
}

/// How to reach a server, and for whom.
pub(crate) struct Way<'a> {
    pub route: &'a Arc<Route>,
    pub top: &'a Site,
    pub wants: Wants,
    pub cancel: &'a Cancel,
    pub deadline: Instant,
}

impl Wire {
    /// The time that may still pass before the request fails.
    fn patience(&self) -> io::Result<Duration> {
        self.cancel.check()?;
        let left = self.deadline.left();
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

    /// The certificate that proved who the server is.
    pub fn certificate(&self) -> Option<Certificate> {
        match self {
            Self::Plain(_) => None,
            Self::Tls(tls) => Certificate::read(tls.conn.peer_certificates()?.first()?),
        }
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
    way: &Way,
) -> Result<Stream> {
    let secure = url.scheme() == "https";
    let proxy = way.route.proxy(url)?;
    let mut wire = Wire {
        tcp: match proxy {
            None => connect(url.host(), url.port_or_known_default().unwrap_or(443), way)?,
            Some(server) => {
                let host = match server.host.parse() {
                    Ok(IpAddr::V4(ip)) => Host::Ipv4(ip),
                    Ok(IpAddr::V6(ip)) => Host::Ipv6(ip),
                    Err(_) => Host::Domain(server.host.as_str()),
                };
                let way = Way {
                    wants: Wants::Proxy,
                    ..*way
                };
                connect(Some(host), server.port, &way).map_err(|error| match error {
                    Error::Connect(why) => Error::Proxy(ProxyProblem::Unreachable(why)),
                    Error::Timeout if !way.cancel.is_cancelled() => {
                        Error::Proxy(ProxyProblem::Unreachable("no answer".into()))
                    }
                    error => error,
                })?
            }
        },
        deadline: Deadline::new(way.deadline),
        cancel: way.cancel.clone(),
        forward: None,
    };
    if let Some(server) = proxy {
        if secure || server.kind == ProxyKind::Socks {
            server.pass_on(&mut wire, url)?;
        } else {
            wire.forward = Some(Forward {
                authorization: server.authorization(),
            });
        }
    }
    if !secure {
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
fn connect(host: Option<Host<&str>>, port: u16, way: &Way) -> Result<TcpStream> {
    let host = match host {
        Some(Host::Ipv4(ip)) => Target::Address((ip, port).into()),
        Some(Host::Ipv6(ip)) => Target::Address((ip, port).into()),
        Some(Host::Domain(name)) => Target::Name(name.to_owned(), port),
        None => return Err(Error::Address("it has no host")),
    };
    let (cancel, wants) = (way.cancel, way.wants);
    let deadline = way.deadline.min(Instant::now() + CONNECT_TIMEOUT);
    let (sender, receiver) = mpsc::sync_channel(1);
    let (route, top, stop) = (way.route.clone(), way.top.clone(), cancel.clone());
    std::thread::Builder::new()
        .name("fang-connect".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let way = Way {
                route: &route,
                top: &top,
                wants,
                cancel: &stop,
                deadline,
            };
            let _ = sender.send(try_all(host, &way));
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

fn try_all(target: Target, way: &Way) -> Result<TcpStream> {
    let addresses: Vec<_> = match target {
        Target::Address(address) => vec![address],
        Target::Name(name, port) => {
            let found = way.route.addresses(&Question {
                name: &name,
                top: way.top,
                wants: way.wants,
                cancel: way.cancel,
                deadline: way.deadline,
            })?;
            found.into_iter().map(|ip| (ip, port).into()).collect()
        }
    };
    race(&attempts(&addresses), way.cancel, way.deadline)
}

/// The order of the attempts: IPv6 and IPv4 take turns, because one of them can be broken.
/// The first two addresses are tried twice, because a packet can get lost.
fn attempts(addresses: &[SocketAddr]) -> Vec<SocketAddr> {
    let first_kind = addresses.first().is_some_and(SocketAddr::is_ipv6);
    let (same, other): (Vec<_>, Vec<_>) = addresses
        .iter()
        .copied()
        .partition(|address| address.is_ipv6() == first_kind);
    let mut order = Vec::new();
    for at in 0..addresses.len() {
        order.extend(same.get(at));
        order.extend(other.get(at));
    }
    order.truncate(MAX_ADDRESSES);
    order.extend_from_within(..order.len().min(2));
    order
}

/// Starts one attempt after the other and takes the first connection.
fn race(attempts: &[SocketAddr], cancel: &Cancel, deadline: Instant) -> Result<TcpStream> {
    let (sender, results) = mpsc::channel();
    let mut started = 0;
    let mut running = 0;
    let mut last = Error::Connect("the host has no address".into());
    loop {
        cancel.check()?;
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Error::Timeout);
        }
        // A server that refuses is not asked again and again.
        let late = running > 0 && started < attempts.len() + LATE_ATTEMPTS;
        if let Some(address) = attempts.iter().cycle().nth(started).copied()
            && (started < attempts.len() || late)
        {
            let sender = sender.clone();
            // Late winners are closed when nobody takes them from the channel.
            std::thread::Builder::new()
                .name("fang-connect".into())
                .stack_size(128 * 1024)
                .spawn(move || {
                    let _ = sender.send(TcpStream::connect_timeout(&address, left));
                })?;
            started += 1;
            running += 1;
        } else if running == 0 {
            return Err(last);
        }
        let patience = match started {
            count if count < attempts.len() => NEXT_ATTEMPT,
            count if count < attempts.len() + LATE_ATTEMPTS => LATE_ATTEMPT,
            _ => left,
        };
        match results.recv_timeout(patience.min(left)) {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(error)) => {
                running -= 1;
                last = match error.kind() {
                    io::ErrorKind::TimedOut => Error::Timeout,
                    _ => Error::Connect(error.to_string()),
                };
            }
            Err(_) => {}
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn mixes_address_kinds() {
        let list = |text: &[&str]| -> Vec<SocketAddr> {
            text.iter().map(|text| text.parse().unwrap()).collect()
        };
        let found = attempts(&list(&["[::1]:1", "[::2]:1", "[::3]:1", "1.1.1.1:1"]));
        let want = [
            "[::1]:1",
            "1.1.1.1:1",
            "[::2]:1",
            "[::3]:1",
            "[::1]:1",
            "1.1.1.1:1",
        ];
        assert_eq!(found, list(&want));
        assert_eq!(attempts(&list(&["1.1.1.1:1"])).len(), 2);
        assert!(attempts(&[]).is_empty());
    }

    #[test]
    fn gives_up_when_nobody_wants_to_talk() {
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr();
        let deadline = Instant::now() + Duration::from_secs(15);
        let result = race(&attempts(&[closed.unwrap()]), &Cancel::new(), deadline);
        assert!(matches!(result, Err(Error::Connect(_))));
        assert!(Instant::now() + Duration::from_secs(5) < deadline);
        assert!(race(&[], &Cancel::new(), deadline).is_err());
    }

    #[test]
    fn does_not_wait_for_a_silent_address() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        // Reserved for documentation, so nobody answers there.
        let silent = "192.0.2.1:9".parse().unwrap();
        let start = Instant::now();
        let order = [silent, server.local_addr().unwrap()];
        let deadline = start + Duration::from_secs(10);
        let stream = race(&order, &Cancel::new(), deadline).unwrap();
        assert_eq!(stream.peer_addr().unwrap(), server.local_addr().unwrap());
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
