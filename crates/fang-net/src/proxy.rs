//! Proxies: which one a connection uses, and how it is asked to pass the connection on.
//!
//! The proxy always gets the name of the server and looks it up itself. Nobody else learns it.

use crate::error::{Error, ProxyProblem, Result};
use std::fmt;
use std::io::{Read, Write};
use std::net::IpAddr;
use url::{Host, Url};

const MAX_HEAD: usize = 16 * 1024;
/// SOCKS has one byte for the length of names, user names and passwords.
const MAX_LOGIN: usize = 255;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Proxy {
    /// Straight to the servers.
    #[default]
    Off,
    Servers {
        /// For `http` addresses.
        http: Option<ProxyServer>,
        /// For `https` addresses.
        https: Option<ProxyServer>,
        exceptions: Exceptions,
    },
    /// Somebody wants a proxy, but this one cannot be used. Nothing is loaded without it.
    Unusable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyKind {
    Http,
    Socks,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ProxyServer {
    pub kind: ProxyKind,
    /// Without brackets, also for IPv6.
    pub host: String,
    pub port: u16,
    /// Name and password.
    pub login: Option<(String, String)>,
}

/// Without the password, which must not end up in a log.
impl fmt::Debug for ProxyServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} {}:{}", self.kind, self.host, self.port)
    }
}

impl ProxyServer {
    /// Reads `host:port`, also with `http://` or `socks5://` in front. `None` if that is no
    /// proxy that can be used.
    pub fn parse(text: &str, kind: ProxyKind) -> Option<Self> {
        let text = text.trim();
        let (kind, rest) = match text.split_once("://") {
            None => (kind, text),
            Some((scheme, rest)) => match scheme.to_ascii_lowercase().as_str() {
                "http" => (ProxyKind::Http, rest),
                "socks" | "socks5" | "socks5h" => (ProxyKind::Socks, rest),
                _ => return None,
            },
        };
        // The parser for addresses knows all ways to write a host.
        let rest = rest.trim_end_matches('/');
        let url = Url::parse(&format!("http://{rest}")).ok()?;
        let plain = url.username().is_empty() && url.password().is_none() && url.path() == "/";
        if !plain || url.query().is_some() || url.fragment().is_some() {
            return None;
        }
        let host = url.host_str()?.trim_matches(['[', ']']).to_owned();
        let port = url.port().unwrap_or(match kind {
            ProxyKind::Socks if !rest.ends_with(":80") => 1080,
            _ => 80,
        });
        (port != 0 && host.len() <= MAX_LOGIN).then_some(Self {
            kind,
            host,
            port,
            login: None,
        })
    }

    /// The value of `Proxy-Authorization`.
    pub(crate) fn authorization(&self) -> Option<String> {
        let (name, password) = self.login.as_ref()?;
        Some(format!("Basic {}", base64(format!("{name}:{password}"))))
    }

    /// Asks the proxy on `stream` for a connection to the server in `url`.
    pub(crate) fn pass_on(&self, stream: &mut (impl Read + Write), url: &Url) -> Result<()> {
        let port = url.port_or_known_default().unwrap_or(443);
        match self.kind {
            ProxyKind::Http => self.connect(stream, url.host_str().unwrap_or(""), port),
            ProxyKind::Socks => self.socks(stream, url.host(), port),
        }
    }

    fn connect(&self, stream: &mut (impl Read + Write), host: &str, port: u16) -> Result<()> {
        let mut head = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n");
        if let Some(login) = self.authorization() {
            head += &format!("Proxy-Authorization: {login}\r\n");
        }
        head += "\r\n";
        stream.write_all(head.as_bytes())?;
        // One byte at a time, because what follows belongs to the server.
        let mut answer = Vec::new();
        while !answer.ends_with(b"\r\n\r\n") && !answer.ends_with(b"\n\n") {
            if answer.len() == MAX_HEAD {
                return Err(broken());
            }
            let mut byte = [0];
            read(stream, &mut byte)?;
            answer.push(byte[0]);
        }
        let status = answer
            .strip_prefix(b"HTTP/1.")
            .and_then(|rest| std::str::from_utf8(rest.get(2..5)?).ok())
            .and_then(|status| status.parse::<u16>().ok());
        // Whatever page the proxy sends along is not shown. It would look like the server's.
        match status {
            Some(200..=299) => Ok(()),
            Some(407) => Err(Error::Proxy(ProxyProblem::Login)),
            Some(status) => Err(refused(format!("HTTP {status}"))),
            None => Err(broken()),
        }
    }

    /// SOCKS version 5 (RFC 1928), with name and password if there are any (RFC 1929).
    fn socks(
        &self,
        stream: &mut (impl Read + Write),
        host: Option<Host<&str>>,
        port: u16,
    ) -> Result<()> {
        let hello: &[u8] = match self.login {
            Some(_) => &[5, 2, 0, 2],
            None => &[5, 1, 0],
        };
        stream.write_all(hello)?;
        let mut answer = [0; 2];
        read(stream, &mut answer)?;
        match (answer, &self.login) {
            ([5, 0], _) => {}
            ([5, 2], Some((name, password))) => {
                let mut login = vec![1];
                for text in [name, password] {
                    login.push(length(text)?);
                    login.extend(text.bytes());
                }
                stream.write_all(&login)?;
                read(stream, &mut answer)?;
                if answer[1] != 0 {
                    return Err(Error::Proxy(ProxyProblem::Login));
                }
            }
            ([5, _], _) => return Err(Error::Proxy(ProxyProblem::Login)),
            _ => return Err(broken()),
        }
        let mut ask = vec![5, 1, 0];
        match host {
            Some(Host::Ipv4(ip)) => {
                ask.push(1);
                ask.extend(ip.octets());
            }
            Some(Host::Ipv6(ip)) => {
                ask.push(4);
                ask.extend(ip.octets());
            }
            Some(Host::Domain(name)) => {
                ask.extend([3, length(name)?]);
                ask.extend(name.bytes());
            }
            None => return Err(Error::Address("it has no host")),
        }
        ask.extend(port.to_be_bytes());
        stream.write_all(&ask)?;
        let mut head = [0; 4];
        read(stream, &mut head)?;
        if head[0] != 5 {
            return Err(broken());
        }
        match head[1] {
            0 => {}
            2 => return Err(refused("the rules of the proxy forbid it".into())),
            3 | 4 => return Err(refused("the server cannot be reached".into())),
            5 => return Err(refused("the server did not accept a connection".into())),
            code => return Err(refused(format!("SOCKS {code}"))),
        }
        // The address that the proxy uses. Nobody needs it.
        let rest = match head[3] {
            1 => 4,
            4 => 16,
            3 => {
                let mut length = [0];
                read(stream, &mut length)?;
                length[0].into()
            }
            _ => return Err(broken()),
        };
        read(stream, &mut [0; 257][..rest + 2])
    }
}

/// A proxy that closes the connection is not a server that does.
fn read(stream: &mut impl Read, buffer: &mut [u8]) -> Result<()> {
    stream
        .read_exact(buffer)
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::UnexpectedEof => broken(),
            _ => error.into(),
        })
}

fn broken() -> Error {
    refused("it sent a broken answer".into())
}

fn refused(why: String) -> Error {
    Error::Proxy(ProxyProblem::Refused(why))
}

fn length(text: &str) -> Result<u8> {
    u8::try_from(text.len()).map_err(|_| refused("a name is too long".into()))
}

pub(crate) fn base64(bytes: impl AsRef<[u8]>) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for part in bytes.as_ref().chunks(3) {
        let bits = part
            .iter()
            .fold(0, |bits, byte| bits << 8 | u32::from(*byte));
        let bits = bits << (8 * (3 - part.len()));
        for at in 0..4 {
            text.push(match at <= part.len() {
                true => LETTERS[(bits >> (18 - 6 * at)) as usize & 63].into(),
                false => '=',
            });
        }
    }
    text
}

impl Proxy {
    /// Reads the form that Windows uses: `host:port`, or `http=host:port;https=host:port`.
    pub fn parse(servers: &str, exceptions: &str) -> Self {
        let exceptions = Exceptions::parse(exceptions);
        let (mut http, mut https, mut socks) = (None, None, None);
        for part in servers.split([';', ' ']).filter(|part| !part.is_empty()) {
            let (scheme, server) = match part.split_once('=') {
                Some((scheme, server)) => (scheme.to_ascii_lowercase(), server),
                None => (String::new(), part),
            };
            let kind = match scheme.as_str() {
                "socks" => ProxyKind::Socks,
                "" | "http" | "https" => ProxyKind::Http,
                // For FTP and others that Fang does not speak.
                _ => continue,
            };
            let Some(server) = ProxyServer::parse(server, kind) else {
                return Self::Unusable;
            };
            match scheme.as_str() {
                "http" => http = Some(server),
                "https" => https = Some(server),
                "socks" => socks = Some(server),
                _ => (http, https) = (Some(server.clone()), Some(server)),
            }
        }
        if http.is_none() && https.is_none() && socks.is_none() {
            return Self::Off;
        }
        Self::Servers {
            http: http.or(socks.clone()),
            https: https.or(socks),
            exceptions,
        }
    }

    /// One server for everything.
    pub fn one(server: ProxyServer, exceptions: &str) -> Self {
        Self::Servers {
            http: Some(server.clone()),
            https: Some(server),
            exceptions: Exceptions::parse(exceptions),
        }
    }

    pub(crate) fn server(&self, url: &Url) -> Result<Option<&ProxyServer>> {
        match self {
            Self::Off => Ok(None),
            Self::Unusable => Err(Error::Proxy(ProxyProblem::Unusable)),
            Self::Servers {
                http,
                https,
                exceptions,
            } => {
                let server = if url.scheme() == "https" { https } else { http };
                Ok(server.as_ref().filter(|_| !exceptions.contain(url)))
            }
        }
    }
}

/// Servers that are reached without the proxy.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Exceptions {
    rules: Vec<Rule>,
    /// This computer is always an exception, unless `<-loopback>` is in the list.
    no_loopback: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Rule {
    scheme: Option<String>,
    port: Option<u16>,
    host: HostRule,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum HostRule {
    /// Names without a dot.
    Local,
    /// With `*` for anything.
    Pattern(String),
    /// Like `192.168.*`. A name that starts like this could belong to anybody.
    Address(String),
    Net(IpAddr, u8),
}

impl Exceptions {
    /// Entries like `*.example.com`, `10.0.0.0/8`, `192.168.*` or `<local>`, separated by
    /// semicolons, commas or spaces.
    pub fn parse(text: &str) -> Self {
        let mut found = Self::default();
        let parts = text.split(|c: char| c == ';' || c == ',' || c.is_whitespace());
        for part in parts.filter(|part| !part.is_empty()) {
            let part = part.to_ascii_lowercase();
            if part == "<-loopback>" {
                found.no_loopback = true;
            } else {
                found.rules.push(Rule::parse(&part));
            }
        }
        found
    }

    fn contain(&self, url: &Url) -> bool {
        let host = url.host_str().unwrap_or("").trim_matches(['[', ']']);
        let host = host.trim_end_matches('.');
        let ip = host.parse().ok();
        // Names of this computer and addresses that only exist on its own cable.
        let own = host == "localhost"
            || host.ends_with(".localhost")
            || ip.is_some_and(|ip: IpAddr| match ip.to_canonical() {
                IpAddr::V4(ip) => ip.is_loopback() || ip.is_link_local(),
                IpAddr::V6(ip) => ip.is_loopback() || ip.is_unicast_link_local(),
            });
        if own && !self.no_loopback {
            return true;
        }
        self.rules.iter().any(|rule| {
            rule.scheme.as_ref().is_none_or(|own| own == url.scheme())
                && (rule.port.is_none() || rule.port == url.port_or_known_default())
                && match &rule.host {
                    HostRule::Local => ip.is_none() && !host.contains('.'),
                    HostRule::Pattern(pattern) => matches(pattern.as_bytes(), host.as_bytes()),
                    HostRule::Address(pattern) => {
                        ip.is_some() && matches(pattern.as_bytes(), host.as_bytes())
                    }
                    HostRule::Net(net, bits) => ip.is_some_and(|ip| is_in(ip, *net, *bits)),
                }
        })
    }
}

impl Rule {
    fn parse(text: &str) -> Self {
        let (scheme, text) = match text.split_once("://") {
            Some((scheme, rest)) => (Some(scheme.to_owned()), rest),
            None => (None, text),
        };
        let net = text.split_once('/').and_then(|(ip, bits)| {
            let ip: IpAddr = ip.trim_matches(['[', ']']).parse().ok()?;
            let max = if ip.is_ipv4() { 32 } else { 128 };
            Some((ip, bits.parse().ok().filter(|bits| *bits <= max)?))
        });
        if let Some((ip, bits)) = net {
            let host = HostRule::Net(ip, bits);
            let port = None;
            return Self { scheme, port, host };
        }
        // An IPv6 address without brackets has colons, but no port.
        let port = text
            .rsplit_once(':')
            .filter(|(host, _)| !host.contains(':') || host.ends_with(']'))
            .and_then(|(host, port)| Some((host, port.parse().ok()?)));
        let (host, port) = match port {
            Some((host, port)) => (host, Some(port)),
            None => (text, None),
        };
        let host = match host.trim_matches(['[', ']']) {
            "<local>" => HostRule::Local,
            // As others read it, a dot in front means everything below.
            host if host.starts_with('.') => HostRule::Pattern(format!("*{host}")),
            host if host.contains(|c: char| c.is_ascii_digit())
                && host.chars().all(|c| c.is_ascii_digit() || ".*".contains(c)) =>
            {
                HostRule::Address(host.to_owned())
            }
            host => HostRule::Pattern(host.to_owned()),
        };
        Self { scheme, port, host }
    }
}

/// Whether the whole text fits a pattern with `*`.
fn matches(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0, 0);
    // Where the last star was, and how much of the text it covers.
    let mut star = None;
    while t < text.len() {
        if pattern.get(p) == Some(&b'*') {
            star = Some((p, t));
            p += 1;
        } else if pattern.get(p) == Some(&text[t]) {
            (p, t) = (p + 1, t + 1);
        } else if let Some((at, covered)) = star {
            star = Some((at, covered + 1));
            (p, t) = (at + 1, covered + 1);
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|byte| *byte == b'*')
}

fn is_in(ip: IpAddr, net: IpAddr, bits: u8) -> bool {
    match (ip.to_canonical(), net) {
        (IpAddr::V4(ip), IpAddr::V4(net)) => {
            let mask = u32::MAX.checked_shl(32 - u32::from(bits)).unwrap_or(0);
            (ip.to_bits() ^ net.to_bits()) & mask == 0
        }
        (IpAddr::V6(ip), IpAddr::V6(net)) => {
            let mask = u128::MAX.checked_shl(128 - u32::from(bits)).unwrap_or(0);
            (ip.to_bits() ^ net.to_bits()) & mask == 0
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    fn server(text: &str) -> Option<ProxyServer> {
        ProxyServer::parse(text, ProxyKind::Http)
    }

    #[test]
    fn reads_servers() {
        let read = |text| server(text).map(|server| format!("{server:?}"));
        for (text, want) in [
            ("Proxy.test:8080", "Http proxy.test:8080"),
            ("http://a.test:80/", "Http a.test:80"),
            ("socks5://127.0.0.1", "Socks 127.0.0.1:1080"),
            (" socks5h://[::1]:9050 ", "Socks ::1:9050"),
            ("a.test", "Http a.test:80"),
            ("socks5://a.test:80", "Socks a.test:80"),
        ] {
            assert_eq!(read(text).as_deref(), Some(want), "{text}");
        }
        for bad in [
            "",
            "https://a.test:443",
            "socks4://a.test",
            "a.test:0",
            "a.test:99999",
            "me:secret@a.test:1",
            "a.test/b",
            "a b",
        ] {
            assert_eq!(read(bad), None, "{bad}");
        }
    }

    #[test]
    fn reads_the_setting_of_windows() {
        let used = |proxy: &Proxy, address| {
            let server = proxy.server(&url(address)).unwrap();
            server
                .map(|server| format!("{server:?}"))
                .unwrap_or_default()
        };
        let all = Proxy::parse("p.test:1", "");
        assert_eq!(used(&all, "http://a.test"), "Http p.test:1");
        assert_eq!(used(&all, "https://a.test"), "Http p.test:1");
        let some = Proxy::parse(
            "http=h.test:1;https=s.test:2;ftp=f.test:3;socks=k.test:4",
            "",
        );
        assert_eq!(used(&some, "http://a.test"), "Http h.test:1");
        assert_eq!(used(&some, "https://a.test"), "Http s.test:2");
        let socks = Proxy::parse("socks=k.test:4", "");
        assert_eq!(used(&socks, "https://a.test"), "Socks k.test:4");
        let only = Proxy::parse("http=h.test:1", "");
        assert_eq!(used(&only, "https://a.test"), "");
        assert_eq!(Proxy::parse("", "a"), Proxy::Off);
        let bad = Proxy::parse("https=https://p.test:1", "");
        assert!(bad.server(&url("https://a.test")).is_err());
    }

    #[test]
    fn knows_the_exceptions() {
        let list = Exceptions::parse(
            "<local>; *.in.test, .below.test\n192.168.* 10.0.0.0/8;fd00::/8;\
             only.test:81 https://safe.test",
        );
        for yes in [
            "http://router/",
            "http://a.in.test/",
            "http://a.below.test/",
            "http://192.168.7.7/",
            "http://10.9.8.7/",
            "http://[fd12::1]/",
            "http://only.test:81/",
            "https://safe.test/",
            "http://localhost/",
            "http://a.localhost./",
            "http://127.0.0.9/",
            "http://[::1]:5/",
            "http://[::ffff:127.0.0.1]/",
            "http://169.254.1.1/",
        ] {
            assert!(list.contain(&url(yes)), "{yes}");
        }
        for no in [
            "http://in.test/",
            "http://below.test/",
            "http://192.169.0.1/",
            "http://11.0.0.1/",
            "http://only.test/",
            "http://safe.test/",
            "http://192.168.evil.test.example/x",
            "http://[2001:db8::1]/",
        ] {
            assert!(!list.contain(&url(no)), "{no}");
        }
        let all = Exceptions::parse("<-loopback>");
        assert!(!all.contain(&url("http://127.0.0.1/")));
        assert!(Exceptions::parse("*").contain(&url("http://a.test/")));
        assert!(Exceptions::parse("0.0.0.0/0").contain(&url("http://9.9.9.9/")));
    }

    /// Gives these bytes and keeps what is written.
    struct Fake(io::Cursor<Vec<u8>>, Vec<u8>);

    impl Read for Fake {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.0.read(buffer)
        }
    }

    impl Write for Fake {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            self.1.write(buffer)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn talk(server: &ProxyServer, address: &str, answer: &[u8]) -> (Result<()>, Vec<u8>, Vec<u8>) {
        let mut fake = Fake(io::Cursor::new(answer.to_vec()), Vec::new());
        let result = server.pass_on(&mut fake, &url(address));
        let rest = fake.0.get_ref()[fake.0.position() as usize..].to_vec();
        (result, fake.1, rest)
    }

    #[test]
    fn asks_an_http_proxy() {
        let mut proxy = server("p.test:1").unwrap();
        let good = b"HTTP/1.1 200 Go\r\nX: y\r\n\r\nTLS";
        let (result, sent, rest) = talk(&proxy, "https://a.test/x", good);
        assert_eq!((result, rest), (Ok(()), b"TLS".to_vec()));
        assert_eq!(
            sent,
            b"CONNECT a.test:443 HTTP/1.1\r\nHost: a.test:443\r\n\r\n"
        );
        proxy.login = Some(("me".into(), "secret".into()));
        let (result, sent, _) = talk(&proxy, "https://[::1]:8/", b"HTTP/1.0 407 No\r\n\r\n");
        assert_eq!(result, Err(Error::Proxy(ProxyProblem::Login)));
        let sent = String::from_utf8(sent).unwrap();
        assert!(sent.starts_with("CONNECT [::1]:8 "), "{sent}");
        assert!(sent.contains("Proxy-Authorization: Basic bWU6c2VjcmV0\r\n"));
        assert!(!format!("{proxy:?}").contains("secret"));
        let long = [b"HTTP/1.1 200 Go\r\n".to_vec(), vec![b'x'; 20_000]].concat();
        for bad in [
            &b"HTTP/1.1 502 No\r\n\r\n"[..],
            b"SSH-2.0\r\n\r\n",
            b"",
            &long,
        ] {
            let (result, ..) = talk(&proxy, "https://a.test/", bad);
            assert!(matches!(
                result,
                Err(Error::Proxy(ProxyProblem::Refused(_)))
            ));
        }
    }

    #[test]
    fn asks_a_socks_proxy() {
        let mut proxy = server("socks5://p.test").unwrap();
        let good = b"\x05\x00\x05\x00\x00\x01\x01\x02\x03\x04\x00\x05TLS";
        let (result, sent, rest) = talk(&proxy, "https://a.test/", good);
        assert_eq!((result, rest), (Ok(()), b"TLS".to_vec()));
        assert_eq!(sent, b"\x05\x01\x00\x05\x01\x00\x03\x06a.test\x01\xbb");
        let named = b"\x05\x00\x05\x00\x00\x03\x02ab\x00\x05TLS";
        let (result, sent, rest) = talk(&proxy, "http://1.2.3.4/", named);
        assert_eq!((result, rest), (Ok(()), b"TLS".to_vec()));
        assert_eq!(
            sent,
            b"\x05\x01\x00\x05\x01\x00\x01\x01\x02\x03\x04\x00\x50"
        );
        let login = Err(Error::Proxy(ProxyProblem::Login));
        assert_eq!(talk(&proxy, "http://a.test/", b"\x05\xff").0, login);
        // It chooses a password although nobody offered one.
        assert_eq!(talk(&proxy, "http://a.test/", b"\x05\x02").0, login);

        proxy.login = Some(("me".into(), "pw".into()));
        let good = b"\x05\x02\x01\x00\x05\x00\x00\x04aaaabbbbccccdddd\x00\x05";
        let (result, sent, _) = talk(&proxy, "http://a.test/", good);
        assert_eq!(result, Ok(()));
        assert!(sent.starts_with(b"\x05\x02\x00\x02\x01\x02me\x02pw\x05"));
        assert_eq!(talk(&proxy, "http://a.test/", b"\x05\x02\x01\x01").0, login);
        for bad in [
            &b"\x04\x00"[..],
            b"\x05",
            b"\x05\x00\x05\x05\x00\x01",
            b"\x05\x00\x05\x00\x00\x09",
        ] {
            let (result, ..) = talk(&proxy, "http://a.test/", bad);
            assert!(matches!(
                result,
                Err(Error::Proxy(ProxyProblem::Refused(_)))
            ));
        }
    }

    #[test]
    fn writes_base64() {
        for (text, want) in [("", ""), ("a", "YQ=="), ("ab", "YWI="), ("abc", "YWJj")] {
            assert_eq!(base64(text), want);
        }
    }
}
