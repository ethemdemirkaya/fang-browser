use super::*;
use crate::test::{answer, serve_all, serve_pieces};
use fang_sandbox::forms::Key;
use std::net::TcpListener;
use std::sync::mpsc::Receiver;

const LOOK: Look = Look {
    width: 300.0,
    height: 200.0,
    scroll: 0.0,
    scale: 1.0,
    pointer: None,
};
const SIZE: (u32, u32) = (300, 200);
const LONG: Duration = Duration::from_secs(20);

fn pipes() -> (
    io::PipeReader,
    io::PipeWriter,
    io::PipeReader,
    io::PipeWriter,
) {
    let ((page_reads, to), (from, page_writes)) = (io::pipe().unwrap(), io::pipe().unwrap());
    (page_reads, to, from, page_writes)
}

/// The real page code, but as a thread. The process itself is tested in `fang-sandbox`, and
/// both together in `tests/sandboxed.rs`.
pub fn thread() -> io::Result<Connection> {
    let (page_reads, to, from, page_writes) = pipes();
    std::thread::spawn(move || renderer::run(page_reads, page_writes));
    Ok(Connection {
        process: None,
        to: Box::new(to),
        from: Box::new(from),
    })
}

fn serve_one(kind: &str, body: &[u8]) -> Url {
    let (_, never) = mpsc::channel();
    serve_pieces(vec![vec![answer(kind, body.len(), body)]], never)
}

struct Test {
    loading: Option<Loading>,
    events: Receiver<Event>,
    page: Option<Box<Loaded>>,
}

impl Test {
    fn new(connect: Connect, url: Url) -> Self {
        Self::with_rules(connect, url, "||x.test^")
    }

    fn with_rules(connect: Connect, url: Url, rules: &str) -> Self {
        let loader = Box::leak(Box::new(Loader::with_rules(rules)));
        let (send, events) = mpsc::channel();
        let notify: Notify = Arc::new(move |event| {
            let _ = send.send(event);
        });
        let order = Order {
            url,
            from: None,
            post: None,
            secret: false,
            reload: Reload::Nothing,
            look: LOOK,
            icon: None,
            starter: None,
            steps: 1,
            state: None,
            area: Arc::default(),
        };
        Self {
            loading: Some(load_with(loader, connect, 7, order, notify)),
            events,
            page: None,
        }
    }

    /// Handles events until `done`.
    fn until(&mut self, done: impl Fn(&Loaded) -> bool) -> &mut Loaded {
        while !self.page.as_deref().is_some_and(&done) {
            match self.events.recv_timeout(LONG).expect("no news") {
                Event::Page(id, page) => {
                    assert_eq!(id, 7);
                    assert!(self.page.is_none(), "reported twice");
                    self.page = Some(page);
                }
                Event::News(id) => {
                    assert_eq!(id, 7);
                    self.page.as_mut().expect("news before the page").update();
                }
            }
        }
        self.page.as_mut().unwrap()
    }

    fn complete(&mut self) -> &mut Loaded {
        self.until(|page| page.complete)
    }
}

fn pixels(page: &mut Loaded, look: Look) -> Vec<u32> {
    page.show(look, SIZE, LONG);
    let mut pixels = vec![0; (SIZE.0 * SIZE.1) as usize];
    assert!(page.copy_to(&mut pixels, SIZE.0 as usize));
    pixels
}

fn html(body: &str) -> Test {
    Test::new(thread, serve_one("text/html", body.as_bytes()))
}

#[test]
fn shows_a_page() {
    let body = "<title>I\u{15f}\u{131}k\n1</title><style>body{margin:0;background:#00ff00}\
                div{height:1000px}</style><a href='/x?y'>link</a><div></div>";
    let mut test = html(body);
    let page = test.complete();
    assert_eq!((&*page.title, &page.problem), ("Işık 1", &None));
    assert!(page.height > 1000.0 && page.height < 1100.0);
    assert_eq!(pixels(page, LOOK)[60_000 - 1], 0x00ff00);
    let look = Look {
        pointer: Some((5.0, 5.0)),
        ..LOOK
    };
    page.show(look, SIZE, LONG);
    assert!(page.link.as_ref().unwrap().as_str().ends_with("/x?y"));
    // The pointer stays, but the page moves under it.
    let look = Look {
        scroll: 500.0,
        ..look
    };
    page.show(look, SIZE, LONG);
    assert_eq!(page.link, None);
    // In the background it gives its pixels back, and makes them again.
    page.rest();
    assert!(!page.copy_to(&mut [], 1));
    assert_eq!(pixels(page, LOOK)[60_000 - 1], 0x00ff00);
}

/// Scrolling moves the pixels that are there and paints only the rest. That must look like
/// painting everything.
#[test]
fn moves_the_same_pixels_that_it_would_paint() {
    // Gradients, corners and shadows cross the edge between the old and the new rows.
    check_moved_pixels(
        "p:nth-child(4n){background:linear-gradient(30deg,red,blue);border-radius:9px;\
         box-shadow:2px 3px 5px rgba(0,0,0,.5)}p:nth-child(5n){opacity:.5}",
    );
    // This does not move with the page.
    check_moved_pixels(
        "body{background:url(data:image/gif;base64,R0lGODdhAQABAIAAAP8AAAAAACwAAAAAAQABAAACAkQBADs=)\
         no-repeat fixed 9px 20px/30px 40px}",
    );
}

fn check_moved_pixels(css: &str) {
    let line = "<p>Yaz\u{131} \u{11f}\u{fc}zel<input value=x><textarea>a b\nc</textarea><button>ok</button>\
        <img src='data:image/gif;base64,R0lGODdhAQABAIAAAP8AAAAAACwAAAAAAQABAAACAkQBADs='><hr>";
    let body = format!(
        "<meta charset=utf-8><style>body{{margin:0;background:#eef}}p{{margin:.3px;font:15px/22.5px serif;\
         border-bottom:.4px solid red}}p:nth-child(3n){{background:rgba(0,99,0,.4);font-size:27px}}\
         img{{width:33px;height:41.5px}}{css}</style>{}",
        line.repeat(40)
    );
    let mut test = html(&body);
    let page = test.until(|page| page.complete && page.waiting == 0);
    for scale in [1.0, 1.25, 1.5] {
        let look = |scroll| Look {
            scroll,
            scale,
            ..LOOK
        };
        pixels(page, look(0.0));
        for scroll in [1.0, 7.4, 30.5, 90.0, 89.0, 60.3, 61.0, 700.0, 640.2, 0.0] {
            let moved = pixels(page, look(scroll));
            page.rest();
            let whole = pixels(page, look(scroll));
            let wrong = moved.iter().zip(&whole).position(|(a, b)| a != b);
            let row = wrong.map(|at| at / SIZE.0 as usize);
            assert_eq!(row, None, "scroll {scroll}, scale {scale}");
        }
    }
}

/// A selection that changes, also while the page moves under the mouse, must not leave old
/// pixels behind.
#[test]
fn a_selection_moves_with_the_page() {
    let line = "<p style='margin:.3px;font:15px/22.5px serif'>one <b>two</b> three four</p>";
    let mut test = html(&format!("<body style=margin:0>{}", line.repeat(60)));
    let page = test.complete();
    let (x, y) = (120.0, 150.0);
    let select_all = Input::Key {
        key: Key::SelectAll,
        shift: false,
        control: true,
    };
    let press = |x, y| Input::Press {
        x,
        y,
        clicks: 1,
        shift: false,
    };
    let control = false;
    let steps = [
        (vec![press(5.0, 5.0), Input::Drag { x, y }], 0.0),
        (vec![], 30.4),
        (vec![], 75.0),
        (vec![Input::Drag { x, y: 20.0 }], 75.0),
        (vec![], 41.3),
        (vec![Input::Release { x, y, control }], 60.0),
        (vec![], 90.7),
        (vec![select_all], 90.7),
        (vec![], 50.0),
        (vec![press(5.0, 5.0)], 50.0),
        (vec![], 33.0),
    ];
    for scale in [1.0, 1.25, 1.5] {
        let look = |scroll| Look {
            scroll,
            scale,
            ..LOOK
        };
        let plain = pixels(page, look(0.0));
        for (step, (inputs, scroll)) in steps.iter().enumerate() {
            for input in inputs {
                page.input(input.clone());
            }
            let moved = pixels(page, look(*scroll));
            assert!(step > 0 || moved != plain, "nothing is selected");
            page.rest();
            let whole = pixels(page, look(*scroll));
            assert!(moved == whole, "step {step}, scale {scale}");
        }
    }
}

#[test]
fn finds_and_marks_text() {
    let body = "<body style=margin:0>one<div style=height:3000px></div>One<p>one";
    let mut test = html(body);
    let page = test.complete();
    let has = |page: &mut Loaded, scroll, color| {
        let pixels = pixels(page, Look { scroll, ..LOOK });
        pixels.contains(&color)
    };
    let (current, other) = (0xff9632, 0xffeb3b);
    page.find("ONE", false, Go::From(500.0), true);
    assert!(has(page, 0.0, other));
    // The answer comes before the pixels.
    assert_eq!((page.found.count, page.found.at), (3, 1));
    let (y, height) = page.jump.take().unwrap();
    assert!(y > 3000.0 && height > 10.0);
    assert!(has(page, y, current));
    // Another width keeps the match, but nobody is taken there again.
    let look = Look {
        width: 100.0,
        ..LOOK
    };
    page.show(look, SIZE, LONG);
    assert_eq!((page.found.at, page.jump), (1, None));
    page.find("one", true, Go::To(9), false);
    assert!(has(page, 0.0, other));
    assert_eq!((page.found.count, page.found.at), (2, 1));
    page.find("", false, Go::To(0), false);
    assert!(!has(page, 0.0, other));
    assert_eq!(page.found, Found::default());
}

#[test]
fn opens_only_web_links() {
    for (href, opens) in [
        ("//b.test/", true),
        ("javascript:alert(1)", false),
        ("file:///C:/", false),
        ("data:text/html,x", false),
    ] {
        let mut test = html(&format!("<body style=margin:0><a href='{href}'>link</a>"));
        let page = test.complete();
        let look = Look {
            pointer: Some((5.0, 5.0)),
            ..LOOK
        };
        page.show(look, SIZE, LONG);
        assert_eq!(page.link.is_some(), opens, "{href}");
    }
}

/// A green page of 5000 pixels, in two parts.
const FIRST: &str = "<title>Part</title><body style='margin:0;background:#00ff00'><p>one</p>\
                     <div style=height:4000px></div>";
const SECOND: &str = "<div style=height:1000px></div><p>two";

#[test]
fn shows_a_page_before_all_of_it_is_there() {
    let (go, next) = mpsc::channel();
    let length = FIRST.len() + SECOND.len();
    let first = answer("text/html", length, FIRST.as_bytes());
    let url = serve_pieces(vec![vec![first, SECOND.as_bytes().to_vec()]], next);
    let mut test = Test::new(thread, url);
    let page = test.until(|_| true);
    assert!(!page.complete);
    assert_eq!(page.title, "Part");
    let height = page.height;
    // Scrolled down while more arrives.
    let look = Look {
        scroll: 3000.0,
        ..LOOK
    };
    assert_eq!(pixels(page, look)[0], 0x00ff00);
    go.send(()).unwrap();
    let page = test.complete();
    assert!(page.height >= height + 1000.0);
    assert_eq!(page.problem, None);
    assert_eq!(pixels(page, look)[0], 0x00ff00);
}

#[test]
fn keeps_the_visible_part_when_the_connection_breaks() {
    let (go, next) = mpsc::channel();
    let first = answer("text/html", FIRST.len() + 100, FIRST.as_bytes());
    let url = serve_pieces(vec![vec![first, Vec::new()]], next);
    let mut test = Test::new(thread, url);
    test.until(|_| true);
    drop(go);
    let page = test.complete();
    assert_eq!((&*page.title, &page.problem), ("Part", &None));
}

#[test]
fn keeps_the_visible_part_when_the_person_stops_loading() {
    let (_go, next) = mpsc::channel();
    let first = answer("text/html", FIRST.len() + 100, FIRST.as_bytes());
    let mut test = Test::new(thread, serve_pieces(vec![vec![first, Vec::new()]], next));
    test.until(|_| true);
    test.loading = None;
    assert_eq!(test.complete().problem, None);
}

#[test]
fn loads_files_through_the_browser_process() {
    const GIF: &[u8] =
        b"GIF87a\x01\0\x01\0\x80\0\0\xff\0\0\0\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";
    let page = b"<link rel=stylesheet href=style.css><img src=red.gif width=300 height=200>";
    let css = b"body{margin:0}";
    let (_, never) = mpsc::channel();
    let answers = vec![
        vec![answer("text/html", page.len(), page)],
        vec![answer("text/css", css.len(), css)],
        vec![answer("image/gif", GIF.len(), GIF)],
    ];
    let mut test = Test::new(thread, serve_pieces(answers, never));
    let page = test.complete();
    page.show(LOOK, SIZE, LONG);
    assert_eq!(page.waiting, 1);
    // The page tells when its pictures are there.
    loop {
        let page = test.page.as_mut().unwrap();
        if pixels(page, LOOK)[0] == 0xff0000 {
            assert_eq!(page.waiting, 0);
            break;
        }
        test.events.recv_timeout(LONG).expect("no picture");
    }
}

#[test]
fn gets_the_icon_as_pixels_and_only_once() {
    const SVG: &str = "<svg xmlns='http://www.w3.org/2000/svg' width='99' height='99'>\
                       <rect width='99' height='99' fill='%23f00'/></svg>";
    let icon = |test: &mut Test| {
        test.complete();
        let icon = test.until(|page| page.icon.is_some()).icon.take();
        icon.unwrap()
    };
    let page = format!("<link rel=icon href=\"data:image/svg+xml,{SVG}\"><p>x");
    let inside = icon(&mut html(&page));
    assert_eq!(inside.url, None);
    let picture = inside.picture.unwrap();
    assert_eq!((picture.width, picture.height), (32, 32));
    assert_eq!(picture.pixels, [255, 0, 0, 255].repeat(32 * 32));

    // There is nothing at the usual place.
    let missing = icon(&mut html("<p>x"));
    assert!(missing.url.unwrap().as_str().ends_with("/favicon.ico"));
    assert_eq!(missing.picture, None);
}

#[test]
fn shows_text_before_its_font_arrives() {
    let (go, next) = mpsc::channel();
    let page = b"<style>@font-face{font-family:x;src:url(no.woff2),url(arialbd.ttf)}\
                 body{margin:0}span{font:50px x;background:#00ff00}</style><span>iiii</span>";
    let windows = std::env::var_os("SystemRoot").unwrap();
    let font = std::path::Path::new(&windows).join("Fonts\\arialbd.ttf");
    let font = std::fs::read(font).unwrap();
    let head = answer("text/plain", font.len(), b"");
    let answers = vec![
        vec![answer("text/html", page.len(), page)],
        vec![answer("text/html", 9, b"not a font")],
        vec![head, font],
    ];
    let mut test = Test::new(thread, serve_pieces(answers, next));
    let green = |test: &mut Test| {
        let pixels = pixels(test.page.as_mut().unwrap(), LOOK);
        let row = &pixels[45 * SIZE.0 as usize..][..SIZE.0 as usize];
        row.iter().rposition(|pixel| *pixel == 0x00ff00)
    };
    test.complete();
    let before = green(&mut test).unwrap();
    assert!(test.page.as_ref().unwrap().waiting > 0);
    // After the first address failed, the page asks for the second one.
    go.send(()).unwrap();
    while test.page.as_ref().unwrap().waiting > 0 {
        test.events.recv_timeout(LONG).expect("no font");
        test.page.as_mut().unwrap().update();
        green(&mut test);
    }
    assert!(green(&mut test).unwrap() > before);
}

#[test]
fn hides_empty_ad_places() {
    let body = "<style>*{margin:0}p{height:100px}</style>\
                <p>text<p class='ad-box x'>ad<p id=banner>ad<p class=other>more";
    for (rules, height) in [
        ("||x.test^", 400.0),
        ("##.ad-box\n127.0.0.1###banner", 200.0),
        ("##.ad-box\n127.0.0.1#@#.ad-box", 400.0),
    ] {
        let url = serve_one("text/html", body.as_bytes());
        let mut test = Test::with_rules(thread, url, rules);
        assert_eq!(test.complete().height, height, "{rules}");
    }
}

#[test]
fn shows_text_but_not_other_files() {
    let mut test = Test::new(thread, serve_one("text/plain", b"<title>x</title>&amp;"));
    let page = test.complete();
    assert_eq!((&*page.title, &page.problem), ("", &None));
    let mut test = Test::new(thread, serve_one("application/zip", b"x"));
    let kind = "application/zip".to_owned();
    assert_eq!(test.complete().problem, Some(Problem::Unsupported(kind)));
}

#[test]
fn explains_what_went_wrong() {
    let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr();
    let url = Url::parse(&format!("http://{}/", closed.unwrap())).unwrap();
    let mut test = Test::new(thread, url);
    assert!(matches!(test.complete().problem, Some(Problem::Load(_))));

    let connect: Connect = || Err(io::Error::other("no rights to take away"));
    let mut test = Test::new(connect, serve_one("text/html", b"<p>x"));
    let page = test.complete();
    // It must not be shown in another way.
    assert!(matches!(page.problem, Some(Problem::Sandbox(_))));
    assert!(!page.copy_to(&mut [0], 1));
}

/// A page process that was taken over, and sends the given messages.
fn hostile(messages: fn(&mut dyn Write)) -> io::Result<Connection> {
    let (mut page_reads, to, from, mut page_writes) = pipes();
    std::thread::spawn(move || {
        let hello = FromPage::Hello { version: VERSION };
        hello.send(&mut page_writes).unwrap();
        messages(&mut page_writes);
        // Stays, but never answers.
        let _ = page_reads.read_to_end(&mut Vec::new());
        drop(page_writes);
    });
    Ok(Connection {
        process: None,
        to: Box::new(to),
        from: Box::new(from),
    })
}

fn say(to: &mut dyn Write, message: &FromPage) {
    let mut bytes = Vec::new();
    message.send(&mut bytes).unwrap();
    // The other side may already have hung up.
    let _ = to.write_all(&bytes);
}

fn loaded() -> FromPage {
    FromPage::Loaded {
        title: "a\r\n\u{1b}b".into(),
        complete: true,
        height: 10.0,
    }
}

#[test]
fn ends_pages_that_break_the_rules() {
    let too_much: [Connect; 7] = [
        // More than one icon.
        || hostile(|to| (0..2).for_each(|_| say(to, &FromPage::Icon(None)))),
        || {
            hostile(|to| {
                for id in 0..2 {
                    let url = "ftp://a.test/".into();
                    let kind = Wanted::Icon;
                    say(to, &FromPage::Ask { id, kind, url });
                }
            })
        },
        // Another greeting.
        || hostile(|to| say(to, &FromPage::Hello { version: VERSION })),
        // Not a message.
        || hostile(|to| to.write_all(&[2, 0, 0, 0, 99, 99]).unwrap()),
        // A message that would not fit into the RAM.
        || hostile(|to| to.write_all(&[0xff; 8]).unwrap()),
        || {
            hostile(|to| {
                for id in 0..=MAX_FILES as u32 {
                    let url = "ftp://a.test/".into();
                    let kind = Wanted::Image;
                    say(to, &FromPage::Ask { id, kind, url });
                }
            })
        },
        || {
            hostile(|to| {
                for number in 0..=MAX_INSTALLED {
                    let (name, style) = (number.to_string(), None);
                    say(to, &FromPage::Font { name, style });
                }
            })
        },
    ];
    for connect in too_much {
        let mut test = Test::new(connect, serve_one("text/html", b"<p>x"));
        assert_eq!(test.complete().problem, Some(Problem::Crashed));
    }
}

#[test]
fn does_not_believe_a_page() {
    let connect: Connect = || {
        hostile(|to| {
            say(to, &loaded());
            for number in 0..50_000 {
                say(
                    to,
                    &FromPage::Shown {
                        number: number + 1000,
                        painted: true,
                        height: 5.0,
                        waiting: 0,
                        link: Some("file:///C:/Windows/win.ini".into()),
                        save: None,
                        status: Default::default(),
                    },
                );
            }
        })
    };
    let url = serve_one("text/html", b"<p>x");
    let mut test = Test::new(connect, url.clone());
    let page = test.until(|page| page.height == 5.0);
    assert_eq!(page.title, "a   b");
    assert_eq!(page.link, None);
    assert_eq!(page.url, url);
    // Thousands of messages must not become thousands of events for the window.
    std::thread::sleep(Duration::from_millis(300));
    assert!(test.events.try_iter().count() <= 1);
}

#[test]
fn notices_pages_that_hang() {
    let connect: Connect = || hostile(|to| say(to, &loaded()));
    let mut test = Test::new(connect, serve_one("text/html", b"<p>x"));
    let page = test.complete();
    let start = Instant::now();
    let wait = Duration::from_millis(100);
    for _ in 0..50 {
        page.show(LOOK, SIZE, wait);
    }
    // It waits once, and not again until there is an answer.
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(page.hung_at().is_some() && !page.is_hung());
    page.side.as_mut().unwrap().since -= HUNG;
    assert!(page.is_hung());
    page.stop();
    assert_eq!(page.problem, Some(Problem::Crashed));
    assert!(!page.is_hung());
}

#[test]
fn gives_a_page_only_files_that_it_can_use() {
    let response = |kind: Option<&str>, status, body: &[u8]| Response {
        url: Url::parse("https://mail.test/").unwrap(),
        method: "GET".into(),
        status,
        headers: kind
            .map(|kind| ("Content-Type".into(), kind.into()))
            .into_iter()
            .collect(),
        body: body.into(),
        shape: Default::default(),
    };
    let png = b"\x89PNG\r\n\x1a\n";
    let svg = b"<!-- x --><svg></svg>";
    let ttf = b"\0\x01\0\0\0\x01\0\x10\0\0\0\0head\0\0\0\0\0\0\0\x1c\0\0\0\x01!";
    let woff = b"wOF2\0\x01\0\0\0\0\0\x0c";
    let secret = b"<!-- mail --><html><svg></svg>secret";
    for (wanted, kind, status, body, may) in [
        (Wanted::Image, Some("text/plain"), 200, &png[..], true),
        (
            Wanted::Image,
            Some("image/svg+xml; charset=utf-8"),
            200,
            svg,
            true,
        ),
        (Wanted::Image, Some("text/html"), 200, secret, false),
        (Wanted::Image, Some("application/json"), 200, b"{}", false),
        (Wanted::Image, None, 200, svg, false),
        (Wanted::Image, Some("image/png"), 404, png, false),
        (Wanted::Icon, None, 200, png, true),
        (Wanted::Icon, Some("text/html"), 200, secret, false),
        (Wanted::Style, Some("text/css"), 200, b"p{}", true),
        (Wanted::Style, None, 200, b"p{}", true),
        (Wanted::Style, Some("text/html"), 200, secret, false),
        (Wanted::Style, Some("application/json"), 200, b"{}", false),
        (Wanted::Font, Some("text/plain"), 200, ttf, true),
        (Wanted::Font, None, 200, woff, true),
        (Wanted::Font, Some("font/ttf"), 200, &ttf[..28], false),
        (Wanted::Font, Some("font/woff2"), 200, &woff[..11], false),
        (Wanted::Font, Some("font/woff2"), 200, b"wOF2 secret", false),
        (Wanted::Font, Some("font/ttf"), 200, b"OTTO", false),
        (Wanted::Font, Some("font/ttf"), 200, b"true secret", false),
        (Wanted::Font, Some("font/woff2"), 200, secret, false),
        (Wanted::Font, Some("font/woff2"), 403, woff, false),
        (Wanted::Script, Some("text/javascript"), 200, b"x()", true),
        (
            Wanted::Script,
            Some("application/x-javascript"),
            200,
            b"[]",
            true,
        ),
        (Wanted::Script, Some("text/javascript"), 404, b"x()", false),
        (Wanted::Script, None, 200, b"x()", true),
        (Wanted::Script, Some("text/plain"), 200, b"x()", true),
        (
            Wanted::Script,
            Some("text/plain"),
            200,
            b" [\"mail\"]",
            false,
        ),
        (Wanted::Script, None, 200, b"{}", false),
        (Wanted::Script, None, 200, secret, false),
        (Wanted::Script, Some("text/html"), 200, b"x()", false),
        (Wanted::Script, Some("application/json"), 200, b"x()", false),
        // The server does not share it.
        (Wanted::Module, Some("text/javascript"), 200, b"x()", false),
    ] {
        let page = Url::parse("https://page.test/").unwrap();
        let found = may_have(wanted, &response(kind, status, body), &page);
        assert_eq!(found, may, "{wanted:?} {kind:?} {status}");
    }
}

#[test]
fn shares_scripts_as_their_servers_want() {
    let page = Url::parse("https://page.test/x").unwrap();
    let may = |url: &str, wanted, headers: &[(&str, &str)]| {
        let headers = headers.iter();
        let response = Response {
            url: Url::parse(url).unwrap(),
            method: "GET".into(),
            status: 200,
            headers: headers
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
            body: b"x()".to_vec(),
            shape: Default::default(),
        };
        may_have(wanted, &response, &page)
    };
    let (own, other) = ("https://page.test/a.js", "https://cdn.test/a.js");
    let (js, allow) = (
        ("Content-Type", "text/javascript"),
        "Access-Control-Allow-Origin",
    );
    assert!(may(own, Wanted::Module, &[js]));
    assert!(!may(own, Wanted::Module, &[("Content-Type", "text/plain")]));
    assert!(may(other, Wanted::Module, &[js, (allow, "*")]));
    assert!(may(
        other,
        Wanted::Module,
        &[js, (allow, "https://page.test")]
    ));
    assert!(!may(
        other,
        Wanted::Module,
        &[js, (allow, "https://cdn.test")]
    ));
    // An old server that does not know the type of its scripts.
    assert!(may(own, Wanted::Script, &[("Content-Type", "text/html")]));
    let strict = ("X-Content-Type-Options", "nosniff");
    assert!(!may(
        own,
        Wanted::Script,
        &[("Content-Type", "text/html"), strict]
    ));
    assert!(!may(other, Wanted::Script, &[strict]));
}

/// The page asks for its files one after the other here.
fn served(files: &[(&str, &str)]) -> Url {
    let (_, never) = mpsc::channel();
    let files = files.iter();
    let answers = files.map(|(kind, body)| vec![answer(kind, body.len(), body.as_bytes())]);
    serve_pieces(answers.collect(), never)
}

fn title(test: &mut Test, title: &str) {
    test.until(|page| page.title == title);
}

#[test]
fn runs_scripts_in_their_order() {
    let page = "<title>a</title><script>document.title += 'b'</script>\
                <script src=1.js></script><script>document.title += 'd'</script>\
                <noscript style=display:block;height:5000px>no</noscript>";
    let mut test = Test::new(
        thread,
        served(&[
            ("text/html", page),
            ("text/javascript", "document.title += 'c'"),
        ]),
    );
    title(&mut test, "abcd");
    assert!(test.complete().height < 1000.0);
}

#[test]
fn shows_what_scripts_change_later() {
    let mut test = html(
        "<body style=margin:0><p>x<script>setTimeout(() => {\
         document.body.style.background = '#00ff00'; document.title = 'late' }, 300)</script>",
    );
    let first = pixels(test.complete(), LOOK)[60_000 - 1];
    assert_eq!(first, 0xffffff);
    title(&mut test, "late");
    loop {
        let page = test.page.as_mut().unwrap();
        if pixels(page, LOOK)[60_000 - 1] == 0x00ff00 {
            break;
        }
        test.events.recv_timeout(LONG).expect("no news");
    }
}

#[test]
fn pictures_follow_scripts() {
    const RED: &str = "data:image/gif;base64,R0lGODdhAQABAIAAAP8AAAAAACwAAAAAAQABAAACAkQBADs=";
    let mut test = html(&format!(
        "<style>*{{margin:0}} svg,img,video{{display:block;width:300px;height:200px}}</style>\
         <svg viewBox='0 0 3 2'><path d='M0 0h3v2H0z' fill='#0000ff'/></svg>\
         <script>let n = 0, svg = document.querySelector('svg'), path = svg.firstChild;\
         let steps = [() => path.setAttribute('fill', '#00ff00'),\
         () => path.style.fill = '#00ffff',\
         () => {{ let p = path.cloneNode(); p.style.fill = '#ffff00'; svg.append(p) }},\
         () => svg.innerHTML = '<rect width=3 height=2 fill=\"#ff00ff\" />',\
         () => {{ let i = new Image; i.src = '{RED}'; svg.replaceWith(i) }},\
         () => document.querySelector('img').src = 'data:image/svg+xml,<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"3\" height=\"2\"><rect width=\"3\" height=\"2\" fill=\"lime\"/></svg>',\
         () => {{ let v = document.createElement('video'); document.querySelector('img').replaceWith(v); v.setAttribute('poster', '{RED}') }}];\
         addEventListener('keydown', () => {{ steps[n++](); document.title = n }})</script>",
    ));
    assert_eq!(pixels(test.complete(), LOOK)[30_150], 0x0000ff);
    let colors = [
        0x00ff00, 0x00ffff, 0xffff00, 0xff00ff, 0xff0000, 0x00ff00, 0xff0000,
    ];
    for (step, color) in (1..).zip(colors) {
        let page = test.page.as_mut().unwrap();
        page.input(Input::Key {
            key: Key::Escape,
            shift: false,
            control: false,
        });
        title(&mut test, &step.to_string());
        loop {
            let page = test.page.as_mut().unwrap();
            let shown = pixels(page, LOOK)[30_150];
            if shown == color {
                break;
            }
            let news = test.events.recv_timeout(Duration::from_secs(5));
            news.unwrap_or_else(|_| panic!("step {step} shows {shown:06x}"));
        }
    }
}

#[test]
fn scripts_hear_of_clicks_and_keys() {
    let mut test = html(
        "<body style=margin:0><div id=a style=height:50px></div>\
         <a href=/b style='display:block;height:50px' onclick='return false'>b</a>\
         <a href=/c style='display:block;height:50px'>c</a>\
         <script>document.getElementById('a').onclick = e => document.title = 'at ' + e.clientX + ' ' + e.clientY;\
         addEventListener('keydown', e => document.title = e.key + e.code)</script>",
    );
    let page = test.complete();
    pixels(page, LOOK);
    assert!(page.status.clicks && page.status.keys);
    let click = |test: &mut Test, y| {
        let page = test.page.as_mut().unwrap();
        page.input(Input::Press {
            x: 7.0,
            y,
            clicks: 1,
            shift: false,
        });
        page.input(Input::Release {
            x: 7.0,
            y,
            control: false,
        });
        pixels(page, LOOK);
        page.update();
    };
    click(&mut test, 20.0);
    title(&mut test, "at 7 20");
    click(&mut test, 70.0);
    let page = test.page.as_mut().unwrap();
    assert!(page.take_wishes().submit.is_none());
    click(&mut test, 120.0);
    let page = test.page.as_mut().unwrap();
    let wish = page.take_wishes().submit.expect("no wish");
    assert!(wish.url.ends_with("/c") && wish.entries.is_none());
    page.input(Input::Key {
        key: fang_sandbox::forms::Key::Escape,
        shift: false,
        control: false,
    });
    title(&mut test, "EscapeEscape");
}

#[test]
fn scripts_see_only_the_cookies_that_they_may() {
    let page = "<title>-</title><script>document.cookie = 'c=3';\
                document.cookie = 'd=4; HttpOnly'; document.title = document.cookie</script>";
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nSet-Cookie: a=1\r\n\
         Set-Cookie: b=2; HttpOnly\r\nContent-Length: {}\r\n\r\n{page}",
        page.len()
    );
    let (_, never) = mpsc::channel();
    let mut test = Test::new(thread, serve_pieces(vec![vec![head.into_bytes()]], never));
    title(&mut test, "a=1; c=3");
}

#[test]
fn goes_on_after_an_endless_script() {
    let mut test = html(
        "<title>a</title><p>text<script>for (;;) {}</script><script>document.title = 'b'</script>",
    );
    let start = Instant::now();
    title(&mut test, "b");
    assert_eq!(test.complete().problem, None);
    // The notice about a page that does not answer comes later than this.
    assert!(start.elapsed() < HUNG);
}

#[test]
fn a_page_without_scripts_asks_for_no_rights_of_them() {
    let mut test = html("<p>text");
    let page = test.complete();
    pixels(page, LOOK);
    assert!(!page.status.clicks && !page.status.keys);
}

/// A page on one origin, and data on another one.
fn two_servers(page: &str) -> (Url, String) {
    let data = serve_all(|asked| {
        let ok = "200 OK\r\nContent-Type: text/plain\r\nX-Own: secret";
        let head = match &*asked.path {
            "/open" => format!("{ok}\r\nAccess-Control-Allow-Origin: *"),
            "/put" if asked.method == "OPTIONS" => format!(
                "{ok}\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: PUT"
            ),
            "/put" => format!("{ok}\r\nAccess-Control-Allow-Origin: *"),
            _ => ok.to_owned(),
        };
        (head, format!("{} data", asked.method))
    });
    let page = page.replace("DATA", &data);
    let own = serve_all(move |asked| match &*asked.path {
        path if path == "/" || path.starts_with("/?") => {
            ("200 OK\r\nContent-Type: text/html".into(), page.clone())
        }
        _ => {
            let head = "200 OK\r\nContent-Type: text/plain\r\nSet-Cookie: n=1\r\nX-Own: open";
            (head.into(), format!("{}:{}", asked.method, asked.body))
        }
    });
    (Url::parse(&own).unwrap(), data)
}

#[test]
fn scripts_get_only_what_other_sites_share() {
    let page = "<title>-</title><script>(async () => { const all = []; \
        const own = await fetch('/a', { method: 'POST', body: 'ı' }); \
        all.push(own.headers.get('x-own'), await own.text(), document.cookie); \
        const open = await fetch('DATA/open'); \
        all.push(open.type, open.headers.get('x-own'), await open.text()); \
        const put = await fetch('DATA/put', { method: 'PUT', body: 'x' }); all.push(await put.text()); \
        await fetch('DATA/closed').catch(e => all.push(e.name)); \
        const blind = await fetch('DATA/closed', { mode: 'no-cors' }); \
        all.push(blind.type, blind.status, (await blind.text()).length); \
        const now = new XMLHttpRequest(); now.open('GET', '/b', false); now.send(); \
        all.push(now.responseText); document.title = all.join(); })()</script>";
    let mut test = Test::new(thread, two_servers(page).0);
    let expected = "open,POST:ı,n=1,cors,,GET data,PUT data,TypeError,opaque,0,0,GET:";
    title(&mut test, expected);
}

/// A page process that was taken over asks for data of another site and tells what it got.
fn spy() -> io::Result<Connection> {
    let (mut page_reads, to, from, mut page_writes) = pipes();
    std::thread::spawn(move || {
        let hello = FromPage::Hello { version: VERSION };
        hello.send(&mut page_writes).unwrap();
        let mut heard = String::new();
        while let Ok(message) = ToPage::receive(&mut page_reads) {
            match message {
                ToPage::Open { url, .. } => {
                    let ask = fang_sandbox::web::Ask {
                        method: "GET".into(),
                        url: url.split('?').nth(1).unwrap().into(),
                        headers: Vec::new(),
                        body: Vec::new(),
                        mode: fang_sandbox::web::Mode::NoCors,
                        credentials: fang_sandbox::web::Credentials::Include,
                        redirects: fang_sandbox::web::Redirects::Follow,
                        freshness: fang_sandbox::web::Freshness::Default,
                    };
                    say(&mut page_writes, &FromPage::Fetch(1, ask));
                    let read = FromPage::Read {
                        id: 2,
                        file: 1,
                        start: 0,
                        length: 10,
                    };
                    say(&mut page_writes, &read);
                }
                ToPage::News(id, news) => {
                    heard.push_str(&format!("{id}{news:?}"));
                    let FromPage::Loaded { height, .. } = loaded() else {
                        unreachable!()
                    };
                    if heard.matches("End").count() == 2 {
                        let title = heard.clone();
                        let complete = true;
                        say(
                            &mut page_writes,
                            &FromPage::Loaded {
                                title,
                                complete,
                                height,
                            },
                        );
                    }
                }
                _ => {}
            }
        }
    });
    Ok(Connection {
        process: None,
        to: Box::new(to),
        from: Box::new(from),
    })
}

#[test]
fn answers_of_other_sites_stay_in_the_browser_process() {
    let (mut own, data) = two_servers("");
    own.set_query(Some(&format!("{data}/closed")));
    // The server only knows the page without this.
    let mut test = Test::new(spy, own);
    let heard = test.complete().title.clone();
    assert!(heard.contains("Opaque") && heard.contains("status: 0"));
    assert!(
        !heard.contains("Piece") && !heard.contains("secret"),
        "{heard}"
    );
}

#[test]
fn scripts_read_chosen_files() {
    let mut test = html(
        "<title>-</title><body style=margin:0><input type=file style='display:block;width:200px;height:40px'>\
         <script>document.querySelector('input').onchange = async e => { const [f] = e.target.files; \
         document.title = f.name + f.type + f.size + await f.slice(1).text() }</script>",
    );
    let page = test.complete();
    pixels(page, LOOK);
    let dir = crate::test::TempDir::new();
    let path = dir.path().join("a.txt");
    std::fs::write(&path, "abc").unwrap();
    for input in [
        Input::Press {
            x: 20.0,
            y: 20.0,
            clicks: 1,
            shift: false,
        },
        Input::Release {
            x: 20.0,
            y: 20.0,
            control: false,
        },
    ] {
        page.input(input);
    }
    let picked = test.until(|page| page.wishes.pick.is_some());
    picked.take_wishes();
    picked.give_files(vec![path]);
    title(&mut test, "a.txttext/plain3bc");
}

/// Loads the same address in a tab that has this area.
fn load_again(
    loader: &'static Loader,
    url: &Url,
    area: &Arc<TabArea>,
    state: Option<&str>,
) -> Test {
    let (send, events) = mpsc::channel();
    let notify: Notify = Arc::new(move |event| {
        let _ = send.send(event);
    });
    let order = Order {
        url: url.clone(),
        from: None,
        post: None,
        secret: false,
        reload: Reload::Nothing,
        look: LOOK,
        icon: None,
        starter: None,
        steps: 4,
        state: state.map(Arc::from),
        area: area.clone(),
    };
    Test {
        loading: Some(load_with(loader, thread, 7, order, notify)),
        events,
        page: None,
    }
}

fn serve_page(page: &'static str) -> Url {
    let site = serve_all(move |_| ("200 OK\r\nContent-Type: text/html".into(), page.into()));
    Url::parse(&site).unwrap()
}

#[test]
fn sites_keep_things_for_their_pages() {
    let url = serve_page(
        "<title>-</title><script>localStorage.n = (+localStorage.n || 0) + 1; \
         sessionStorage.n = (+sessionStorage.n || 0) + 1; const show = () => \
         document.title = [localStorage.n, sessionStorage.n, history.length, history.state].join(); \
         onstorage = e => { show(); document.title += ' ' + e.key + e.oldValue + e.newValue; }; \
         show()</script>",
    );
    let loader: &'static Loader = Box::leak(Box::new(Loader::new()));
    let (tab, other) = (Arc::new(TabArea::default()), Arc::new(TabArea::default()));
    let mut one = load_again(loader, &url, &tab, None);
    title(&mut one, "1,1,4,");
    let mut two = load_again(loader, &url, &tab, Some("[7,[]]"));
    title(&mut two, "2,2,4,7");
    // The first page hears what the second one did.
    title(&mut one, "2,1,4, n12");
    title(&mut load_again(loader, &url, &other, None), "3,1,4,");
    assert!(loader.has_storage(&url));
    loader.forget_cookies(&url);
    assert!(!loader.has_storage(&url));
    title(&mut two, ",2,4,7 nullnullnull");
    title(&mut load_again(loader, &url, &tab, None), "1,1,4,");
}

#[test]
fn sites_without_cookies_keep_nothing() {
    let url = serve_page(
        "<title>-</title><script>const name = f => { try { f(); return 'ok' } catch (e) { return e.name } }; \
         document.title = [name(() => localStorage), name(() => sessionStorage)].join()</script>",
    );
    let loader: &'static Loader = Box::leak(Box::new(Loader::new()));
    let rules = fang_shields::SiteRules {
        cookies: Some(fang_shields::Cookies::BlockAll),
        ..fang_shields::SiteRules::default()
    };
    loader
        .shields()
        .set_site_rules(url.host_str().unwrap(), rules);
    let mut test = load_again(loader, &url, &Arc::default(), None);
    title(&mut test, "SecurityError,SecurityError");
}

#[test]
fn a_page_shows_only_addresses_of_its_own() {
    let check = |from: &str, to: &str| {
        let (from, to) = (Url::parse(from).unwrap(), Url::parse(to).unwrap());
        (may_show(&from, &to, true), may_show(&from, &to, false))
    };
    let page = "https://a.test/x?y";
    assert_eq!(check(page, "https://a.test/z#w"), (true, false));
    assert_eq!(check(page, "https://a.test/x?y#w"), (true, true));
    for other in [
        "https://b.test/x?y",
        "http://a.test/x?y",
        "https://a.test:444/x?y",
        "https://bank@a.test/x?y",
        "blob:https://a.test/x",
        "data:text/html,x",
    ] {
        assert_eq!(check(page, other), (false, false), "{other}");
    }
}

#[test]
fn ends_pages_that_take_the_address_of_others() {
    let connects: [Connect; 2] = [
        || {
            hostile(|to| {
                say(to, &loaded());
                let url = "https://bank.test/".to_owned();
                let (state, replace) = (None, true);
                say(
                    to,
                    &FromPage::Step {
                        url,
                        state,
                        replace,
                    },
                );
            })
        },
        || hostile(|to| (0..99).for_each(|_| say(to, &FromPage::Area { always: true }))),
    ];
    for connect in connects {
        let url = serve_one("text/html", b"<p>x");
        let mut test = Test::new(connect, url.clone());
        let page = test.until(|page| page.problem.is_some());
        assert_eq!((&page.problem, &page.url), (&Some(Problem::Crashed), &url));
    }
}

#[test]
fn steps_cannot_fill_the_memory() {
    let step = |replace, size: usize| Step {
        url: Url::parse("https://a.test/").unwrap(),
        state: Some("x".repeat(size).into()),
        replace,
    };
    let mut steps = Vec::new();
    add_step(&mut steps, step(false, 1));
    add_step(&mut steps, step(true, 2));
    assert!(steps.len() == 1 && !steps[0].replace);
    for _ in 0..100 {
        add_step(&mut steps, step(false, 1));
    }
    assert_eq!(steps.len(), MAX_STEPS);
    for _ in 0..20 {
        add_step(&mut steps, step(false, 1 << 19));
    }
    assert!(steps.len() <= MAX_STATES >> 19);
}

#[test]
fn another_address_loads_nothing_again() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    let site = serve_all(move |asked| {
        seen.lock().unwrap().push(asked.path.clone());
        let (kind, text) = match &*asked.path {
            "/" => (
                "text/html",
                "<title>-</title><link rel=stylesheet href=a.css><img src=a.png><p id=p>x<script>\
                 onload = () => { const p = document.querySelector('p'); history.pushState(null, '', '/deep/x'); \
                 p.innerHTML = '<img src=b.png>'; document.title = 'moved'; const next = p.firstChild; next.onerror = () => \
                 { document.title = getComputedStyle(p).color + new URL(next.src).pathname } }</script>",
            ),
            "/a.css" => ("text/css", "p{color:#010203}"),
            _ => ("text/plain", "no picture"),
        };
        (format!("200 OK\r\nContent-Type: {kind}"), text.into())
    });
    let mut test = Test::new(thread, Url::parse(&site).unwrap());
    let page = test.complete();
    // Pictures are only loaded when somebody can see them.
    pixels(page, LOOK);
    title(&mut test, "moved");
    pixels(test.page.as_mut().unwrap(), LOOK);
    title(&mut test, "rgb(1, 2, 3)/deep/b.png");
    let mut asked = asked.lock().unwrap().clone();
    asked.retain(|path| path != "/favicon.ico");
    asked.sort();
    assert_eq!(asked, ["/", "/a.css", "/a.png", "/deep/b.png"]);
}
