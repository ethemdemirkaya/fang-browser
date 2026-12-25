//! Tests of the whole client against a small server on this computer.

use crate::*;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Answers every request with the result of a function, and remembers what it saw.
pub(crate) struct Server {
    pub url: Url,
    pub connections: Arc<AtomicUsize>,
    pub seen: Arc<Mutex<Vec<String>>>,
}

impl Server {
    /// An empty answer closes the connection.
    pub fn start(answer: impl Fn(&str) -> String + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = Self {
            url: Url::parse(&url).unwrap(),
            connections: Arc::default(),
            seen: Arc::default(),
        };
        let (connections, seen) = (server.connections.clone(), server.seen.clone());
        let answer = Arc::new(answer);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                connections.fetch_add(1, Ordering::SeqCst);
                let (seen, answer) = (seen.clone(), answer.clone());
                std::thread::spawn(move || {
                    while let Some(request) = read_request(&mut stream) {
                        let answer = answer(&request);
                        seen.lock().unwrap().push(request);
                        if answer.is_empty() || stream.write_all(answer.as_bytes()).is_err() {
                            return;
                        }
                    }
                });
            }
        });
        server
    }

    pub fn at(&self, path: &str) -> Url {
        self.url.join(path).unwrap()
    }

    pub fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }

    pub fn connections(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }
}

fn read_request(stream: &mut TcpStream) -> Option<String> {
    let mut request = Vec::new();
    let mut byte = [0];
    while !request.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).ok()?;
        request.push(byte[0]);
    }
    let head = String::from_utf8(request).ok()?;
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("Content-Length: "))
        .map_or(0, |length| length.parse().unwrap());
    let mut body = vec![0; length];
    stream.read_exact(&mut body).ok()?;
    Some(head + &String::from_utf8(body).ok()?)
}

pub(crate) fn ok(headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{headers}\r\n{body}",
        body.len()
    )
}

fn redirect(to: &str) -> String {
    format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\n\r\n")
}

fn path(request: &str) -> &str {
    request.split(' ').nth(1).unwrap()
}

#[test]
fn follows_redirects() {
    let server = Server::start(|request| match path(request) {
        "/a?b=c" => redirect("/next"),
        _ => ok("", "ok"),
    });
    let response = get(&server.at("/a?b=c#d")).unwrap();
    assert_eq!((response.status, &response.body[..]), (200, &b"ok"[..]));
    assert_eq!(
        (response.url.path(), response.url.fragment()),
        ("/next", Some("d"))
    );
    let seen = server.seen();
    assert!(seen[0].starts_with("GET /a?b=c HTTP/1.1\r\n"));
    let host = format!("Host: 127.0.0.1:{}\r\n", server.url.port().unwrap());
    assert!(seen[0].contains(&host));
    assert!(seen[0].contains("Sec-GPC: 1\r\n"));
}

#[test]
fn repeats_forms_only_when_asked() {
    let server = Server::start(|request| match path(request) {
        "/303" => redirect("/next").replace("302", "303"),
        "/307" => redirect("/next").replace("302", "307"),
        _ => ok("", "ok"),
    });
    let client = Client::default();
    let send = |path| {
        let request = Request {
            method: "POST".into(),
            headers: vec![("Content-Type".into(), "text/plain".into())],
            body: b"a=b".into(),
            ..Request::page(server.at(path))
        };
        client.send(&request).unwrap().method
    };
    assert_eq!(
        (send("/303").as_str(), send("/307").as_str()),
        ("GET", "POST")
    );
    let seen = server.seen();
    assert!(!seen[1].contains("Content-") && !seen[1].ends_with("a=b"));
    assert!(seen[3].starts_with("POST /next ") && seen[3].ends_with("a=b"));

    let mut request = Request::page(Url::parse("http://a.test/").unwrap());
    assert_eq!(request.check_body(true), Ok(()));
    request.body = b"a=b".into();
    assert_eq!(request.check_body(false), Ok(()));
    assert_eq!(request.check_body(true), Err(Error::InsecureForm));
}

#[test]
fn refuses_redirects_out_of_the_web() {
    for target in [
        "file:///C:/secret",
        "javascript:x",
        "data:,x",
        "http://a.test:25/",
    ] {
        let server = Server::start(move |_| redirect(target));
        assert!(get(&server.url).is_err(), "{target}");
    }
    let server = Server::start(|_| redirect("/"));
    assert_eq!(get(&server.url).unwrap_err(), Error::TooManyRedirects);
}

#[test]
fn completes_typed_addresses() {
    let check = |text, want| assert_eq!(parse_address(text).unwrap().as_str(), want);
    check("example.com", "https://example.com/");
    check(" http://a.b/c ", "http://a.b/c");
    check("localhost:8080", "https://localhost:8080/");
    assert!(parse_address("").is_err());
}

#[test]
fn reuses_connections() {
    let server = Server::start(|_| ok("", "ok"));
    let client = Client::default();
    let page = Request::page(server.url.clone());
    for _ in 0..3 {
        client.send(&page).unwrap();
    }
    assert_eq!((server.connections(), client.idle_connections()), (1, 1));
    // Another top-level site must not share the connection.
    let top = Url::parse("http://other.test/").unwrap();
    let image = Request::resource(Kind::Image, server.at("/i"), &top);
    client.send(&image).unwrap();
    assert_eq!(server.connections(), 2);
    client.close_idle();
    assert_eq!(client.idle_connections(), 0);
    client.send(&page).unwrap();
    assert_eq!(server.connections(), 3);
}

#[test]
fn closes_old_connections() {
    let server = Server::start(|_| ok("", "ok"));
    let client = Client::new(Config {
        pool: PoolLimits {
            idle_time: Duration::from_millis(20),
            ..PoolLimits::default()
        },
        ..Config::default()
    });
    client.send(&Request::page(server.url.clone())).unwrap();
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(client.idle_connections(), 0);
}

#[test]
fn survives_a_connection_that_closed_while_idle() {
    // Every connection answers once, promises to stay open and then hangs up.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            read_request(&mut stream).unwrap();
            stream.write_all(ok("", "ok").as_bytes()).unwrap();
        }
    });
    let client = Client::default();
    for _ in 0..5 {
        let response = client.send(&Request::page(url.clone())).unwrap();
        assert_eq!(response.body, b"ok");
    }
}

#[test]
fn asks_again_when_a_new_connection_breaks() {
    let count = AtomicUsize::new(0);
    let server = Server::start(move |_| match count.fetch_add(1, Ordering::SeqCst) {
        0 | 2.. => String::new(),
        1 => ok("Connection: close\r\n", "ok"),
    });
    let client = Client::default();
    let mut request = Request::page(server.url.clone());
    assert_eq!(client.send(&request).unwrap().body, b"ok");
    assert_eq!(server.seen().len(), 2);
    // Not without end, and never when the server may have acted on it.
    assert!(matches!(client.send(&request), Err(Error::Io(_))));
    assert_eq!(server.seen().len(), 5);
    request.method = "POST".into();
    assert!(matches!(client.send(&request), Err(Error::Io(_))));
    assert_eq!(server.seen().len(), 6);

    // Before the secure connection stands the server has no request, so nothing can happen twice.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("https://{}/", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let _ = stream.unwrap().read(&mut [0; 4096]);
            seen.fetch_add(1, Ordering::SeqCst);
        }
    });
    request.url = Url::parse(&url).unwrap();
    assert!(matches!(client.send(&request), Err(Error::Io(_))));
    assert_eq!(count.load(Ordering::SeqCst), 3);
}

#[test]
fn limits_connections_per_origin() {
    let running = Arc::new(AtomicUsize::new(0));
    let most = Arc::new(AtomicUsize::new(0));
    let (now, max) = (running.clone(), most.clone());
    let server = Server::start(move |_| {
        max.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(30));
        now.fetch_sub(1, Ordering::SeqCst);
        ok("", "ok")
    });
    let client = Client::default();
    std::thread::scope(|scope| {
        for _ in 0..20 {
            scope.spawn(|| client.send(&Request::page(server.url.clone())).unwrap());
        }
    });
    assert!(most.load(Ordering::SeqCst) <= 6);
    assert!(server.connections() <= 6);
}

#[test]
fn stops_from_another_thread() {
    let server = Server::start(|request| {
        if path(request) == "/slow" {
            std::thread::sleep(Duration::from_secs(5));
        }
        ok("", "ok")
    });
    let client = Client::default();
    let request = Request::page(server.at("/slow"));
    let cancel = request.cancel.clone();
    let start = Instant::now();
    let result = std::thread::scope(|scope| {
        let running = scope.spawn(|| client.send(&request));
        std::thread::sleep(Duration::from_millis(100));
        cancel.cancel();
        running.join().unwrap()
    });
    assert_eq!(result.unwrap_err(), Error::Cancelled);
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(client.send(&request).unwrap_err(), Error::Cancelled);
}

#[test]
fn gives_up_on_slow_servers() {
    // One byte at a time would never trigger a plain read timeout.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        while stream.write_all(b"H").is_ok() {
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    let mut request = Request::page(url);
    request.timeout = Duration::from_millis(300);
    let error = Client::default().send(&request).unwrap_err();
    assert!(
        matches!(error, Error::Timeout | Error::Protocol(_)),
        "{error:?}"
    );
}

#[test]
fn explains_errors() {
    let server = Server::start(|_| ok("", &"x".repeat(100)));
    let client = Client::default();
    let mut request = Request::page(server.url.clone());
    request.max_body = Some(99);
    assert_eq!(client.send(&request).unwrap_err(), Error::TooLarge(99));
    // A server that speaks no TLS.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("https://{}/", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.write_all(ok("", "ok").as_bytes()).unwrap();
        let _ = stream.read(&mut [0; 4096]);
    });
    let request = Request::page(Url::parse(&url).unwrap());
    let error = client.send(&request).unwrap_err();
    assert!(matches!(error, Error::Tls(_)), "{error:?}");
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let closed = Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
    let error = client.send(&Request::page(closed)).unwrap_err();
    assert!(
        matches!(error, Error::Connect(_) | Error::Timeout),
        "{error:?}"
    );
}

#[test]
fn sends_forms_and_origins() {
    let server = Server::start(|request| match path(request) {
        "/form" => redirect("/done"),
        "/keep" => "HTTP/1.1 307 X\r\nLocation: /done\r\nContent-Length: 0\r\n\r\n".into(),
        _ => ok("", "ok"),
    });
    let client = Client::default();
    let from = Url::parse("http://other.test/page?secret").unwrap();
    for start in ["/form", "/keep"] {
        let mut request = Request::link(server.at(start), &from);
        request.method = "POST".into();
        request.body = b"a=b".to_vec();
        request.headers = vec![("Content-Type".into(), "text/plain".into())];
        client.send(&request).unwrap();
    }
    let seen = server.seen();
    assert!(seen[0].starts_with("POST /form") && seen[0].ends_with("\r\n\r\na=b"));
    assert!(seen[0].contains("Origin: http://other.test\r\n"));
    assert!(seen[0].contains("Referer: http://other.test/\r\n"));
    assert!(seen[1].starts_with("GET /done") && !seen[1].contains("Content-"));
    assert!(seen[3].starts_with("POST /done") && seen[3].ends_with("a=b"));
}

#[test]
fn asks_the_guard_about_every_hop() {
    struct Rules(Url);
    impl Guard for Rules {
        fn check(&self, request: &Request) -> Verdict {
            match request.url.path() {
                "/ad" => Verdict::Block,
                "/old" => Verdict::Replace(self.0.clone()),
                "/bad" => Verdict::Replace(Url::parse("file:///C:/x").unwrap()),
                _ => Verdict::Allow,
            }
        }
    }
    let server = Server::start(|request| match path(request) {
        "/go" => redirect("/ad"),
        _ => ok("", path(request)),
    });
    let client = Client::new(Config {
        guard: Some(Arc::new(Rules(server.at("/new")))),
        ..Config::default()
    });
    let send = |path| client.send(&Request::page(server.at(path)));
    assert_eq!(send("/go").unwrap_err(), Error::Blocked);
    assert_eq!(send("/old").unwrap().body, b"/new");
    assert_eq!(send("/bad").unwrap_err(), Error::Scheme("file".into()));
    assert_eq!(server.seen().len(), 2);
}

#[test]
fn refuses_insecure_files_on_secure_pages_after_the_guard() {
    struct Upgrade;
    impl Guard for Upgrade {
        fn check(&self, request: &Request) -> Verdict {
            let mut url = request.url.clone();
            url.set_scheme("https").unwrap();
            Verdict::Replace(url)
        }
    }
    let server = Server::start(|_| ok("", "ok"));
    let top = Url::parse("https://a.test/").unwrap();
    let mut image = Request::resource(Kind::Image, server.url.clone(), &top);
    image.timeout = Duration::from_millis(200);
    let error = Client::default().send(&image).unwrap_err();
    assert_eq!(error, Error::MixedContent);
    assert_eq!(server.connections(), 0);
    let client = Client::new(Config {
        guard: Some(Arc::new(Upgrade)),
        ..Config::default()
    });
    // It now tries TLS, which this server does not speak.
    assert_ne!(client.send(&image).unwrap_err(), Error::MixedContent);
}

#[test]
fn keeps_cookies_to_their_site() {
    let server = Server::start(|request| match path(request) {
        "/login" => "HTTP/1.1 302 X\r\nSet-Cookie: id=\u{e7}; HttpOnly\r\nSet-Cookie: b=2\r\n\
             Location: /home\r\nContent-Length: 0\r\n\r\n"
            .into(),
        _ => ok("", "ok"),
    });
    let client = Client::default();
    client.send(&Request::page(server.at("/login"))).unwrap();
    let top = Url::parse("http://other.test/").unwrap();
    let image = Request::resource(Kind::Image, server.at("/image"), &top);
    client.send(&image).unwrap();
    let mut private = Request::page(server.at("/"));
    private.credentials = false;
    client.send(&private).unwrap();
    let seen = server.seen();
    // The bytes of the value come back unchanged.
    assert!(
        seen[1].contains("\r\nCookie: id=\u{e7}; b=2\r\n"),
        "{}",
        seen[1]
    );
    assert!(!seen[2].contains("Cookie"));
    assert!(!seen[3].contains("Cookie"));
}

#[test]
fn caches_answers() {
    let server = Server::start(|request| match path(request) {
        "/fresh" => ok("Cache-Control: max-age=60\r\nSet-Cookie: a=b\r\n", "fresh"),
        _ if request.contains("If-None-Match: \"1\"\r\n") => {
            "HTTP/1.1 304 Not Modified\r\nX-New: 1\r\nContent-Length: 99\r\n\r\n".into()
        }
        _ => ok("Cache-Control: no-cache\r\nETag: \"1\"\r\n", "tagged"),
    });
    let client = Client::default();
    let fresh = Request::page(server.at("/fresh#x"));
    for _ in 0..2 {
        assert_eq!(client.send(&fresh).unwrap().body, b"fresh");
    }
    assert_eq!(server.seen().len(), 1);
    // Another top-level site cannot find out that the file was loaded before.
    let top = Url::parse("http://other.test/").unwrap();
    let image = Request::resource(Kind::Image, server.at("/fresh"), &top);
    client.send(&image).unwrap();
    assert_eq!(server.seen().len(), 2);
    let mut reload = fresh.clone();
    reload.cache = CacheMode::Reload;
    client.send(&reload).unwrap();
    assert_eq!(server.seen().len(), 3);

    let tagged = Request::page(server.at("/tagged"));
    client.send(&tagged).unwrap();
    let again = client.send(&tagged).unwrap();
    assert_eq!((again.status, &again.body[..]), (200, &b"tagged"[..]));
    assert_eq!(again.header("x-new"), Some("1"));
    assert_eq!(again.header("content-length"), Some("6"));
    assert_eq!(server.seen().len(), 5);
    client.clear_site(&server.url);
    assert!(client.cache_size() > 0);
    client.clear_site(&top);
    assert_eq!(client.cache_size(), 0);
}

/// Waits until something is true, for things that happen on other threads.
fn wait_for(what: &str, done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn opens_connections_early() {
    let server = Server::start(|_| ok("", "ok"));
    let client = Client::new(Config {
        early_time: Duration::from_millis(300),
        ..Config::default()
    });
    let page = Request::page(server.at("/"));
    for _ in 0..5 {
        client.preconnect(&page);
    }
    wait_for("no connection", || client.idle_connections() == 1);
    assert!(server.seen().is_empty(), "nothing is sent early");
    client.send(&page).unwrap();
    assert_eq!(server.connections(), 1);
    // A connection that was used stays as long as any other.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(client.idle_connections(), 1);
    client.preconnect(&page);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(server.connections(), 1);

    client.close_idle();
    client.preconnect(&page);
    wait_for("no second connection", || client.idle_connections() == 1);
    wait_for("still open", || client.idle_connections() == 0);
}

#[test]
fn opens_no_blocked_or_wrong_connections_early() {
    struct No;
    impl Guard for No {
        fn check(&self, _: &Request) -> Verdict {
            Verdict::Block
        }
    }
    let server = Server::start(|_| ok("", "ok"));
    let blocked = Client::new(Config {
        guard: Some(Arc::new(No)),
        ..Config::default()
    });
    blocked.preconnect(&Request::page(server.at("/")));
    let client = Client::default();
    for address in ["file:///C:/x", "http://a.test:25/"] {
        client.preconnect(&Request::page(Url::parse(address).unwrap()));
    }
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(server.connections(), 0);
}

#[test]
fn opens_only_a_few_connections_early() {
    // Nobody answers there, so the attempts stay busy.
    let client = Client::default();
    let server = Server::start(|_| ok("", "ok"));
    for host in 1..=3 {
        let url = Url::parse(&format!("http://192.0.2.{host}/")).unwrap();
        client.preconnect(&Request::page(url));
    }
    client.preconnect(&Request::page(server.at("/")));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(server.connections(), 0);
    // A real request does not wait for them.
    client.send(&Request::page(server.at("/"))).unwrap();
}

#[test]
fn counts_the_cookies_of_a_site() {
    let server = Server::start(|_| ok("Set-Cookie: a=1\r\nSet-Cookie: b=2\r\n", "ok"));
    let client = Client::default();
    client.send(&Request::page(server.at("/"))).unwrap();
    let other = Url::parse("http://other.test/").unwrap();
    let mut image = Request::resource(Kind::Image, server.at("/image"), &other);
    image.cache = CacheMode::Off;
    client.send(&image).unwrap();
    let cookies = client.cookies();
    assert_eq!(cookies.count_site(&server.url), 2);
    let third_party = cookies.count_site(&other);
    assert_eq!(third_party, cookies.export().len() - 2);
    cookies.clear_site(&server.url);
    assert_eq!(cookies.count_site(&server.url), 0);
    assert_eq!(cookies.export().len(), third_party);
}

/// Needs the internet.
#[test]
#[ignore]
fn knows_the_certificate_of_a_site() {
    let url = Url::parse("https://en.wikipedia.org/").unwrap();
    let client = Client::default();
    assert_eq!(client.certificate(&url), None);
    client.preconnect(&Request::page(url.clone()));
    wait_for("no connection", || client.idle_connections() == 1);
    let certificate = client.certificate(&url).unwrap();
    assert!(
        certificate.subject.to_lowercase().contains("wiki"),
        "{certificate:?}"
    );
    assert!(!certificate.issuer.is_empty());
    assert!(certificate.expires > crate::date::now());
}

/// Needs the internet: `cargo test -p fang-net -- --ignored`.
#[test]
#[ignore]
fn explains_bad_certificates() {
    use CertificateProblem as Problem;
    for (host, want) in [
        ("expired", Problem::Expired),
        ("wrong.host", Problem::WrongHost),
        ("self-signed", Problem::UnknownIssuer),
        ("untrusted-root", Problem::UnknownIssuer),
    ] {
        let url = Url::parse(&format!("https://{host}.badssl.com/")).unwrap();
        // This public test server is slow at times.
        let error = (0..5)
            .map(|_| get(&url).unwrap_err())
            .find(|error| *error != Error::Timeout);
        assert_eq!(error, Some(Error::Certificate(want)), "{host}");
    }
    let url = Url::parse("https://no-such-host.invalid/").unwrap();
    assert!(matches!(get(&url), Err(Error::Dns(_))));
}

/// Needs the internet. Real servers check what our own test server cannot.
#[test]
#[ignore]
fn talks_http2_with_real_servers() {
    for url in [
        "https://nghttp2.org/",
        "https://www.google.com/",
        "https://www.cloudflare.com/",
        "https://en.wikipedia.org/wiki/HTTP/2",
        "https://github.com/",
    ] {
        let url = Url::parse(url).unwrap();
        let client = Client::default();
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    let mut request = Request::page(url.clone());
                    request.cache = CacheMode::Off;
                    let response = client.send(&request).unwrap();
                    assert_eq!(response.status, 200, "{url}");
                    assert!(response.body.len() > 100);
                });
            }
        });
        // HTTP/1.1 would have kept several.
        assert_eq!(client.idle_connections(), 1, "{url}");
    }
}

/// Sends every page to another address first, and has its own rule for cookies.
struct Trier(Url, CookiePolicy, AtomicUsize);

impl Guard for Trier {
    fn check(&self, request: &Request) -> Verdict {
        match request.url.path() {
            "/first" => Verdict::Try(self.0.clone()),
            "/plain" => Verdict::Insecure,
            _ => Verdict::Allow,
        }
    }

    fn cookies(&self, _: &Request) -> Option<CookiePolicy> {
        Some(self.1)
    }

    fn cookies_refused(&self, request: &Request) {
        self.2.fetch_add(request.page as usize, Ordering::SeqCst);
    }
}

fn trier(url: Url, policy: CookiePolicy) -> (Client, Arc<Trier>) {
    let guard = Arc::new(Trier(url, policy, AtomicUsize::new(0)));
    let client = Client::new(Config {
        guard: Some(guard.clone()),
        try_time: Duration::from_millis(300),
        ..Config::default()
    });
    (client, guard)
}

#[test]
fn waits_only_a_short_time_for_a_guess() {
    // Accepts connections and never says anything.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let guess = format!("https://{}/", silent.local_addr().unwrap());
    let (client, _) = trier(Url::parse(&guess).unwrap(), CookiePolicy::BlockAll);
    let server = Server::start(|_| ok("", "x"));
    let start = Instant::now();
    let request = Request::page(server.at("/first"));
    assert_eq!(client.send(&request).unwrap_err(), Error::Timeout);
    assert!(start.elapsed() < Duration::from_secs(5));
    // The limit is only for the guess.
    assert!(client.send(&Request::page(server.url.clone())).is_ok());
    let plain = Request::page(server.at("/plain"));
    assert_eq!(client.send(&plain).unwrap_err(), Error::Insecure);
    assert_eq!(server.seen().len(), 1);
}

#[test]
fn a_slow_body_is_no_reason_to_give_up() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let slow = format!("http://{}/", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.read(&mut [0; 4096]);
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\na");
        std::thread::sleep(Duration::from_millis(600));
        let _ = stream.write_all(b"b");
    });
    let slow = Url::parse(&slow).unwrap();
    let (client, _) = trier(slow.clone(), CookiePolicy::BlockAll);
    let request = Request::page(slow.join("/first").unwrap());
    assert_eq!(client.send(&request).unwrap().body, b"ab");
}

#[test]
fn the_guard_decides_about_cookies() {
    let server = Server::start(|_| ok("Set-Cookie: a=1\r\nSet-Cookie: b=1\r\n", ""));
    for (policy, sent, refused) in [
        (CookiePolicy::BlockAll, 0, 21),
        (CookiePolicy::BlockThirdParty, 1, 7),
        (CookiePolicy::PartitionThirdParty, 1, 0),
    ] {
        let (client, guard) = trier(server.url.clone(), policy);
        let page = Request {
            page: 7,
            cache: CacheMode::Off,
            ..Request::page(server.url.clone())
        };
        client.send(&page).unwrap();
        let before = server.seen().len();
        let top = Url::parse("http://a.test/").unwrap();
        let foreign = Request {
            top: Some(top),
            kind: Kind::Image,
            ..page.clone()
        };
        client.send(&foreign).unwrap();
        client.send(&page).unwrap();
        let seen = server.seen();
        let with = seen[before..]
            .iter()
            .filter(|r| r.contains("Cookie: a=1; b=1"));
        assert_eq!(with.count(), sent, "{policy:?}");
        // The page asks twice, and the picture once.
        assert_eq!(guard.2.load(Ordering::SeqCst), refused, "{policy:?}");
    }
}

/// Takes bodies, unless it was told otherwise.
#[derive(Default)]
struct Taker {
    refuse: bool,
    asked: Vec<u16>,
    got: Vec<u8>,
    shown: usize,
    full: Option<usize>,
}

impl Receiver for Taker {
    fn takes(&mut self, answer: Partial) -> bool {
        assert!(answer.body.is_empty());
        self.asked.push(answer.status);
        !self.refuse
    }

    fn piece(&mut self, piece: &[u8]) -> std::io::Result<()> {
        if self
            .full
            .is_some_and(|full| self.got.len() + piece.len() > full)
        {
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        self.got.extend(piece);
        Ok(())
    }

    fn show(&mut self, _: Partial) {
        self.shown += 1;
    }
}

#[test]
fn hands_on_bodies_in_pieces() {
    let long = "x".repeat(200_000);
    let body = long.clone();
    let server = Server::start(move |request| match path(request) {
        "/go" => redirect("/file"),
        _ => ok("", &body),
    });
    let client = Client::default();
    let mut request = Request::page(server.at("/go"));
    // Only what is kept in memory has a limit.
    (request.max_body, request.plain) = (Some(1000), true);
    let mut taker = Taker::default();
    let response = client.send_to(&request, &mut taker).unwrap();
    assert_eq!((response.status, response.body.len()), (200, 0));
    assert_eq!(
        (response.url.path(), taker.got.len()),
        ("/file", long.len())
    );
    assert_eq!((taker.asked, taker.shown), (vec![200], 0));
    assert!(server.seen()[1].contains("\r\nAccept-Encoding: identity\r\n"));

    let refuse = || Taker {
        refuse: true,
        ..Taker::default()
    };
    let error = client.send_to(&request, &mut refuse()).unwrap_err();
    assert_eq!(error, Error::TooLarge(1000));
    request.max_body = None;
    let mut keeper = refuse();
    let response = client.send_to(&request, &mut keeper).unwrap();
    assert_eq!((response.body.len(), keeper.got.len()), (long.len(), 0));
    assert!(keeper.shown > 0 && keeper.asked == [200]);

    let mut full = Taker {
        full: Some(50_000),
        ..Taker::default()
    };
    assert!(client.send_to(&request, &mut full).is_err());
    assert!(full.got.len() <= 50_000);
}

#[test]
fn hands_on_files_from_the_cache() {
    let server = Server::start(|_| ok("Cache-Control: max-age=1000\r\n", "picture"));
    let client = Client::default();
    let request = Request::page(server.url.clone());
    // A body that was taken is not kept.
    for _ in 0..2 {
        client.send_to(&request, &mut Taker::default()).unwrap();
    }
    assert_eq!(server.seen().len(), 2);
    client.send(&request).unwrap();
    let mut taker = Taker::default();
    client.send_to(&request, &mut taker).unwrap();
    assert_eq!((server.seen().len(), &taker.got[..]), (3, &b"picture"[..]));
}

#[test]
fn takes_its_time_for_bodies_in_pieces() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let thread = std::thread::spawn(move || {
        let mut answers = 0;
        // The first connection is used again and then breaks in the middle.
        let (mut stream, _) = listener.accept().unwrap();
        read_request(&mut stream).unwrap();
        stream.write_all(ok("", "ok").as_bytes()).unwrap();
        read_request(&mut stream).unwrap();
        let head = b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n";
        stream.write_all(head).unwrap();
        for _ in 0..5 {
            std::thread::sleep(Duration::from_millis(100));
            stream.write_all(b"x").unwrap();
            answers += 1;
        }
        answers
    });
    let client = Client::default();
    let mut request = Request::page(url);
    client.send(&request).unwrap();
    request.timeout = Duration::from_millis(250);
    let mut taker = Taker::default();
    let error = client.send_to(&request, &mut taker).unwrap_err();
    // It is not repeated, because the receiver has the start already.
    assert!(matches!(error, Error::Io(_)), "{error:?}");
    assert_eq!((taker.got.len(), taker.asked.len()), (5, 1));
    assert_eq!(thread.join().unwrap(), 5);
}

/// What a script of another page sends.
fn asks(server: &Server, path: &str, mode: Mode, credentials: Credentials) -> Request {
    let page = Url::parse("http://page.test/dir/x?secret").unwrap();
    Request {
        rules: Some(Rules {
            mode,
            credentials,
            redirects: Redirects::Follow,
        }),
        ..Request::resource(Kind::Fetch, server.at(path), &page)
    }
}

/// Notes everything that a page could see while an answer arrives.
#[derive(Default)]
struct Witness(Vec<String>);

impl Receiver for Witness {
    fn takes(&mut self, answer: Partial) -> bool {
        self.0.push(format!("{} {:?}", answer.status, answer.shape));
        false
    }

    fn piece(&mut self, _: &[u8]) -> std::io::Result<()> {
        Ok(())
    }

    fn show(&mut self, answer: Partial) {
        self.0.push(String::from_utf8_lossy(answer.body).into());
        self.0
            .extend(answer.headers.iter().map(|(name, _)| name.clone()));
    }
}

#[test]
fn a_script_only_reads_what_others_share() {
    let server = Server::start(|request| match path(request) {
        "/open" => ok("Access-Control-Allow-Origin: *\r\nX-Own: 1\r\n", "open"),
        "/mine" => ok(
            "Access-Control-Allow-Origin: http://page.test\r\n\
             Access-Control-Allow-Credentials: true\r\nSet-Cookie: a=b\r\n",
            "mine",
        ),
        "/to-closed" => redirect("/closed"),
        _ => ok("Set-Cookie: a=b\r\n", "closed"),
    });
    let client = Client::default();
    let send = |path, mode, credentials| {
        let mut witness = Witness::default();
        let request = asks(&server, path, mode, credentials);
        (client.send_to(&request, &mut witness), witness.0)
    };
    let (open, seen) = send("/open", Mode::Cors, Credentials::SameOrigin);
    let open = open.unwrap();
    assert_eq!((&open.body[..], open.shape), (&b"open"[..], Shape::Shared));
    assert_eq!(seen, ["200 Shared", "open", "Content-Length"]);
    assert_eq!(open.header("x-own"), None);
    // A star is not enough for an answer with cookies.
    let (closed, seen) = send("/open", Mode::Cors, Credentials::Include);
    assert!(matches!(closed, Err(Error::Refused(_))) && seen.is_empty());
    let (mine, _) = send("/mine", Mode::Cors, Credentials::Include);
    assert_eq!(mine.unwrap().header("set-cookie"), None);
    for path in ["/closed", "/to-closed"] {
        let (closed, seen) = send(path, Mode::Cors, Credentials::Omit);
        assert!(matches!(closed, Err(Error::Refused(_))) && seen.is_empty());
        let (opaque, seen) = send(path, Mode::NoCors, Credentials::Omit);
        let opaque = opaque.unwrap();
        assert_eq!((opaque.status, opaque.shape), (0, Shape::Opaque));
        assert!(opaque.body.is_empty() && opaque.headers.is_empty() && seen.is_empty());
        // Not even where it led.
        assert_eq!(opaque.url, server.at(path));
        let (other, _) = send(path, Mode::SameOrigin, Credentials::Omit);
        assert!(matches!(other, Err(Error::Refused(_))));
    }
    for request in server.seen() {
        assert!(!request.contains("secret"), "{request}");
        let has_origin = request.contains("Origin: http://page.test\r\n");
        assert!(has_origin || !request.contains("Origin"), "{request}");
    }
}

#[test]
fn asks_before_unusual_requests() {
    let server = Server::start(|request| {
        if !request.starts_with("OPTIONS") {
            return ok("Access-Control-Allow-Origin: *\r\n", "done");
        }
        let more = match path(request) {
            "/yes" => {
                "Access-Control-Allow-Methods: PUT\r\nAccess-Control-Allow-Headers: X-A, x-b\r\n\
                 Access-Control-Max-Age: 100\r\n"
            }
            _ => "Access-Control-Allow-Headers: *\r\n",
        };
        ok(&format!("Access-Control-Allow-Origin: *\r\n{more}"), "")
    });
    let client = Client::default();
    let send = |path, method: &str, headers: &[&str]| {
        let headers = headers.iter().map(|name| (name.to_string(), "1".into()));
        let request = Request {
            method: method.into(),
            headers: headers.collect(),
            body: b"body".into(),
            ..asks(&server, path, Mode::Cors, Credentials::SameOrigin)
        };
        client.send(&request).is_ok()
    };
    assert!(send("/yes", "PUT", &["X-B", "X-A"]));
    let seen = server.seen();
    assert_eq!(seen.len(), 2);
    assert!(seen[0].contains("Access-Control-Request-Method: PUT\r\n"));
    assert!(seen[0].contains("Access-Control-Request-Headers: x-a,x-b\r\n"));
    assert!(!seen[0].contains("body") && seen[1].ends_with("body"));
    // The permission is remembered, but only for this.
    assert!(send("/yes", "PUT", &["X-A"]));
    assert_eq!(server.seen().len(), 3);
    assert!(!send("/yes", "DELETE", &[]));
    assert!(!send("/yes", "PUT", &["X-C"]));
    assert_eq!(server.seen().len(), 5);
    assert!(send("/no", "POST", &["X-C"]));
    assert!(!send("/no", "PUT", &[]));
    assert!(!send("/no", "GET", &["Authorization"]));
    // What a page may never say is left out.
    assert!(send("/yes", "POST", &["Cookie", "Sec-Fetch-Site"]));
    let last = server.seen().pop().unwrap();
    assert!(last.starts_with("POST") && !last.contains("Cookie"));
}

#[test]
fn a_script_decides_about_redirects() {
    let server = Server::start(|request| match path(request) {
        "/a" => redirect("/b"),
        _ => ok("", "b"),
    });
    let send = |redirects| {
        let mut request = asks(&server, "/a", Mode::Cors, Credentials::Include);
        request.initiator = Some(server.url.clone());
        request.top = request.initiator.clone();
        request.rules.as_mut().unwrap().redirects = redirects;
        Client::default().send(&request)
    };
    assert_eq!(send(Redirects::Follow).unwrap().shape, Shape::Basic);
    assert!(send(Redirects::Refuse).is_err());
    let moved = send(Redirects::Manual).unwrap();
    assert_eq!((moved.status, moved.shape), (0, Shape::Moved));
    assert!(moved.headers.is_empty() && moved.url.path() == "/a");
}
