//! From an address to a page that is ready for painting.

use crate::loader::Loader;
use crate::pictures::Pictures;
use crate::strings::strings;
use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};
use fang_css::{Styles, Stylesheet, Viewport};
use fang_dom::{Document, NodeId};
use fang_layout::Page;
use fang_net::{Cancel, Kind, Response, Url};
use fang_text::Fonts;
use std::collections::HashSet;

const MAX_STYLESHEETS: usize = 32;

/// A downloaded page. It is kept so the page can be laid out again after a resize.
pub struct Loaded {
    pub url: Url,
    pub title: String,
    /// The page explains a problem instead of showing what the address contains.
    pub failed: bool,
    base: Url,
    doc: Document,
    css: Vec<String>,
    pub pictures: Pictures,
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

/// Loads a page. Failures become a page that explains the problem.
pub fn load(url: &Url, from: Option<&Url>) -> Loaded {
    let loader = Loader::shared();
    match loader.page(url, from) {
        Ok(response) => from_response(loader, response),
        Err(error) => message(url.clone(), strings().load_failed, &error.to_string()),
    }
}

fn from_response(loader: &Loader, response: Response) -> Loaded {
    let kind = response.header("content-type").unwrap_or("text/html");
    let mime = kind.split(';').next().unwrap_or("").trim();
    let mime = mime.to_ascii_lowercase();
    let html = matches!(mime.as_str(), "text/html" | "application/xhtml+xml" | "");
    if !html && !mime.starts_with("text/") && mime != "application/json" {
        return message(
            response.url,
            strings().unsupported,
            &format!("{} {mime}", strings().file_type),
        );
    }
    let text = decode(&response.body, kind);
    if html {
        build(loader, response.url, &text)
    } else {
        build(
            loader,
            response.url,
            &format!("<pre>{}</pre>", escape(&text)),
        )
    }
}

fn build(loader: &Loader, url: Url, html: &str) -> Loaded {
    let doc = fang_html::parse(html);
    let base = base(&doc, &url);
    let mut css = stylesheets(loader, &doc, &url, &base);
    css.push(hiding_css(loader, &doc, &url));
    Loaded {
        pictures: Pictures::find(&doc, &base),
        ..with_css(url, base, doc, css)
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
        base,
        doc,
        css,
        pictures: Pictures::none(),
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

/// All style sheets in their order. Files are loaded at the same time.
fn stylesheets(loader: &Loader, doc: &Document, page: &Url, base: &Url) -> Vec<String> {
    let sheets: Vec<_> = doc
        .ids()
        .filter_map(|id| stylesheet(doc, base, id))
        .take(MAX_STYLESHEETS)
        .collect();
    std::thread::scope(|scope| {
        let running: Vec<_> = sheets
            .into_iter()
            .map(|Sheet { source, media }| {
                let running = match source {
                    Source::Text(text) => Err(text),
                    Source::Link(url) => Ok(scope.spawn(|| load_css(loader, url, page))),
                };
                (running, media)
            })
            .collect();
        running
            .into_iter()
            .filter_map(|(sheet, media)| {
                let css = sheet.map_or_else(Some, |thread| thread.join().ok()?)?;
                Some(if media.is_empty() {
                    css
                } else {
                    format!("@media {media} {{\n{css}\n}}")
                })
            })
            .collect()
    })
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

fn load_css(loader: &Loader, url: Url, page: &Url) -> Option<String> {
    let response = loader
        .resource(Kind::Style, url, page, &Cancel::default())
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

#[cfg(test)]
mod tests {
    use super::*;

    fn from_response(response: Response) -> Loaded {
        super::from_response(&Loader::new(), response)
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
            let mut loaded = super::from_response(&loader, response("text/html", page.as_bytes()));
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
