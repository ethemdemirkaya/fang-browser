//! Shows how the program connects the shields with the network client.

use fang_net::{Client, Config, Error, Guard, Kind, Request, Url, Verdict};
use fang_shields::{Decision, Shields};
use std::io::{BufRead, BufReader, Write};
use std::sync::Arc;

struct ShieldGuard(Arc<Shields>);

impl Guard for ShieldGuard {
    fn check(&self, request: &Request) -> Verdict {
        let kind = match request.kind {
            Kind::Document => fang_shields::Kind::Document,
            Kind::Frame => fang_shields::Kind::Frame,
            Kind::Style => fang_shields::Kind::Style,
            Kind::Script => fang_shields::Kind::Script,
            Kind::Image => fang_shields::Kind::Image,
            Kind::Font => fang_shields::Kind::Font,
            Kind::Media => fang_shields::Kind::Media,
            Kind::Fetch => fang_shields::Kind::Fetch,
            Kind::Other => fang_shields::Kind::Other,
        };
        let decision = self.0.decide(&fang_shields::Request {
            url: &request.url,
            top: request.top.as_ref().unwrap_or(&request.url),
            source: request.initiator.as_ref(),
            kind,
            method: &request.method,
            log: self.0.log(request.page).as_deref(),
        });
        match decision {
            Decision::Allow => Verdict::Allow,
            Decision::Block => Verdict::Block,
            Decision::Replace(url) => Verdict::Replace(url),
            Decision::Guess(url) => Verdict::Try(url),
            Decision::Insecure => Verdict::Insecure,
        }
    }
}

/// Answers every request with a redirect to the tracker, except for `/page`.
fn server() -> Url {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            std::thread::spawn(move || {
                let input = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                for line in input.lines() {
                    let Ok(line) = line else { return };
                    if first.is_empty() {
                        first = line;
                    } else if line.is_empty() {
                        let answer = if first.starts_with("GET /page HTTP") {
                            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"
                        } else {
                            "HTTP/1.1 302 X\r\nLocation: http://tracker.test/\r\n\
                             Content-Length: 0\r\n\r\n"
                        };
                        stream.write_all(answer.as_bytes()).unwrap();
                        first.clear();
                    }
                }
            });
        }
    });
    Url::parse(&url).unwrap()
}

#[test]
fn guards_the_client() {
    let shields = Arc::new(Shields::default());
    shields.load(["||tracker.test^\n".to_owned()]).unwrap();
    let client = Client::new(Config {
        guard: Some(Arc::new(ShieldGuard(shields.clone()))),
        ..Config::default()
    });
    let home = server();
    let page = home.join("/page?utm_source=x").unwrap();
    let response = client.send(&Request::page(page)).unwrap();
    assert_eq!(
        (response.url.query(), &response.body[..]),
        (None, &b"ok"[..])
    );

    // The tracker hides behind a redirect.
    let top = home.join("/page").unwrap();
    let log = shields.start_page();
    let pixel = home.join("/pixel").unwrap();
    let image = Request {
        page: log.id(),
        ..Request::resource(Kind::Image, pixel, &top)
    };
    assert_eq!(client.send(&image).unwrap_err(), Error::Blocked);
    assert_eq!(log.count(), 1);
}
