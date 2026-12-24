//! Loads pages over HTTP/1.1, with TLS from `rustls`.

mod http;

use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned, pki_types::ServerName};
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
pub use url::Url;

const MAX_REDIRECTS: usize = 10;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(20);
const USER_AGENT: &str = concat!("Fang/", env!("CARGO_PKG_VERSION"));

#[derive(Debug)]
pub struct Response {
    /// Final address after redirects.
    pub url: Url,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        http::header(&self.headers, name)
    }
}

/// Turns what a person types into an address: `example.com` becomes `https://example.com/`.
pub fn parse_address(text: &str) -> Result<Url, url::ParseError> {
    let text = text.trim();
    match Url::parse(text) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => Ok(url),
        _ => Url::parse(&format!("https://{text}")),
    }
}

/// Loads `url` with GET and follows redirects.
pub fn get(url: &Url) -> io::Result<Response> {
    let mut url = url.clone();
    for _ in 0..=MAX_REDIRECTS {
        let response = request(&url)?;
        if !matches!(response.status, 301 | 302 | 303 | 307 | 308) {
            return Ok(response);
        }
        let Some(location) = response.header("location") else {
            return Ok(response);
        };
        let mut next = url.join(location).map_err(io::Error::other)?;
        if next.fragment().is_none() {
            next.set_fragment(url.fragment());
        }
        url = next;
    }
    Err(io::Error::other("too many redirects"))
}

fn request(url: &Url) -> io::Result<Response> {
    let secure = match url.scheme() {
        "https" => true,
        "http" => false,
        other => return Err(io::Error::other(format!("unsupported scheme: {other}"))),
    };
    let host = url
        .host_str()
        .ok_or_else(|| io::Error::other("address has no host"))?;
    let port = url.port_or_known_default().unwrap_or(443);
    let tcp = connect(host, port)?;
    let mut head = format!("GET {}", url.path());
    if let Some(query) = url.query() {
        head.push('?');
        head.push_str(query);
    }
    head.push_str(" HTTP/1.1\r\nHost: ");
    head.push_str(host);
    if let Some(port) = url.port() {
        head.push_str(&format!(":{port}"));
    }
    head.push_str(&format!(
        "\r\nUser-Agent: {USER_AGENT}\r\nAccept: text/html,*/*;q=0.8\r\n\
         Accept-Encoding: gzip\r\nSec-GPC: 1\r\nConnection: close\r\n\r\n"
    ));
    let (status, headers, body) = if secure {
        // IPv6 hosts are written in brackets in addresses, but not in certificates.
        let name = host.trim_matches(['[', ']']).to_owned();
        let name = ServerName::try_from(name).map_err(io::Error::other)?;
        let connection = ClientConnection::new(tls(), name).map_err(io::Error::other)?;
        exchange(StreamOwned::new(connection, tcp), &head)?
    } else {
        exchange(tcp, &head)?
    };
    Ok(Response {
        url: url.clone(),
        status,
        headers,
        body,
    })
}

fn connect(host: &str, port: u16) -> io::Result<TcpStream> {
    let mut last = io::Error::other("host has no address");
    for address in (host.trim_matches(['[', ']']), port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
            Ok(stream) => {
                stream.set_read_timeout(Some(READ_TIMEOUT))?;
                stream.set_write_timeout(Some(READ_TIMEOUT))?;
                stream.set_nodelay(true)?;
                return Ok(stream);
            }
            Err(error) => last = error,
        }
    }
    Err(last)
}

fn exchange(mut stream: impl Read + Write, head: &str) -> io::Result<http::Parts> {
    stream.write_all(head.as_bytes())?;
    stream.flush()?;
    http::read(io::BufReader::new(stream))
}

fn tls() -> Arc<ClientConfig> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let roots = RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            };
            Arc::new(
                ClientConfig::builder_with_provider(Arc::new(
                    rustls::crypto::aws_lc_rs::default_provider(),
                ))
                .with_safe_default_protocol_versions()
                .expect("the provider supports the default TLS versions")
                .with_root_certificates(roots)
                .with_no_client_auth(),
            )
        })
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// Answers one request per entry, then stops. Returns the address and the requests seen.
    fn serve(answers: Vec<&'static str>) -> (Url, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/a?b=c#d", listener.local_addr().unwrap());
        let thread = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                }
                stream.write_all(answer.as_bytes()).unwrap();
                seen.push(String::from_utf8(request).unwrap());
            }
            seen
        });
        (Url::parse(&url).unwrap(), thread)
    }

    #[test]
    fn follows_redirects() {
        let (url, server) = serve(vec![
            "HTTP/1.1 302 Found\r\nLocation: /next\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok",
        ]);
        let response = get(&url).unwrap();
        assert_eq!((response.status, &response.body[..]), (200, &b"ok"[..]));
        assert_eq!(
            (response.url.path(), response.url.fragment()),
            ("/next", Some("d"))
        );
        let seen = server.join().unwrap();
        assert!(seen[0].starts_with("GET /a?b=c HTTP/1.1\r\n"));
        assert!(seen[0].contains(&format!("Host: 127.0.0.1:{}\r\n", url.port().unwrap())));
    }

    #[test]
    fn refuses_redirect_to_local_file() {
        let (url, _server) = serve(vec![
            "HTTP/1.1 302 Found\r\nLocation: file:///C:/secret\r\nContent-Length: 0\r\n\r\n",
        ]);
        assert!(get(&url).is_err());
    }

    #[test]
    fn completes_typed_addresses() {
        let check = |text, want| assert_eq!(parse_address(text).unwrap().as_str(), want);
        check("example.com", "https://example.com/");
        check(" http://a.b/c ", "http://a.b/c");
        check("localhost:8080", "https://localhost:8080/");
        assert!(parse_address("").is_err());
    }
}
