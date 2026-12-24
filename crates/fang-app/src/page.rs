//! From an address to a page that is ready for painting.

use crate::loader::Loader;
use crate::pictures::Pictures;
use crate::strings::strings;
use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};
use fang_css::{Styles, Stylesheet, Viewport};
use fang_dom::{Document, NodeId};
use fang_layout::Page;
use fang_net::{CacheMode, Cancel, Kind, Response, Url};
use fang_text::Fonts;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::thread::Scope;
use std::time::{Duration, Instant};

const MAX_STYLESHEETS: usize = 32;
const HTML: &str = "text/html";
/// A growing page is not laid out more often, because that holds up the window.
const BETWEEN_PARTS: Duration = Duration::from_millis(500);

/// A downloaded page. It is kept so the page can be laid out again after a resize.
pub struct Loaded {
    pub url: Url,
    pub title: String,
    /// The page explains a problem instead of showing what the address contains.
    pub failed: bool,
    /// `false` while more of the page is arriving.
    pub complete: bool,
    base: Url,
    doc: Document,
    css: Vec<String>,
    pub pictures: Pictures,
    /// How the files that belong to the page are loaded.
    pub files: CacheMode,
    /// Kept while pictures arrive, because finding the styles is the slowest part.
    styles: Option<(Viewport, Styles)>,
    downloads: Downloads,
}

/// Stops the downloads of a page when it is closed.
#[derive(Default)]
struct Downloads(Cancel);

impl Drop for Downloads {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// How much of a page has to be new from the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reload {
    Nothing,
    Page,
    /// With style sheets and pictures.
    Everything,
}

impl Reload {
    fn page(self) -> CacheMode {
        match self {
            Self::Nothing => CacheMode::Default,
            Self::Page | Self::Everything => CacheMode::Reload,
        }
    }

    fn files(self) -> CacheMode {
        match self {
            Self::Nothing | Self::Page => CacheMode::Default,
            Self::Everything => CacheMode::Reload,
        }
    }
}

/// Loads a page. Failures become a page that explains the problem. `show` gets the page so
/// far, as soon as there is something to see and its style sheets are there.
pub fn load(url: &Url, from: Option<&Url>, reload: Reload, show: &mut dyn FnMut(Loaded)) -> Loaded {
    load_with(Loader::shared(), url, from, reload, show)
}

/// What the threads that load a page tell the one that puts it together.
enum News {
    /// More of the page. `start` is its position, which is 0 again after a retry.
    Piece {
        url: Url,
        kind: String,
        start: usize,
        bytes: Vec<u8>,
    },
    Sheet(Url, Option<String>),
    End(Result<Response, fang_net::Error>),
}

fn load_with(
    loader: &Loader,
    url: &Url,
    from: Option<&Url>,
    reload: Reload,
    show: &mut dyn FnMut(Loaded),
) -> Loaded {
    let (send, news) = mpsc::channel();
    std::thread::scope(|scope| {
        let sender = send.clone();
        scope.spawn(move || {
            let mut sent = 0;
            let result = loader.page(url, from, reload.page(), &mut |partial| {
                if partial.body.len() < sent {
                    sent = 0;
                }
                let kind = find_header(partial.headers, "content-type");
                let _ = sender.send(News::Piece {
                    url: partial.url.clone(),
                    kind: kind.unwrap_or(HTML).to_owned(),
                    start: sent,
                    bytes: partial.body[sent..].to_vec(),
                });
                sent = partial.body.len();
            });
            let _ = sender.send(News::End(result));
        });
        let sheets = Sheets {
            loader,
            scope,
            send,
            files: HashMap::new(),
            cache: reload.files(),
        };
        assemble(sheets, &news, url, show)
    })
}

/// Puts the page together from what arrives, and shows it in between.
fn assemble(
    mut sheets: Sheets,
    news: &mpsc::Receiver<News>,
    asked: &Url,
    show: &mut dyn FnMut(Loaded),
) -> Loaded {
    let (mut body, mut place) = (Vec::new(), None);
    // The newest part of the page that is waiting for style sheets.
    let mut draft: Option<Draft> = None;
    let mut parsed = 0;
    let mut shown: Option<Instant> = None;
    loop {
        // A part that is only held back by the pause must not wait for the next piece.
        let pause = shown.map_or(Duration::ZERO, |time| {
            BETWEEN_PARTS.saturating_sub(time.elapsed())
        });
        let first = match &draft {
            Some(draft) if draft.has_content() && sheets.load(draft) => {
                news.recv_timeout(pause).ok()
            }
            // The sender in `sheets` is still there, so this does not fail.
            _ => news.recv().ok(),
        };
        for item in first.into_iter().chain(news.try_iter()) {
            match item {
                News::Piece {
                    url,
                    kind,
                    start,
                    bytes,
                } => {
                    if start == 0 {
                        parsed = 0;
                        draft = None;
                    }
                    body.truncate(start);
                    body.extend(bytes);
                    place = Some((url, kind));
                }
                News::Sheet(url, css) => {
                    sheets.files.insert(url, Some(css));
                }
                News::End(result) => {
                    draft = Some(match (result, place.take()) {
                        (Ok(response), _) => match from_response(response) {
                            Ok(draft) => draft,
                            Err(failed) => return *failed,
                        },
                        // What is already visible stays when the connection breaks.
                        (Err(_), Some((url, kind))) if shown.is_some() => {
                            Draft::new(url, &decode(&body, &kind), true)
                        }
                        (Err(error), _) => {
                            let detail = error.to_string();
                            return message(asked.clone(), strings().load_failed, &detail);
                        }
                    });
                    body = Vec::new();
                }
            }
        }
        // Reading the start again is quick, but not for every piece of a long page.
        if let Some((url, kind)) = &place
            && is_html(kind)
            && body.len() >= parsed + (parsed / 2).max(1)
            && let Some(end) = body.iter().rposition(|byte| *byte == b'>')
        {
            parsed = body.len();
            // Ends after a tag, so neither tags nor characters are cut apart.
            draft = Some(Draft::new(url.clone(), &decode(&body[..=end], kind), false));
        }
        let Some(ready) = &draft else { continue };
        if !sheets.load(ready) {
            continue;
        }
        if ready.complete {
            return draft.map_or_else(
                || message(asked.clone(), strings().load_failed, ""),
                |draft| draft.finish(&sheets),
            );
        }
        let pause = shown.is_none_or(|time| time.elapsed() >= BETWEEN_PARTS);
        if pause
            && ready.has_content()
            && let Some(draft) = draft.take()
        {
            show(draft.finish(&sheets));
            shown = Some(Instant::now());
        }
    }
}

fn is_html(kind: &str) -> bool {
    matches!(
        mime(kind).as_str(),
        "text/html" | "application/xhtml+xml" | ""
    )
}

fn mime(kind: &str) -> String {
    let mime = kind.split(';').next().unwrap_or("").trim();
    mime.to_ascii_lowercase()
}

fn find_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let (_, value) = headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))?;
    Some(value)
}

/// The page, or else a page that explains why it cannot be shown.
fn from_response(response: Response) -> Result<Draft, Box<Loaded>> {
    let kind = response.header("content-type").unwrap_or(HTML);
    let (html, mime) = (is_html(kind), mime(kind));
    if !html && !mime.starts_with("text/") && mime != "application/json" {
        return Err(Box::new(message(
            response.url,
            strings().unsupported,
            &format!("{} {mime}", strings().file_type),
        )));
    }
    let mut text = decode(&response.body, kind);
    if !html {
        text = format!("<pre>{}</pre>", escape(&text));
    }
    Ok(Draft::new(response.url, &text, true))
}

/// A page, or the start of one, that may still wait for style sheets.
struct Draft {
    url: Url,
    base: Url,
    doc: Document,
    sheets: Vec<Sheet>,
    complete: bool,
}

impl Draft {
    fn new(url: Url, html: &str, complete: bool) -> Self {
        let doc = fang_html::parse(html);
        let base = base(&doc, &url);
        let sheets = doc
            .ids()
            .filter_map(|id| stylesheet(&doc, &base, id))
            .take(MAX_STYLESHEETS)
            .collect();
        Self {
            url,
            base,
            doc,
            sheets,
            complete,
        }
    }

    /// Whether there is anything to see yet.
    fn has_content(&self) -> bool {
        let names = [
            "p", "h1", "h2", "h3", "a", "img", "li", "td", "pre", "span", "button",
        ];
        self.doc
            .ids()
            .filter_map(|id| self.doc.element(id))
            .any(|element| names.contains(&&*element.name))
    }

    fn finish(self, sheets: &Sheets) -> Loaded {
        let mut css: Vec<_> = self
            .sheets
            .iter()
            .filter_map(|sheet| sheets.css(sheet))
            .collect();
        css.push(hiding_css(sheets.loader, &self.doc, &self.url));
        Loaded {
            pictures: Pictures::find(&self.doc, &self.base),
            complete: self.complete,
            files: sheets.cache,
            ..with_css(self.url, self.base, self.doc, css)
        }
    }
}

fn base(doc: &Document, url: &Url) -> Url {
    doc.find("base")
        .and_then(|id| doc.element(id)?.attr("href"))
        .and_then(|href| url.join(href).ok())
        .unwrap_or_else(|| url.clone())
}

fn with_css(url: Url, base: Url, doc: Document, css: Vec<String>) -> Loaded {
    let title = doc.find("title").map(|id| doc.text(id)).unwrap_or_default();
    Loaded {
        title: title.split_ascii_whitespace().collect::<Vec<_>>().join(" "),
        url,
        failed: false,
        complete: true,
        base,
        doc,
        css,
        pictures: Pictures::none(),
        files: CacheMode::Default,
        styles: None,
        downloads: Downloads::default(),
    }
}

fn message(url: Url, title: &str, detail: &str) -> Loaded {
    let html = format!(
        "<title>{0}</title><style>body{{font-family:sans-serif;margin:15vh auto;width:60vw}}\
         p{{color:#555}}</style><h1>{0}</h1><p>{1}<p>{2}",
        escape(title),
        escape(url.as_str()),
        escape(detail),
    );
    let doc = fang_html::parse(&html);
    let css = doc.find("style").map(|id| doc.text(id));
    Loaded {
        failed: true,
        ..with_css(url.clone(), url, doc, css.into_iter().collect())
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

/// A style sheet and the media it is for.
struct Sheet {
    source: Source,
    media: String,
}

enum Source {
    Text(String),
    Link(Url),
}

/// The style sheet files of a page. They are loaded at the same time.
struct Sheets<'scope, 'env> {
    loader: &'env Loader,
    scope: &'scope Scope<'scope, 'env>,
    send: mpsc::Sender<News>,
    /// `None` while a file is loading, `Some(None)` if that failed.
    files: HashMap<Url, Option<Option<String>>>,
    cache: CacheMode,
}

impl Sheets<'_, '_> {
    /// Starts loading what is missing. Returns whether everything is there.
    fn load(&mut self, draft: &Draft) -> bool {
        let mut ready = true;
        for sheet in &draft.sheets {
            let Source::Link(url) = &sheet.source else {
                continue;
            };
            if let Some(file) = self.files.get(url) {
                ready &= file.is_some();
                continue;
            }
            ready = false;
            self.files.insert(url.clone(), None);
            let (loader, send, cache) = (self.loader, self.send.clone(), self.cache);
            let (url, page) = (url.clone(), draft.url.clone());
            self.scope.spawn(move || {
                let css = load_css(loader, url.clone(), &page, cache);
                let _ = send.send(News::Sheet(url, css));
            });
        }
        ready
    }

    fn css(&self, sheet: &Sheet) -> Option<String> {
        let css = match &sheet.source {
            Source::Text(text) => text,
            Source::Link(url) => self.files.get(url)?.as_ref()?.as_ref()?,
        };
        Some(if sheet.media.is_empty() {
            css.clone()
        } else {
            format!("@media {} {{\n{css}\n}}", sheet.media)
        })
    }
}

fn stylesheet(doc: &Document, base: &Url, id: NodeId) -> Option<Sheet> {
    let element = doc.element(id)?;
    let media = element.attr("media").unwrap_or("").trim().to_owned();
    if media.contains(['{', '}', ';']) {
        return None;
    }
    if &*element.name == "style" {
        return Some(Sheet {
            source: Source::Text(doc.text(id)),
            media,
        });
    }
    let rel = element.attr("rel")?.to_ascii_lowercase();
    let mut rel = rel.split_ascii_whitespace();
    if &*element.name != "link" || !rel.clone().any(|word| word == "stylesheet") {
        return None;
    }
    if rel.any(|word| word == "alternate") {
        return None;
    }
    let url = base.join(element.attr("href")?).ok()?;
    Some(Sheet {
        source: Source::Link(url),
        media,
    })
}

fn load_css(loader: &Loader, url: Url, page: &Url, cache: CacheMode) -> Option<String> {
    let response = loader
        .resource(Kind::Style, url, page, &Cancel::default(), cache)
        .ok()?;
    let kind = response.header("content-type").unwrap_or("text/css");
    (response.status == 200 && kind.to_ascii_lowercase().starts_with("text/css"))
        .then(|| decode(&response.body, kind))
}

fn hiding_css(loader: &Loader, doc: &Document, page: &Url) -> String {
    let (mut classes, mut ids) = (HashSet::new(), HashSet::new());
    for element in doc.ids().filter_map(|id| doc.element(id)) {
        classes.extend(element.attr("class").unwrap_or("").split_ascii_whitespace());
        ids.extend(element.attr("id"));
    }
    loader.hiding_css(page, classes, ids)
}

/// Decodes text using, in order: byte order mark, HTTP header, `<meta>`, a guess.
fn decode(bytes: &[u8], content_type: &str) -> String {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]);
    let encoding = charset(content_type)
        .or_else(|| charset(&head))
        .unwrap_or_else(|| {
            if std::str::from_utf8(bytes).is_ok() {
                UTF_8
            } else {
                WINDOWS_1252
            }
        });
    encoding.decode(bytes).0.into_owned()
}

fn charset(text: &str) -> Option<&'static Encoding> {
    let lower = text.to_ascii_lowercase();
    let at = lower.find("charset=")? + "charset=".len();
    let name = lower[at..].trim_start_matches(['"', '\'']);
    let end = name
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':')))
        .unwrap_or(name.len());
    Encoding::for_label(&name.as_bytes()[..end])
}

impl Loaded {
    pub fn layout(&mut self, fonts: &Fonts, viewport: Viewport) -> Page {
        let known = self.styles.take().filter(|(size, _)| *size == viewport);
        let (_, styles) = self.styles.insert(known.unwrap_or_else(|| {
            let sheets: Vec<_> = self
                .css
                .iter()
                .map(|css| Stylesheet::parse(css, viewport))
                .collect();
            let styles = fang_css::compute(&self.doc, &sheets, viewport);
            (viewport, styles)
        }));
        fang_layout::layout_with_images(&self.doc, styles, fonts, viewport, &self.pictures)
    }

    /// Takes over from an earlier part of the same page, with its pictures and downloads.
    pub fn replace(&mut self, old: Loaded) {
        self.pictures = old.pictures;
        self.pictures.search(&self.doc, &self.base);
        self.downloads = old.downloads;
    }

    /// Frees what a page in the background does not need.
    pub fn rest(&mut self) {
        self.styles = None;
        self.pictures.release_hidden();
        self.pictures.release_hidden();
    }

    pub fn cancel(&self) -> &Cancel {
        &self.downloads.0
    }

    /// Where a link on this page leads. Only web addresses can be opened.
    pub fn resolve(&self, href: &str) -> Option<Url> {
        let url = self.base.join(href.trim()).ok()?;
        matches!(url.scheme(), "http" | "https").then_some(url)
    }
}

/// A page without files of its own.
#[cfg(test)]
pub fn from_text(url: Url, html: &str) -> Loaded {
    let doc = fang_html::parse(html);
    with_css(url.clone(), url, doc, Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn build(loader: &Loader, response: Response) -> Loaded {
        let (send, news) = mpsc::channel();
        send.send(News::End(Ok(response))).unwrap();
        std::thread::scope(|scope| {
            let sheets = Sheets {
                loader,
                scope,
                send,
                files: HashMap::new(),
                cache: CacheMode::Default,
            };
            let url = Url::parse("https://a.test").unwrap();
            assemble(sheets, &news, &url, &mut |_| {})
        })
    }

    fn from_response(response: Response) -> Loaded {
        build(&Loader::new(), response)
    }

    /// Answers one request with pieces, and waits for a signal between them.
    fn serve(pieces: &'static [&'static str], next: mpsc::Receiver<()>) -> Url {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]).unwrap();
            let length: usize = pieces.iter().map(|piece| piece.len()).sum();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {length}\r\n\r\n"
            )
            .unwrap();
            for piece in pieces {
                stream.write_all(piece.as_bytes()).unwrap();
                if next.recv().is_err() {
                    return;
                }
            }
        });
        Url::parse(&format!("http://{address}/")).unwrap()
    }

    #[test]
    fn shows_a_page_before_all_of_it_is_there() {
        let (go, next) = mpsc::channel();
        let url = serve(&["<title>Işık</title><p>one<p>tw", "o<p>three"], next);
        let mut parts = Vec::new();
        let whole = load_with(&Loader::new(), &url, None, Reload::Nothing, &mut |part| {
            parts.push((part.title.clone(), part.doc.text(part.doc.root())));
            assert!(!part.complete);
            // The rest of the page is only sent after this.
            go.send(()).unwrap();
        });
        assert_eq!(parts, [("Işık".into(), "Işıkone".into())]);
        assert!(whole.complete && !whole.failed);
        assert_eq!(whole.doc.text(whole.doc.root()), "Işıkonetwothree");
    }

    #[test]
    fn keeps_the_visible_part_when_the_connection_breaks() {
        let (go, next) = mpsc::channel();
        let mut go = Some(go);
        let url = serve(&["<p>one</p>two", "never sent"], next);
        let whole = load_with(&Loader::new(), &url, None, Reload::Nothing, &mut |_| {
            drop(go.take())
        });
        assert!(whole.complete && !whole.failed);
        assert_eq!(whole.doc.text(whole.doc.root()), "onetwo");
    }

    #[test]
    fn keeps_pictures_while_the_page_grows() {
        let page = |html: &str| from_response(response(HTML, html.as_bytes()));
        let empty = |loaded: &mut Loaded| {
            let view = Viewport {
                width: 500.0,
                height: 500.0,
            };
            let page = loaded.layout(&Fonts::new(), view);
            loaded.pictures.wanted(&page, 0.0, 500.0).len()
        };
        let mut old = page("<img src=a>");
        assert_eq!(empty(&mut old), 1);
        let cancel = old.cancel().clone();
        let mut new = page("<img src=a><img src=b>");
        new.replace(old);
        assert!(!cancel.is_cancelled());
        assert_eq!(empty(&mut new), 1);
    }

    fn response(kind: &str, body: &[u8]) -> Response {
        Response {
            url: Url::parse("https://a.test/b/c").unwrap(),
            status: 200,
            headers: vec![("Content-Type".into(), kind.into())],
            body: body.into(),
        }
    }

    #[test]
    fn decodes_turkish_pages() {
        let title = |kind, body: &[u8]| from_response(response(kind, body)).title;
        assert_eq!(
            title("text/html; charset=utf-8", "<title>Işık</title>".as_bytes()),
            "Işık"
        );
        assert_eq!(
            title("text/html;charset=iso-8859-9", b"<title>I\xfe\xfdk</title>"),
            "Işık"
        );
        let meta = b"<meta charset='windows-1254'><title>I\xfe\xfdk</title>";
        assert_eq!(title("text/html", meta), "Işık");
        assert_eq!(title("text/html", "<title>Işık</title>".as_bytes()), "Işık");
    }

    #[test]
    fn hides_empty_ad_places() {
        let page = "<p>text<p class='ad-box x'>ad<p id=banner>ad<p class=other>more";
        let shown = |rules| {
            let loader = Loader::with_rules(rules);
            let mut loaded = build(&loader, response("text/html", page.as_bytes()));
            let view = Viewport {
                width: 500.0,
                height: 500.0,
            };
            let page = loaded.layout(&Fonts::new(), view);
            page.items
                .iter()
                .filter(|item| matches!(item, fang_layout::Item::Text { .. }))
                .count()
        };
        assert_eq!(shown("||x.test^"), 4);
        assert_eq!(shown("##.ad-box\na.test###banner"), 2);
        assert_eq!(shown("##.ad-box\na.test#@#.ad-box"), 4);
    }

    #[test]
    fn respects_the_media_of_style_sheets() {
        let html = "<style media=print>p{display:none}</style>\
                    <style media='(prefers-color-scheme: dark)'>p{display:none}</style>\
                    <style media='screen and (max-width: 600px)'>i{display:none}</style>\
                    <p>text<i>small</i>";
        let mut loaded = from_response(response("text/html", html.as_bytes()));
        let mut count = |width| {
            let view = Viewport {
                width,
                height: 500.0,
            };
            loaded.layout(&Fonts::new(), view).items.len()
        };
        assert_eq!((count(500.0), count(700.0)), (1, 2));
    }

    #[test]
    fn shows_text_without_running_it_as_html() {
        let loaded = from_response(response("text/plain", b"<title>x</title>&amp;"));
        assert_eq!(loaded.title, "");
        assert_eq!(loaded.doc.text(loaded.doc.root()), "<title>x</title>&amp;");
        let loaded = from_response(response("image/png", b"x"));
        assert!(loaded.failed);
    }

    #[test]
    fn resolves_only_web_links() {
        let loaded = from_response(response("text/html", b"<base href=/x/>"));
        let resolve = |href| loaded.resolve(href).map(String::from);
        assert_eq!(resolve("y?z"), Some("https://a.test/x/y?z".into()));
        for href in [
            "javascript:alert(1)",
            "file:///C:/",
            "mailto:a@b.c",
            "data:text/html,x",
        ] {
            assert_eq!(resolve(href), None, "{href}");
        }
    }
}
