//! Helpers for tests. They never touch the real profile and only talk to this computer.

use fang_net::Url;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

/// A temporary folder that is removed at the end of the test.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("fang-app-test-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // A virus scanner can still look at files that were just written.
        for _ in 0..40 {
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

const NO_ICON: &[u8] = b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

/// Serves pages on this computer until the test ends. `answer` gets the path and returns HTML,
/// or an address to redirect to if it starts with `>`. The cache may keep answers with `!` in
/// front. Nothing is at `/favicon.ico`. Returns the address without a last slash.
pub fn serve(answer: impl Fn(&str) -> String + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let answer = Arc::new(Mutex::new(answer));
    // One thread each, because the browser opens some connections before it needs them.
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let (mut stream, answer) = (stream.unwrap(), answer.clone());
            std::thread::spawn(move || {
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                    request.push(byte[0]);
                }
                let request = String::from_utf8_lossy(&request);
                let path = request.split(' ').nth(1).unwrap_or("");
                // Every page asks for this one, which would only be in the way.
                if path == "/favicon.ico" {
                    let _ = stream.write_all(NO_ICON);
                    return;
                }
                if path.is_empty() {
                    return;
                }
                let body = answer.lock().unwrap()(path);
                let (cache, body) = match body.strip_prefix('!') {
                    Some(body) => ("max-age=1000", body),
                    None => ("no-store", &*body),
                };
                let head = match body.strip_prefix('>') {
                    Some(to) => format!("302 Found\r\nLocation: {to}"),
                    None if body.starts_with("<svg") => {
                        "200 OK\r\nContent-Type: image/svg+xml".to_owned()
                    }
                    None => "200 OK\r\nContent-Type: text/html; charset=utf-8".into(),
                };
                let length = body.len();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {head}\r\nCache-Control: {cache}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                );
            });
        }
    });
    address
}

/// Answers every request with the next answer, which are pieces. Waits for a signal before
/// every piece but the first. Requests for the icon do not count.
pub fn serve_pieces(answers: Vec<Vec<Vec<u8>>>, next: Receiver<()>) -> Url {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = server.local_addr().unwrap();
    std::thread::spawn(move || {
        for pieces in answers {
            let mut stream = loop {
                let (mut stream, _) = server.accept().unwrap();
                let mut request = [0; 4096];
                let length = stream.read(&mut request).unwrap_or(0);
                // On a busy computer the client tries twice and closes the second connection.
                if length == 0 {
                    continue;
                }
                if !request[..length].starts_with(b"GET /favicon.ico ") {
                    break stream;
                }
                let _ = stream.write_all(NO_ICON);
            };
            for (index, piece) in pieces.iter().enumerate() {
                if index > 0 && next.recv().is_err() {
                    return;
                }
                stream.write_all(piece).unwrap();
            }
        }
    });
    Url::parse(&format!("http://{address}/")).unwrap()
}

/// The head of an answer and the start of its body, which will have `length` bytes.
pub fn answer(kind: &str, length: usize, body: &[u8]) -> Vec<u8> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\n\
         Connection: close\r\n\r\n"
    );
    [head.as_bytes(), body].concat()
}

/// A request that [`serve_all`] got.
pub struct Asked {
    pub method: String,
    pub path: String,
    head: String,
    pub body: String,
}

impl Asked {
    pub fn header(&self, name: &str) -> &str {
        let mut lines = self.head.lines().filter_map(|line| line.split_once(": "));
        let found = lines.find(|(known, _)| known.eq_ignore_ascii_case(name));
        found.map_or("", |(_, value)| value)
    }
}

/// Serves like [`serve`], but `answer` sees the whole request, and returns the status with all
/// headers, and the body.
pub fn serve_all(answer: impl Fn(&Asked) -> (String, String) + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let answer = Arc::new(Mutex::new(answer));
    // One thread each, as in [`serve`].
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let (mut stream, answer) = (stream.unwrap(), answer.clone());
            std::thread::spawn(move || {
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let mut words = head.split(' ').map(str::to_owned);
                let mut asked = Asked {
                    method: words.next().unwrap_or_default(),
                    path: words.next().unwrap_or_default(),
                    head,
                    body: String::new(),
                };
                let mut body = vec![0; asked.header("content-length").parse().unwrap_or(0)];
                if stream.read_exact(&mut body).is_err() {
                    return;
                }
                asked.body = String::from_utf8_lossy(&body).into_owned();
                let (head, body) = answer.lock().unwrap()(&asked);
                let length = body.len();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {head}\r\nCache-Control: no-store\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                );
            });
        }
    });
    address
}

/// Files in these folders that were changed since `since` and contain one of the words, as UTF-8
/// or as UTF-16. Folders inside are searched too.
pub fn traces(folders: &[&Path], since: SystemTime, words: &[&str]) -> Vec<PathBuf> {
    let wide = |word: &&str| word.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let plain = words.iter().map(|word| word.as_bytes().to_vec());
    let words: Vec<Vec<u8>> = plain.chain(words.iter().map(wide)).collect();
    let mut folders: Vec<_> = folders.iter().map(|folder| folder.to_path_buf()).collect();
    let mut found = Vec::new();
    while let Some(folder) = folders.pop() {
        // Other programs delete and lock things in the folder for temporary files.
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            let Ok(about) = entry.metadata() else {
                continue;
            };
            if about.is_dir() {
                folders.push(path);
            } else if about.modified().is_ok_and(|time| time >= since)
                && let Ok(bytes) = std::fs::read(&path)
            {
                let has = |word: &Vec<u8>| bytes.windows(word.len()).any(|part| part == word);
                if words.iter().any(has) {
                    found.push(path);
                }
            }
        }
    }
    found
}
