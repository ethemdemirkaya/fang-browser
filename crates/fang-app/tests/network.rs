//! The real program with a proxy from its profile. No window is needed.

use fang_store::{Store, keys};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

#[test]
fn the_proxy_gets_everything() {
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = proxy.local_addr().unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    std::thread::spawn(move || {
        for stream in proxy.incoming() {
            let (mut stream, mut head, mut byte) = (stream.unwrap(), Vec::new(), [0]);
            while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                head.push(byte[0]);
            }
            let head = String::from_utf8(head).unwrap();
            let secure = head.starts_with("CONNECT");
            seen.lock().unwrap().push(head);
            let page = "<body style='background:#00ff00'><img src=/a.png>";
            // Nobody has a certificate for that name, so https goes no further.
            let _ = match secure {
                true => write!(stream, "HTTP/1.1 502 No\r\n\r\n"),
                false => write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{page}",
                    page.len()
                ),
            };
        }
    });
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("proxy");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut store = Store::open(&dir).unwrap().store;
    store.set_setting(&keys::PROXY, &"own".into()).unwrap();
    let server = address.to_string();
    store.set_setting(&keys::PROXY_SERVER, &server).unwrap();
    drop(store);
    let load = |address: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_fang"))
            .arg("--profile-dir")
            .arg(&dir)
            .arg("--screenshot")
            .arg(dir.join("page.png"))
            .arg(address)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    // A name that exists nowhere. The shields try https first.
    load("http://name.invalid/x");
    let asked = asked.lock().unwrap();
    let starts = |start: &str| asked.iter().any(|head| head.starts_with(start));
    assert!(starts("GET http://name.invalid/x HTTP/1.1"), "{asked:?}");
    assert!(
        starts("GET http://name.invalid/a.png HTTP/1.1"),
        "{asked:?}"
    );
    assert!(starts("CONNECT name.invalid:443 HTTP/1.1"), "{asked:?}");
}
