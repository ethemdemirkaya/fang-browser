//! Downloads from a server on this computer that does everything wrong.

use super::*;
use crate::test::TempDir;
use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver as Events};

const LONG: Duration = Duration::from_secs(20);

/// What the server does with one request.
struct Reply {
    head: String,
    body: Vec<u8>,
    /// Keeps the connection open without saying more.
    hangs: bool,
}

fn reply(status: &str, headers: &str, length: usize, body: &[u8]) -> Reply {
    Reply {
        head: format!(
            "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n{headers}\r\n"
        ),
        body: body.to_vec(),
        hangs: false,
    }
}

/// Answers the requests one after the other. Returns the address and the requests.
fn serve(replies: Vec<Reply>) -> (Url, Events<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/file.bin", listener.local_addr().unwrap());
    let (send, seen) = mpsc::channel();
    std::thread::spawn(move || {
        let mut open: Vec<TcpStream> = Vec::new();
        for reply in replies {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                request.push(byte[0]);
            }
            let _ = send.send(String::from_utf8(request).unwrap());
            stream.write_all(reply.head.as_bytes()).unwrap();
            stream.write_all(&reply.body).unwrap();
            if reply.hangs {
                open.push(stream);
            }
        }
        // Until the test ends.
        std::thread::sleep(LONG);
    });
    (Url::parse(&url).unwrap(), seen)
}

struct Test {
    dir: TempDir,
    loader: &'static Loader,
    news: Events<News>,
    transfer: Arc<Transfer>,
}

impl Test {
    fn new(url: Url, ask: bool) -> Self {
        let dir = TempDir::new();
        let wanted = Wanted {
            url,
            source: None,
            name: None,
            picture: false,
            log: None,
        };
        Self::start(dir, wanted, ask)
    }

    fn start(dir: TempDir, wanted: Wanted, ask: bool) -> Self {
        let loader = Box::leak(Box::new(Loader::new()));
        let (send, news) = mpsc::channel();
        let starter = Starter {
            folder: dir.path().join("files"),
            ask,
            send: Arc::new(move |news| {
                let _ = send.send(news);
            }),
        };
        Transfer::start(starter, wanted, loader);
        let Ok(News::New { transfer, .. }) = news.recv_timeout(LONG) else {
            panic!("no download");
        };
        Self {
            dir,
            loader,
            news,
            transfer,
        }
    }

    /// Waits until the thread has nothing more to do, or `done` is true.
    fn until(&self, done: impl Fn(&Info) -> bool) -> Info {
        loop {
            let info = self.transfer.now();
            if done(&info) {
                return info;
            }
            let _ = self.news.recv_timeout(Duration::from_millis(20));
        }
    }

    fn end(&self) -> Info {
        self.until(|info| !info.busy && info.stage != Stage::Running)
    }

    fn files(&self) -> Vec<String> {
        let list = std::fs::read_dir(self.dir.path().join("files")).unwrap();
        let mut names: Vec<_> = list
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn content(&self) -> Vec<u8> {
        std::fs::read(self.transfer.now().path).unwrap()
    }
}

const TAG: &str = "ETag: \"one\"\r\n";

/// The rest of ten digits after the first four.
fn rest(range: &str, tag: &str, body: &[u8]) -> Reply {
    let headers = format!("Content-Range: bytes {range}\r\nETag: {tag}\r\n");
    reply("206 Partial Content", &headers, body.len(), body)
}

#[test]
fn saves_a_file_with_its_mark() {
    let header = "Content-Disposition: attachment; filename=\"../../a\u{202e}.txt\"\r\n";
    let (url, seen) = serve(vec![reply("200 OK", header, 10, b"0123456789")]);
    let test = Test::new(url, false);
    let info = test.end();
    assert_eq!((info.stage, info.total), (Stage::Done, Some(10)));
    assert_eq!(test.files(), ["a.txt"]);
    assert_eq!(test.content(), b"0123456789");
    assert!(file::is_marked(&info.path));
    let request = seen.recv().unwrap();
    assert!(request.contains("Accept-Encoding: identity\r\n"));
    assert!(!request.contains("Range"));
}

#[test]
fn asks_only_for_the_rest() {
    let mut second = rest("4-9/10", "\"one\"", b"45");
    second.head = second
        .head
        .replace("Content-Length: 2", "Content-Length: 6");
    let (url, seen) = serve(vec![
        reply("200 OK", TAG, 10, b"0123"),
        second,
        rest("6-9/10", "\"one\"", b"6789"),
    ]);
    let test = Test::new(url, false);
    assert_eq!(test.end().stage, Stage::Done);
    assert_eq!(test.content(), b"0123456789");
    let requests: Vec<_> = seen.try_iter().collect();
    assert!(!requests[0].contains("Range"));
    assert!(requests[1].contains("Range: bytes=4-\r\nIf-Range: \"one\"\r\n"));
    assert!(requests[2].contains("Range: bytes=6-\r\n"));
}

#[test]
fn never_mixes_two_files() {
    // The first answers of the rest all belong to something else.
    for (name, wrong) in [
        ("tag", rest("4-9/10", "\"two\"", b"XXXXXX")),
        ("start", rest("3-9/10", "\"one\"", b"XXXXXXX")),
        ("length", rest("4-10/11", "\"one\"", b"XXXXXXX")),
        ("end", rest("4-8/10", "\"one\"", b"XXXXX")),
        ("no range", reply("206 Partial Content", TAG, 6, b"XXXXXX")),
        ("packed", {
            let mut reply = rest("4-9/10", "\"one\"", b"XXXXXX");
            reply.head = reply.head.replace("ETag", "Content-Encoding: gzip\r\nETag");
            reply
        }),
        ("too far", reply("416 Range Not Satisfiable", "", 0, b"")),
    ] {
        let (url, seen) = serve(vec![
            reply("200 OK", TAG, 10, b"0123"),
            wrong,
            reply("200 OK", TAG, 10, b"abcdefghij"),
        ]);
        let test = Test::new(url, false);
        assert_eq!(test.end().stage, Stage::Done, "{name}");
        assert_eq!(test.content(), b"abcdefghij", "{name}");
        let last = seen.try_iter().last().unwrap();
        assert!(!last.contains("Range"), "{name}");
    }
}

#[test]
fn starts_again_when_the_file_has_changed() {
    let (url, _seen) = serve(vec![
        reply("200 OK", TAG, 10, b"0123"),
        reply("200 OK", "ETag: \"two\"\r\n", 5, b"other"),
    ]);
    let test = Test::new(url, false);
    let info = test.end();
    assert_eq!((info.stage, info.total), (Stage::Done, Some(5)));
    assert_eq!(test.content(), b"other");
}

#[test]
fn asks_for_everything_without_a_strong_validator() {
    let (url, seen) = serve(vec![
        reply("200 OK", "ETag: W/\"one\"\r\n", 10, b"0123"),
        reply("200 OK", "", 10, b"0123456789"),
    ]);
    let test = Test::new(url, false);
    assert_eq!(test.end().stage, Stage::Done);
    assert_eq!(test.content(), b"0123456789");
    assert!(seen.try_iter().all(|request| !request.contains("Range")));
}

#[test]
fn gives_up_on_servers_that_never_fit() {
    let wrong = || rest("0-9/10", "\"one\"", b"0123456789");
    let start = || reply("200 OK", TAG, 10, b"0123");
    let (url, _seen) = serve(vec![start(), wrong(), start(), wrong(), start(), wrong()]);
    let test = Test::new(url, false);
    assert_eq!(test.end().stage, Stage::Failed(Reason::Network));
    assert_eq!(test.files(), ["file.bin.fangdownload"]);
}

#[test]
fn pauses_and_goes_on() {
    let mut first = reply("200 OK", TAG, 10, b"0123");
    first.hangs = true;
    let (url, seen) = serve(vec![first, rest("4-9/10", "\"one\"", b"456789")]);
    let test = Test::new(url, false);
    test.until(|info| info.received == 4);
    test.transfer.pause();
    // Quickly after each other, while the first thread is still ending.
    test.transfer.resume(test.loader);
    test.transfer.pause();
    let info = test.until(|info| !info.busy);
    assert_eq!((info.stage, info.safe), (Stage::Paused, 4));
    assert_eq!(test.files(), ["file.bin.fangdownload"]);
    test.transfer.resume(test.loader);
    assert_eq!(test.end().stage, Stage::Done);
    assert_eq!(test.content(), b"0123456789");
    assert_eq!(seen.try_iter().count(), 2);
}

#[test]
fn goes_on_after_a_restart() {
    let mut first = reply("200 OK", TAG, 10, b"0123");
    first.hangs = true;
    let (url, seen) = serve(vec![first, rest("4-9/10", "\"one\"", b"456789")]);
    let test = Test::new(url, false);
    test.until(|info| info.received == 4);
    test.transfer.stop();
    let saved = test.transfer.now().saved(7);
    assert_eq!((saved.state, saved.received), (DownloadState::Running, 4));
    // More was written than was noted. Nobody knows if it is right.
    let own = file::unfinished(&saved.path);
    std::fs::write(&own, b"0123garbage").unwrap();
    let starter = test.transfer.starter.clone();
    let again = Transfer::restored(starter, saved, test.loader).unwrap();
    assert_eq!(again.now().stage, Stage::Paused);
    let test = Test {
        transfer: again,
        ..test
    };
    test.transfer.resume(test.loader);
    assert_eq!(test.end().stage, Stage::Done);
    assert_eq!(test.content(), b"0123456789");
    assert!(file::is_marked(&test.transfer.now().path));
    assert_eq!(seen.try_iter().count(), 2);
}

#[test]
fn starts_again_if_the_unfinished_file_is_gone() {
    let mut first = reply("200 OK", TAG, 10, b"0123");
    first.hangs = true;
    let (url, _seen) = serve(vec![
        first,
        rest("4-9/10", "\"one\"", b"456789"),
        reply("200 OK", TAG, 10, b"0123456789"),
    ]);
    let test = Test::new(url, false);
    test.until(|info| info.received == 4);
    test.transfer.pause();
    let info = test.until(|info| !info.busy);
    file::discard(&info.path);
    test.transfer.resume(test.loader);
    assert_eq!(test.end().stage, Stage::Done);
    assert_eq!(test.content(), b"0123456789");
}

#[test]
fn deletes_what_was_canceled() {
    let mut first = reply("200 OK", TAG, 10, b"0123");
    first.hangs = true;
    let (url, _seen) = serve(vec![first, reply("200 OK", TAG, 10, b"0123456789")]);
    let test = Test::new(url, false);
    test.until(|info| info.received == 4);
    test.transfer.cancel();
    test.until(|info| !info.busy && test.files().is_empty() && info.stage == Stage::Canceled);
    // It can be started again, and then it starts at zero.
    test.transfer.resume(test.loader);
    assert_eq!(test.end().stage, Stage::Done);
    assert_eq!(test.files(), ["file.bin"]);
}

#[test]
fn asks_before_it_keeps_a_program() {
    for (name, keep) in [("a.pdf.exe", true), ("run.lnk", false)] {
        let header = format!("Content-Disposition: attachment; filename=\"{name}\"\r\n");
        let (url, _seen) = serve(vec![reply("200 OK", &header, 2, b"MZ")]);
        let test = Test::new(url, false);
        let info = test.end();
        assert_eq!((info.stage, info.is_dangerous()), (Stage::Asks, true));
        assert_eq!(test.files(), [format!("{name}.fangdownload")]);
        // The question is still there after a restart.
        let saved = info.saved(1);
        let again = Transfer::restored(test.transfer.starter.clone(), saved, test.loader);
        assert_eq!(again.unwrap().now().stage, Stage::Asks);
        if keep {
            test.transfer.keep();
            assert_eq!(test.end().stage, Stage::Done);
            assert_eq!(test.files(), [name]);
        } else {
            test.transfer.cancel();
            test.until(|info| !info.busy && test.files().is_empty());
        }
    }
}

#[test]
fn asks_about_files_that_came_without_protection() {
    let (url, _seen) = serve(vec![reply("200 OK", "", 1, b"x")]);
    let wanted = Wanted {
        url,
        source: Some(Url::parse("https://bank.test/").unwrap()),
        name: Some("../rapor.txt".into()),
        picture: false,
        log: None,
    };
    let test = Test::start(TempDir::new(), wanted, false);
    let info = test.end();
    assert_eq!((info.stage, info.is_insecure()), (Stage::Asks, true));
    assert_eq!(info.name(), "rapor.txt");
}

#[test]
fn waits_for_the_place_that_the_person_chooses() {
    let (url, _seen) = serve(vec![reply("200 OK", "", 1, b"x")]);
    let test = Test::new(url, true);
    let info = test.until(|info| info.complete && !info.busy);
    assert_eq!((info.stage, info.choosing), (Stage::Running, true));
    let place = test.dir.path().join("elsewhere.txt");
    std::fs::write(&place, "old").unwrap();
    test.transfer.choose(Some(place.clone()));
    let info = test.end();
    assert_eq!(info.path, test.dir.path().join("elsewhere (1).txt"));
    assert_eq!(std::fs::read(place).unwrap(), b"old");
    assert!(test.files().is_empty());

    let (url, _seen) = serve(vec![reply("200 OK", "", 1, b"x")]);
    let test = Test::new(url, true);
    test.until(|info| info.complete);
    test.transfer.choose(None);
    test.until(|info| info.stage == Stage::Canceled && !info.busy && test.files().is_empty());
}

#[test]
fn explains_failures() {
    for (reply, reason) in [
        (reply("404 Not Found", "", 5, b"sorry"), Reason::Server(404)),
        (reply("200 OK", "", 1 << 60, b"x"), Reason::Full),
    ] {
        let (url, _seen) = serve(vec![reply]);
        assert_eq!(Test::new(url, false).end().stage, Stage::Failed(reason));
    }
    // The folder is a file.
    let (url, _seen) = serve(vec![reply("200 OK", "", 1, b"x")]);
    let dir = TempDir::new();
    std::fs::write(dir.path().join("files"), "").unwrap();
    let wanted = Wanted {
        url,
        source: None,
        name: None,
        picture: false,
        log: None,
    };
    let stage = Test::start(dir, wanted, false).end().stage;
    assert_eq!(stage, Stage::Failed(Reason::Disk));
    let full = io::Error::from(io::ErrorKind::StorageFull);
    assert_eq!(super::reason(&full), Reason::Full);
}

#[test]
fn reads_ranges() {
    for (text, wanted) in [
        ("bytes 5-9/10", Some((5, 9, 10))),
        ("bytes 5-9/*", None),
        ("bytes 9-5/10", None),
        ("bytes 5-10/10", None),
        ("5-9/10", None),
        ("bytes */10", None),
        ("bytes 5-99999999999999999999/10", None),
    ] {
        assert_eq!(content_range(text), wanted, "{text}");
    }
}
