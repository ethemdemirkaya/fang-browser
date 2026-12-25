//! From the bytes of a page to something that can be painted. Runs in the page process, so
//! everything that it needs from outside is asked for with messages.

use crate::fonts::{MAX_DOWNLOADS, faces, take_wanted};
use crate::forms::{Change, Desk, Forms, View};
use crate::pictures::Pictures;
use crate::select::Selection;
use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};
use fang_css::{Styles, Stylesheet, Viewport};
use fang_dom::{Document, NodeId};
use fang_layout::Page;
use fang_net::Url;
use fang_paint::Canvas;
use fang_sandbox::forms::{Input, Status};
use fang_sandbox::message::{FromPage, ICON_SIDE, Look};
use fang_text::{Fonts, WebFonts};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Longer addresses with the icon inside are ignored.
const MAX_ICON_URL: usize = 256 << 10;
const MAX_STYLESHEETS: usize = 32;
/// A growing page is not laid out more often, because that takes most of the time.
const BETWEEN_PARTS: Duration = Duration::from_millis(500);

/// Styles only follow the mouse on pages that need less time for that.
const HOVER_EFFORT: Duration = Duration::from_millis(50);

/// Where a link leads, and the name of its `download`.
pub type Link = (Url, Option<String>);

/// What came out of using a page.
pub struct Used<T> {
    /// Messages for the browser process.
    pub out: Vec<FromPage>,
    pub change: Change,
    answer: T,
}

/// A page, or the part of it that has arrived. It is kept so that it can be laid out again
/// after a resize.
pub struct Content {
    pub title: String,
    /// `false` while more of the page is arriving.
    pub complete: bool,
    /// Where the picture of the site is. `None` while more of the page is arriving.
    pub icon: Option<Url>,
    url: Url,
    base: Url,
    charset: &'static Encoding,
    pub doc: Document,
    /// Style sheets and their addresses.
    css: Vec<(String, Url)>,
    pub forms: Forms,
    pub pictures: Pictures,
    /// Fonts that the page brings along.
    pub web_fonts: Arc<WebFonts>,
    /// Fonts that the layout needs and nobody has asked for yet.
    pub missing_fonts: Vec<Url>,
    /// How many more fonts may be downloaded.
    font_downloads: usize,
    /// Kept while pictures arrive, because finding the styles is the slowest part.
    styles: Option<(Viewport, Styles)>,
    /// How long it took to find the styles and lay out the page.
    effort: Duration,
}

/// Style sheet files. `None` while a file is loading, `Some(None)` if that failed.
type Files = HashMap<Url, Option<Option<String>>>;

/// Puts the page together from what arrives.
pub struct Assembly {
    url: Url,
    kind: String,
    body: Vec<u8>,
    ended: bool,
    /// Length of the body when it was last parsed.
    parsed: usize,
    /// The newest part of the page that is waiting for style sheets.
    draft: Option<Draft>,
    files: Files,
    /// When the last part was given out.
    shown: Option<Instant>,
    /// Whether the names of this draft were sent, and the answers that are still missing.
    named: bool,
    unanswered: usize,
    hiding: String,
}

/// What [`Assembly::next`] needs before it can go on.
pub enum Step {
    /// Style sheets to load.
    Load(Vec<Url>),
    /// A message for the browser process.
    Ask(FromPage),
    Show(Box<Content>),
    /// Nothing before the next message, or before this time.
    Wait(Option<Instant>),
}

impl Assembly {
    pub fn new(url: Url, kind: String) -> Self {
        Self {
            url,
            kind,
            body: Vec::new(),
            ended: false,
            parsed: 0,
            draft: None,
            files: HashMap::new(),
            shown: None,
            named: false,
            unanswered: 0,
            hiding: String::new(),
        }
    }

    /// Starts again, because the download did.
    pub fn restart(&mut self, url: Url, kind: String) {
        (self.url, self.kind) = (url, kind);
        self.body.clear();
        self.parsed = 0;
        self.draft = None;
        self.named = false;
    }

    pub fn add(&mut self, bytes: &[u8]) {
        self.body.extend(bytes);
    }

    pub fn end(&mut self) {
        let body = std::mem::take(&mut self.body);
        let (mut text, charset) = decode(&body, &self.kind);
        if !is_html(&self.kind) {
            text = format!("<pre>{}</pre>", escape(&text));
        }
        self.set_draft(Draft::new(&self.url, &text, charset, true));
        self.ended = true;
    }

    pub fn sheet(&mut self, url: Url, file: Option<(Vec<u8>, String)>) {
        let css = file.map(|(bytes, kind)| decode(&bytes, &kind).0);
        self.files.insert(url, Some(css));
    }

    pub fn hide(&mut self, css: String) {
        self.unanswered = self.unanswered.saturating_sub(1);
        self.hiding = css;
    }

    fn set_draft(&mut self, draft: Draft) {
        self.draft = Some(draft);
        self.named = false;
    }

    /// Goes on as far as possible. Call it again after everything but [`Step::Wait`].
    pub fn next(&mut self) -> Step {
        // Reading the start again is quick, but not for every piece of a long page.
        if !self.ended
            && is_html(&self.kind)
            && self.body.len() >= self.parsed + (self.parsed / 2).max(1)
            && let Some(end) = self.body.iter().rposition(|byte| *byte == b'>')
        {
            self.parsed = self.body.len();
            // Ends after a tag, so neither tags nor characters are cut apart.
            let (text, charset) = decode(&self.body[..=end], &self.kind);
            self.set_draft(Draft::new(&self.url, &text, charset, false));
        }
        let Some(draft) = &self.draft else {
            return Step::Wait(None);
        };
        let mut missing = Vec::new();
        let mut ready = true;
        for sheet in &draft.sheets {
            if let Source::Link(url) = &sheet.source {
                let file = self.files.entry(url.clone()).or_insert_with(|| {
                    missing.push(url.clone());
                    None
                });
                ready &= file.is_some();
            }
        }
        if !missing.is_empty() {
            return Step::Load(missing);
        }
        if !ready || !(draft.complete || draft.has_content()) {
            return Step::Wait(None);
        }
        if let Some(time) = self.shown.map(|time| time + BETWEEN_PARTS)
            && !draft.complete
            && time > Instant::now()
        {
            return Step::Wait(Some(time));
        }
        if !self.named {
            self.named = true;
            self.unanswered += 1;
            return Step::Ask(draft.names());
        }
        if self.unanswered > 0 {
            return Step::Wait(None);
        }
        match self.draft.take() {
            Some(draft) => Step::Show(Box::new(draft.finish(&self.files, self.hiding.clone()))),
            None => Step::Wait(None),
        }
    }

    /// The part was laid out. The time for that does not count as a pause.
    pub fn shown(&mut self) {
        self.shown = Some(Instant::now());
    }
}

pub fn is_html(kind: &str) -> bool {
    matches!(
        mime(kind).as_str(),
        "text/html" | "application/xhtml+xml" | ""
    )
}

pub fn mime(kind: &str) -> String {
    let mime = kind.split(';').next().unwrap_or("").trim();
    mime.to_ascii_lowercase()
}

/// A page, or the start of one, that may still wait for style sheets.
struct Draft {
    url: Url,
    base: Url,
    charset: &'static Encoding,
    doc: Document,
    sheets: Vec<Sheet>,
    icon: Option<Url>,
    complete: bool,
}

impl Draft {
    fn new(url: &Url, html: &str, charset: &'static Encoding, complete: bool) -> Self {
        let doc = fang_html::parse(html);
        let base = base(&doc, url);
        let sheets = doc
            .ids()
            .filter_map(|id| stylesheet(&doc, &base, id))
            .take(MAX_STYLESHEETS)
            .collect();
        let icon = icon(&doc, &base, url).filter(|_| complete);
        Self {
            icon,
            url: url.clone(),
            base,
            charset,
            doc,
            sheets,
            complete,
        }
    }

    /// Whether there is anything to see yet.
    fn has_content(&self) -> bool {
        let names = [
            "p", "h1", "h2", "h3", "a", "img", "li", "td", "pre", "span", "button", "input",
        ];
        self.doc
            .ids()
            .filter_map(|id| self.doc.element(id))
            .any(|element| names.contains(&&*element.name))
    }

    /// The names that ad blocking rules can refer to.
    fn names(&self) -> FromPage {
        let (mut classes, mut ids) = (HashSet::new(), HashSet::new());
        for element in self.doc.ids().filter_map(|id| self.doc.element(id)) {
            classes.extend(element.attr("class").unwrap_or("").split_ascii_whitespace());
            ids.extend(element.attr("id"));
        }
        let owned = |names: HashSet<&str>| names.into_iter().map(str::to_owned).collect();
        FromPage::Names {
            classes: owned(classes),
            ids: owned(ids),
        }
    }

    fn finish(self, files: &Files, hiding: String) -> Content {
        let mut css: Vec<_> = self
            .sheets
            .iter()
            .filter_map(|sheet| sheet.css(files, &self.base))
            .collect();
        css.push((hiding, self.base.clone()));
        let title = self.doc.find("title").map(|id| self.doc.text(id));
        let title = title.unwrap_or_default();
        Content {
            title: title.split_ascii_whitespace().collect::<Vec<_>>().join(" "),
            complete: self.complete,
            icon: self.icon,
            pictures: Pictures::find(&self.doc, &self.base),
            web_fonts: Arc::new(WebFonts::new(Vec::new())),
            missing_fonts: Vec::new(),
            font_downloads: MAX_DOWNLOADS,
            url: self.url,
            base: self.base,
            charset: self.charset,
            doc: self.doc,
            css,
            forms: Forms::default(),
            styles: None,
            effort: Duration::ZERO,
        }
    }
}

fn base(doc: &Document, url: &Url) -> Url {
    doc.find("base")
        .and_then(|id| doc.element(id)?.attr("href"))
        .and_then(|href| url.join(href).ok())
        .unwrap_or_else(|| url.clone())
}

/// The icon that a page names, or else the usual place for one.
fn icon(doc: &Document, base: &Url, page: &Url) -> Option<Url> {
    let links = doc.ids().filter_map(|id| {
        let link = doc.element(id).filter(|link| &*link.name == "link")?;
        let mut rel = link.attr("rel")?.split_ascii_whitespace();
        rel.find(|word| word.eq_ignore_ascii_case("icon"))?;
        let href = link
            .attr("href")
            .filter(|href| href.len() <= MAX_ICON_URL)?;
        let url = base.join(href.trim()).ok()?;
        if !matches!(url.scheme(), "http" | "https" | "data") {
            return None;
        }
        let sizes = link.attr("sizes").unwrap_or("").to_ascii_lowercase();
        let side = sizes
            .split_once('x')
            .and_then(|(side, _)| side.parse().ok());
        let side: u32 = side.unwrap_or(ICON_SIDE);
        // The smallest one that is large enough, or else the largest.
        let small = side < ICON_SIDE;
        Some(((small, side.abs_diff(ICON_SIDE)), url))
    });
    let named = links.min_by_key(|(rank, _)| *rank).map(|(_, url)| url);
    named.or_else(|| page.join("/favicon.ico").ok())
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

/// A style sheet and the media it is for.
struct Sheet {
    source: Source,
    media: String,
}

impl Sheet {
    /// The text, and the address that others in it are relative to.
    fn css(&self, files: &Files, base: &Url) -> Option<(String, Url)> {
        let (css, base) = match &self.source {
            Source::Text(text) => (text, base),
            Source::Link(url) => (files.get(url)?.as_ref()?.as_ref()?, url),
        };
        let css = if self.media.is_empty() {
            css.clone()
        } else {
            format!("@media {} {{\n{css}\n}}", self.media)
        };
        Some((css, base.clone()))
    }
}

enum Source {
    Text(String),
    Link(Url),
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

/// Decodes text using, in order: byte order mark, HTTP header, `<meta>`, a guess. Also returns
/// which encoding it was.
fn decode(bytes: &[u8], content_type: &str) -> (String, &'static Encoding) {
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
    let (text, encoding, _) = encoding.decode(bytes);
    (text.into_owned(), encoding)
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

impl Content {
    pub fn layout(&mut self, fonts: &Fonts, viewport: Viewport) -> Page {
        let start = Instant::now();
        let known = self.styles.take().filter(|(size, _)| *size == viewport);
        let is_new = known.is_none();
        let (_, styles) = self.styles.insert(known.unwrap_or_else(|| {
            let (mut sheets, mut rules) = (Vec::new(), Vec::new());
            for (css, base) in &self.css {
                let join = |url: &str| Some(base.join(url).ok()?.into());
                let sheet = Stylesheet::parse_from(css, viewport, &join);
                rules.extend(faces(&sheet, base));
                sheets.push(sheet);
            }
            if self.web_fonts.rules() != rules {
                self.web_fonts = Arc::new(self.web_fonts.update(rules));
            }
            let styles = fang_css::compute_with(&self.doc, &sheets, viewport, &self.forms);
            (viewport, styles)
        }));
        let view = View {
            doc: &self.doc,
            styles,
            fonts: &fonts.with(&self.web_fonts),
            forms: &self.forms,
            pictures: &self.pictures,
        };
        let page = loop {
            let (doc, fonts) = (view.doc, view.fonts);
            let page = fang_layout::layout_with_images(doc, styles, fonts, viewport, &view);
            let (missing, left) = (&mut self.missing_fonts, &mut self.font_downloads);
            if !take_wanted(&self.web_fonts, missing, left) {
                break page;
            }
        };
        if is_new {
            self.effort = start.elapsed();
        }
        page
    }

    /// Paints the visible part of a page that was laid out before.
    pub fn paint(
        &self,
        layout: &Page,
        fonts: &Fonts,
        scroll: f32,
        scale: f32,
        canvas: &mut Canvas,
    ) {
        let Some((_, styles)) = &self.styles else {
            return;
        };
        let view = View {
            doc: &self.doc,
            styles,
            fonts: &fonts.with(&self.web_fonts),
            forms: &self.forms,
            pictures: &self.pictures,
        };
        fang_paint::paint(layout, view.fonts, &view, scroll, scale, canvas);
    }

    /// Whether something lies above the page that does not simply move with it.
    pub fn has_popup(&self) -> bool {
        self.forms.has_popup()
    }

    /// Paints what lies above the page, such as an open list.
    pub fn paint_above(
        &self,
        layout: &Page,
        fonts: &Fonts,
        scroll: f32,
        scale: f32,
        canvas: &mut Canvas,
    ) {
        if let Some((_, styles)) = &self.styles {
            let view = View {
                doc: &self.doc,
                styles,
                fonts: &fonts.with(&self.web_fonts),
                forms: &self.forms,
                pictures: &self.pictures,
            };
            view.draw_above(layout, scroll, scale, canvas);
        }
    }

    /// Lets the person do something with the page, or only finds out about it. `None` before the
    /// page was laid out.
    fn use_page<T>(
        &mut self,
        layout: &Page,
        fonts: &Fonts,
        look: Look,
        run: impl FnOnce(&mut Desk) -> T,
    ) -> Option<Used<T>> {
        let (_, styles) = self.styles.as_ref()?;
        let end = (layout.height - look.height).max(0.0);
        let mut desk = Desk {
            doc: &mut self.doc,
            forms: &mut self.forms,
            styles,
            pictures: &self.pictures,
            fonts: &fonts.with(&self.web_fonts),
            layout,
            look: Look {
                scroll: look.scroll.clamp(0.0, end),
                ..look
            },
            url: &self.url,
            base: &self.base,
            charset: self.charset,
            out: Vec::new(),
            change: Change::default(),
        };
        let answer = run(&mut desk);
        let (out, change) = (desk.out, desk.change);
        if change.styles {
            self.styles = None;
        }
        Some(Used {
            out,
            change,
            answer,
        })
    }

    pub fn input(
        &mut self,
        layout: &Page,
        fonts: &Fonts,
        look: Look,
        input: Input,
    ) -> Option<Used<()>> {
        self.use_page(layout, fonts, look, |desk| desk.input(input))
    }

    /// Notes what is under the mouse. Styles may ask for that.
    pub fn hover(&mut self, layout: &Page, fonts: &Fonts, look: Look) -> Option<Used<()>> {
        let quick = self.effort < HOVER_EFFORT;
        self.use_page(layout, fonts, look, |desk| {
            desk.follow_mouse();
            desk.hover(look.pointer, quick);
        })
    }

    pub fn autofocus(&mut self, layout: &Page, fonts: &Fonts, look: Look) -> Option<Used<()>> {
        self.use_page(layout, fonts, look, |desk| desk.autofocus())
    }

    /// The link under the mouse, and what else the browser process has to know.
    pub fn status(
        &mut self,
        layout: &Page,
        fonts: &Fonts,
        look: Look,
    ) -> Option<(Option<Link>, Status)> {
        let used = self.use_page(layout, fonts, look, |desk| {
            let link = look.pointer.and_then(|pointer| desk.link(pointer));
            (link, desk.status(look.pointer))
        })?;
        let (link, status) = used.answer;
        let link = link.and_then(|link| Some((self.link(link)?, self.saves(link))));
        Some((link, status))
    }

    /// Takes over pictures, fonts and what was entered from an earlier part of the same page.
    pub fn replace(&mut self, old: Self) {
        self.forms.replace(old.forms, &old.doc, &mut self.doc);
        self.web_fonts = old.web_fonts;
        self.missing_fonts = old.missing_fonts;
        self.font_downloads = old.font_downloads;
        self.pictures = old.pictures;
        self.pictures.search(&self.doc, &self.base);
    }

    /// Frees what a page in the background does not need.
    pub fn rest(&mut self) {
        self.styles = None;
        self.pictures.release_all();
    }

    /// The name of `download` of a link.
    fn saves(&self, link: NodeId) -> Option<String> {
        let link = self.doc.element(link)?;
        link.attr("download").map(str::to_owned)
    }

    pub fn selection(&self) -> &Selection {
        &self.forms.selection
    }

    /// Where a link on this page leads.
    pub fn link(&self, node: NodeId) -> Option<Url> {
        let link = self.doc.element(node).filter(|link| &*link.name == "a")?;
        self.base.join(link.attr("href")?.trim()).ok()
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    const VIEW: Viewport = Viewport {
        width: 500.0,
        height: 500.0,
    };

    pub fn content(kind: &str, body: &[u8]) -> Content {
        let url = Url::parse("https://a.test/b/c").unwrap();
        let mut assembly = Assembly::new(url, kind.into());
        assembly.add(body);
        assembly.end();
        assert!(matches!(assembly.next(), Step::Ask(_)));
        assembly.hide(String::new());
        match assembly.next() {
            Step::Show(content) => *content,
            _ => panic!("no page"),
        }
    }

    #[test]
    fn waits_for_style_sheets() {
        let url = Url::parse("https://a.test/b/c").unwrap();
        let mut assembly = Assembly::new(url, "text/html".into());
        assembly.add(b"<link rel=stylesheet href=a.css>");
        let Step::Load(urls) = assembly.next() else {
            panic!("no style sheet");
        };
        assert_eq!(urls[0].as_str(), "https://a.test/b/a.css");
        assembly.add(b"<p>text</p><p>mo");
        assert!(matches!(assembly.next(), Step::Wait(None)));
        assembly.sheet(urls[0].clone(), None);
        assert!(matches!(assembly.next(), Step::Ask(_)));
        assert!(matches!(assembly.next(), Step::Wait(None)));
        assembly.hide(String::new());
        let Step::Show(part) = assembly.next() else {
            panic!("no part");
        };
        assert!(!part.complete);
        assert_eq!(part.doc.text(part.doc.root()), "text");
        assembly.shown();
        // The next part comes after a pause, but the end does not wait.
        assembly.add(b"re</p><p>and more text for this page</p>");
        assert!(matches!(assembly.next(), Step::Wait(Some(_))));
        assembly.end();
        assert!(matches!(assembly.next(), Step::Ask(_)));
        assembly.hide(String::new());
        assert!(matches!(assembly.next(), Step::Show(whole) if whole.complete));
    }

    #[test]
    fn starts_again_with_the_download() {
        let url = Url::parse("https://a.test/").unwrap();
        let mut assembly = Assembly::new(url.clone(), "text/html".into());
        assembly.add(b"<title>old</title><p>x</p>");
        assert!(matches!(assembly.next(), Step::Ask(_)));
        assembly.restart(url, "text/html".into());
        assembly.add(b"<title>new</title><p>x</p>");
        assembly.end();
        assert!(matches!(assembly.next(), Step::Ask(_)));
        // The first answer belongs to the old names.
        assembly.hide("old".into());
        assert!(matches!(assembly.next(), Step::Wait(None)));
        assembly.hide("new".into());
        assert!(matches!(assembly.next(), Step::Show(page) if page.title == "new"));
    }

    #[test]
    fn keeps_pictures_while_the_page_grows() {
        let wanted = |content: &mut Content| {
            let page = content.layout(&Fonts::new(), VIEW);
            content.pictures.wanted(&page, 0.0, 500.0).len()
        };
        let mut old = content("text/html", b"<img src=a>");
        assert_eq!(wanted(&mut old), 1);
        let mut new = content("text/html", b"<img src=a><img src=b>");
        new.replace(old);
        assert_eq!(wanted(&mut new), 1);
    }

    #[test]
    fn finds_the_fonts_of_a_page() {
        // The one inside is broken, so the next one is wanted in the same layout.
        let html = "<style>@font-face{font-family:x;src:url(data:font/ttf;base64,AAEAAA==),url(f)}\
                    @font-face{font-family:y;src:url(unused)}p{font-family:x}</style><p>text";
        let mut old = content("text/html", html.as_bytes());
        let fonts = Fonts::new();
        assert_eq!(old.layout(&fonts, VIEW).items.len(), 1);
        assert_eq!(old.missing_fonts.len(), 1);
        assert_eq!(old.missing_fonts.remove(0).as_str(), "https://a.test/b/f");
        // It is not asked for again while more of the page arrives.
        let mut new = content("text/html", html.as_bytes());
        new.replace(old);
        new.layout(&fonts, VIEW);
        assert!(new.missing_fonts.is_empty());
        let rules = html.replace("base64,AAEAAA==", &"x".repeat(70_000));
        let rules = rules.replace("url(f)", &format!("url(/{})", "y".repeat(70_000)));
        let mut long = content("text/html", rules.as_bytes());
        long.layout(&fonts, VIEW);
        assert!(long.missing_fonts.is_empty());
    }

    #[test]
    fn decodes_turkish_pages() {
        let title = |kind, body: &[u8]| content(kind, body).title;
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
    fn respects_the_media_of_style_sheets() {
        let html = "<style media=print>p{display:none}</style>\
                    <style media='(prefers-color-scheme: dark)'>p{display:none}</style>\
                    <style media='screen and (max-width: 600px)'>i{display:none}</style>\
                    <p>text<i>small</i>";
        let mut content = content("text/html", html.as_bytes());
        let mut count = |width| {
            let view = Viewport { width, ..VIEW };
            content.layout(&Fonts::new(), view).items.len()
        };
        assert_eq!((count(500.0), count(700.0)), (1, 2));
    }

    #[test]
    fn shows_text_without_running_it_as_html() {
        let content = content("text/plain", b"<title>x</title>&amp;");
        assert_eq!(content.title, "");
        assert_eq!(
            content.doc.text(content.doc.root()),
            "<title>x</title>&amp;"
        );
    }

    #[test]
    fn finds_the_best_icon() {
        let find = |html: &str| {
            let content = content("text/html", html.as_bytes());
            content.icon.map(String::from).unwrap()
        };
        let usual = "https://a.test/favicon.ico";
        assert_eq!(find("<p>x"), usual);
        for other in [
            "<link rel=apple-touch-icon href=/a.png>",
            "<link rel=mask-icon href=/a.svg>",
            "<link rel=icon href='file:///C:/x.ico'>",
            "<link rel=icon href='javascript:x'>",
            "<link rel=icon>",
        ] {
            assert_eq!(find(other), usual, "{other}");
        }
        assert_eq!(
            find("<link rel='SHORTCUT Icon' href=i.ico>"),
            "https://a.test/b/i.ico"
        );
        let sizes = "<link rel=icon sizes=16x16 href=/16><link rel=icon sizes=192x192 href=/192>
                     <link rel=icon sizes=48X48 href=//cdn.test/48>";
        assert_eq!(find(sizes), "https://cdn.test/48");
        let small = "<link rel=icon sizes=8x8 href=/8><link rel=icon sizes=16x16 href=/16>";
        assert_eq!(find(small), "https://a.test/16");
    }

    #[test]
    fn resolves_links() {
        let content = content("text/html", b"<base href=/x/><a href=' y?z '>");
        let link = content.doc.find("a").unwrap();
        let found = content.link(link).map(String::from);
        assert_eq!(found.as_deref(), Some("https://a.test/x/y?z"));
    }
}
