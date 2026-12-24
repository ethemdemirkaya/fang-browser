//! The real program with real page processes.

use fang_sandbox::message::{FromPage, ToPage, VERSION};
use fang_sandbox::{Mode, start};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;

const FANG: &str = env!("CARGO_BIN_EXE_fang");

/// Saves a picture of a green page with text and a red SVG picture.
fn screenshot(options: &[&str], name: &str) -> (png::OutputInfo, Vec<u8>) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = server.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let mut request = [0; 4096];
            let length = stream.read(&mut request).unwrap();
            let (kind, body) = if request[..length].starts_with(b"GET /red.svg") {
                let picture = "<svg xmlns='http://www.w3.org/2000/svg' width='50' height='50'>\
                               <rect width='50' height='50' fill='#ff0000'/></svg>";
                ("image/svg+xml", picture)
            } else {
                let page = "<body style='margin:0;background:#00ff00'>\
                            <img src=red.svg style='display:block'><p>text ışık \u{2603} \u{1f600}\
                            <p style='font:italic bold 20px Georgia'>\u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{65e5}\u{672c} Ghi";
                ("text/html; charset=utf-8", page)
            };
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    let file: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_file(&file);
    let output = Command::new(FANG)
        .args(options)
        .arg("--screenshot")
        .args([&file, Path::new(&format!("http://{address}/"))])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let picture = std::io::BufReader::new(std::fs::File::open(&file).unwrap());
    let mut reader = png::Decoder::new(picture).read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    (info, pixels)
}

#[test]
fn saves_the_same_picture_with_and_without_rights() {
    let (info, locked) = screenshot(&[], "locked.png");
    let at = |x: usize, y: usize| {
        let start = y * info.line_size + x * 3;
        <[u8; 3]>::try_from(&locked[start..start + 3]).unwrap()
    };
    assert_eq!((info.width, info.height), (1000, 700));
    assert_eq!((at(10, 10), at(900, 600)), ([255, 0, 0], [0, 255, 0]));
    assert!(locked.chunks(3).any(|pixel| pixel == [0, 0, 0]), "no text");
    let is_yellow = |pixel: &[u8]| pixel[0] > 200 && pixel[1] > 150 && pixel[2] < 100;
    assert!(locked.chunks(3).any(is_yellow), "no emoji");
    // Without rights, the fonts come from the browser process.
    let (_, open) = screenshot(&["--no-sandbox"], "open.png");
    assert!(locked == open);
}

#[test]
fn a_page_process_ends_when_messages_are_broken() {
    let mut page = start(Path::new(FANG), "--page-process", Mode::Locked).unwrap();
    // It only says this after it has looked that nothing can be opened any more.
    let hello = FromPage::Hello { version: VERSION };
    assert_eq!(FromPage::receive(&mut page.from).unwrap(), hello);
    ToPage::Rest.send(&mut page.to).unwrap();
    page.to.write_all(&[1, 0, 0, 0, 99]).unwrap();
    assert!(FromPage::receive(&mut page.from).is_err());
}

#[test]
fn does_not_run_as_a_page_process_with_rights() {
    // Without the restrictions around it, it must refuse to work.
    let output = Command::new(FANG)
        .args(["--page-process", "4", "8"])
        .output();
    assert!(!output.unwrap().status.success());
}

#[test]
fn filter_lists_are_read_without_rights() {
    let filter = |list: &[u8]| {
        let mut filter = start(Path::new(FANG), "--filter-process", Mode::Locked).unwrap();
        let mut hello = [0; 8];
        filter.from.read_exact(&mut hello).unwrap();
        assert_eq!(&hello, b"filters1");
        let length = u32::try_from(list.len()).unwrap().to_le_bytes();
        let message = [&length, list, &u32::MAX.to_le_bytes()].concat();
        filter.to.write_all(&message).unwrap();
        let mut answer = Vec::new();
        // It ends after its answer.
        filter.from.read_to_end(&mut answer).unwrap();
        answer
    };
    let rules = filter(b"[Adblock Plus 2.0]\n||ads.test^\na.test##.ad\n");
    let (length, rules) = rules.split_at(4);
    assert_eq!(length, u32::try_from(rules.len()).unwrap().to_le_bytes());
    assert!(!rules.is_empty());
    assert!(filter(b"\xff\xfe").is_empty(), "not a text");
}
