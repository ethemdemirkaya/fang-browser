//! The document of a page process with everything that belongs to it: style sheets, pictures,
//! fonts and forms. What it needs from outside is asked for with messages.

use crate::decode::{Reader, decode};
use crate::fonts::{MAX_DOWNLOADS, faces, take_wanted};
use crate::forms::{Change, Deed, Desk, Forms, View};
use crate::pictures::Pictures;
use crate::select::Selection;
use data_url::DataUrl;
use encoding_rs::{Encoding, UTF_8};
use fang_css::{Styles, Stylesheet, Viewport, media_matches};
use fang_dom::{Document, Element, NodeId};
use fang_layout::Page;
use fang_net::Url;
use fang_paint::Canvas;
#[cfg(test)]
use fang_sandbox::forms::Input;
use fang_sandbox::forms::Status;
use fang_sandbox::message::{FromPage, ICON_SIDE, Look, Wanted};
use fang_script::{Rules, Touch};
use fang_text::{Fonts, WebFonts};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Longer addresses with the icon inside are ignored.
const MAX_ICON_URL: usize = 256 << 10;
/// Style sheets that a page uses at a time, and files for them in all.
const MAX_STYLESHEETS: usize = 64;
const MAX_SHEET_FILES: usize = 200;

/// Styles only follow the mouse on pages that need less time for that.
const HOVER_EFFORT: Duration = Duration::from_millis(50);

/// Where a link leads, and the name of its `download`.
pub type Link = (Url, Option<String>);

/// What came out of using a page.
pub struct Used<T> {
    /// Messages for the browser process.
    pub out: Vec<FromPage>,
    pub deeds: Vec<Deed>,
    pub answer: T,
}

/// A page, or the part of it that has arrived.
pub struct Content {
    pub url: Url,
    pub base: Url,
    pub charset: &'static Encoding,
    reader: Reader,
    is_html: bool,
    /// Some text went to the parser.
    is_started: bool,
    viewport: Viewport,
    pub doc: Document,
    /// The style sheets in their order, and all files for them.
    sheets: Vec<Sheet>,
    files: HashMap<Url, File>,
    /// What each `<link>` has loaded, and whether it is in use or only loaded in advance.
    links: HashMap<NodeId, (Url, bool)>,
    /// The sheets for this size. Only kept while scripts may change the page.
    parsed: Option<(Viewport, Vec<Stylesheet>)>,
    /// The style sheet that hides empty ad places.
    hiding: String,
    /// Scripts may run, even if there are none.
    pub has_scripts: bool,
    /// What scripts have made of `<style>` elements.
    pub rules: Rules,
    /// Names in the document that were sent, as hashes, and whether there may be more.
    named: HashSet<u64>,
    has_names: bool,
    pub forms: Forms,
    pub pictures: Pictures,
    /// Fonts that the page brings along.
    web_fonts: Arc<WebFonts>,
    /// Fonts that the layout needs and nobody has asked for yet.
    pub missing_fonts: Vec<Url>,
    /// How many more fonts may be downloaded.
    font_downloads: usize,
    /// Kept while pictures arrive, because finding the styles is the slowest part.
    styles: Option<(Viewport, Styles)>,
    /// How long it took to find the styles and lay out the page.
    pub effort: Duration,
    /// More of the page is being read. Style sheets in it are waited for.
    pub is_parsing: bool,
    /// Scripts run here, and may ask for anything at any time.
    pub scripted: bool,
    /// There are attributes such as `onclick`.
    pub has_handlers: bool,
    /// The document changed, so that sheets and pictures have to be found again.
    is_new: bool,
    /// The styles and the layout are older than the document.
    pub is_old: bool,
    /// Counts everything that may look different.
    pub changes: u64,
    /// Files to ask for.
    pub wanted: Vec<(Wanted, Url)>,
    /// Elements whose file arrived, or did not.
    pub arrived: Vec<(NodeId, bool)>,
}

struct File {
    /// `None` while it is loading, `Some(None)` if that failed.
    text: Option<Option<String>>,
    /// Nothing is shown before it is there.
    blocks: bool,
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

fn hash(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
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
#[derive(PartialEq)]
struct Sheet {
    source: Source,
    media: String,
}

/// With scripts, this element is only for others.
const NO_NOSCRIPT: &str = "noscript { display: none !important }";

#[derive(PartialEq)]
enum Source {
    /// A `<style>`, with a hash of its text.
    Element(NodeId, u64),
    Link(Url),
}

/// The media of an element. `None` if that would break out of its rule.
fn media(element: &Element) -> Option<String> {
    let media = element.attr("media").unwrap_or("").trim();
    (!media.contains(['{', '}', ';'])).then(|| media.to_owned())
}

/// The style sheet of a `<link>`, and whether it is in use.
fn linked(element: &Element, base: &Url) -> Option<(Url, bool)> {
    let is = |name: &str| {
        let words = element.attr("rel").unwrap_or("");
        let mut words = words.split_ascii_whitespace();
        words.any(|word| word.eq_ignore_ascii_case(name))
    };
    let of_style = || (element.attr("as")).is_some_and(|kind| kind.eq_ignore_ascii_case("style"));
    let used = is("stylesheet") && !is("alternate") && element.attr("disabled").is_none();
    if !used && !((is("preload") || is("prefetch")) && of_style()) {
        return None;
    }
    let href = element
        .attr("href")
        .filter(|href| !href.trim().is_empty())?;
    let url = base.join(href.trim()).ok()?;
    matches!(url.scheme(), "http" | "https" | "data").then_some((url, used))
}

fn data(url: &Url) -> Option<String> {
    let file = DataUrl::process(url.as_str()).ok()?;
    Some(decode(&file.decode_to_vec().ok()?.0, ""))
}

impl Content {
    pub fn new(url: Url, kind: String, viewport: Viewport) -> Self {
        Self {
            base: url.clone(),
            url,
            charset: UTF_8,
            is_html: is_html(&kind),
            is_started: false,
            viewport,
            reader: Reader::new(kind),
            doc: Document::new(),
            sheets: Vec::new(),
            files: HashMap::new(),
            links: HashMap::new(),
            parsed: None,
            hiding: String::new(),
            has_scripts: false,
            rules: Rules::new(),
            named: HashSet::new(),
            has_names: false,
            forms: Forms::default(),
            pictures: Pictures::none(),
            web_fonts: Arc::new(WebFonts::new(Vec::new())),
            missing_fonts: Vec::new(),
            font_downloads: MAX_DOWNLOADS,
            styles: None,
            effort: Duration::ZERO,
            is_parsing: true,
            scripted: false,
            has_handlers: false,
            is_new: false,
            is_old: true,
            changes: 1,
            wanted: Vec::new(),
            arrived: Vec::new(),
        }
    }

    /// The next bytes of the page as text for the parser.
    pub fn read(&mut self, bytes: &[u8], last: bool) -> String {
        let text = self.reader.read(bytes, last);
        self.charset = self.reader.encoding();
        if self.is_html {
            return text;
        }
        // Everything else is shown as it is.
        let start = match std::mem::replace(&mut self.is_started, true) {
            false => "<pre>\n",
            true => "",
        };
        format!("{start}{}", escape(&text))
    }

    // Changes.

    fn restyle(&mut self) {
        self.is_old = true;
        self.changes += 1;
    }

    fn is_on_page(&self, id: NodeId) -> bool {
        let mut around = std::iter::successors(Some(id), |id| self.doc.parent(*id));
        around.any(|id| id == self.doc.root())
    }

    /// The parser or a script has changed the document.
    pub fn touch(&mut self, touch: &Touch) {
        let (Touch::Tree(id) | Touch::Attribute(id, _) | Touch::Text(id) | Touch::State(id)) =
            *touch;
        if !self.doc.contains(id) {
            return;
        }
        let named = |id: NodeId, names: &[&str]| {
            let element = self.doc.element(id);
            element.is_some_and(|element| names.contains(&&*element.name))
        };
        let is_on_page = self.is_on_page(id);
        match touch {
            Touch::Tree(_) => (self.is_new, self.has_names) = (is_on_page || self.is_new, true),
            Touch::Attribute(_, name) => {
                let is_source = matches!(&**name, "src" | "srcset");
                if is_source && !is_on_page && named(id, &["img"]) {
                    let (wanted, here) = self.pictures.load(&self.doc, &self.base, id);
                    self.wanted.extend(wanted.map(|url| (Wanted::Image, url)));
                    self.arrived.extend(here.map(|worked| (id, worked)));
                }
                if name.starts_with("on") {
                    self.has_handlers = true;
                    return;
                }
                self.is_new |= is_source || named(id, &["link", "base", "style"]);
                self.has_names |= matches!(&**name, "class" | "id");
            }
            Touch::Text(_) => {
                let parent = self.doc.parent(id);
                self.is_new |= parent.is_some_and(|id| named(id, &["style"]));
            }
            Touch::State(_) => self.is_new |= named(id, &["style"]),
        }
        if is_on_page {
            self.restyle();
        }
        // The next script may have to wait for a style sheet that was just read.
        if self.is_parsing && id == self.doc.root() {
            self.refresh();
        }
    }

    /// Finds what belongs to the page, after it changed.
    pub fn refresh(&mut self) {
        if !std::mem::take(&mut self.is_new) {
            return;
        }
        let base = self.doc.find("base");
        let base = base.and_then(|id| self.doc.element(id)?.attr("href"));
        let base = base.and_then(|href| self.url.join(href.trim()).ok());
        self.base = base.unwrap_or_else(|| self.url.clone());
        let (mut sheets, mut links) = (Vec::new(), Vec::new());
        for id in self.doc.ids() {
            let Some(element) = self.doc.element(id) else {
                continue;
            };
            let is_handler = |(name, _): &fang_dom::Attribute| name.starts_with("on");
            self.has_handlers |= element.attrs.iter().any(is_handler);
            match &*element.name {
                "a" => {
                    let href = element.attr("href").map(str::trim_start).unwrap_or("");
                    let start = href.get(.."javascript:".len()).unwrap_or("");
                    self.has_handlers |= start.eq_ignore_ascii_case("javascript:");
                }
                "style" => {
                    let kind = element.attr("type").unwrap_or("").trim();
                    let is_css = kind.is_empty() || kind.eq_ignore_ascii_case("text/css");
                    if is_css && let Some(media) = media(element) {
                        let text = match self.rules.get(&id) {
                            Some(rules) => hash(rules),
                            None => hash(self.doc.text(id)),
                        };
                        let source = Source::Element(id, text);
                        sheets.push(Sheet { source, media });
                    }
                }
                "link" => {
                    if let Some((url, used)) = linked(element, &self.base) {
                        let media = media(element);
                        links.push((id, url.clone(), used, media.clone()));
                        if let Some(media) = media.filter(|_| used) {
                            let source = Source::Link(url);
                            sheets.push(Sheet { source, media });
                        }
                    }
                }
                _ => {}
            }
        }
        sheets.truncate(MAX_STYLESHEETS);
        if sheets != self.sheets {
            self.sheets = sheets;
            self.parsed = None;
            self.restyle();
        }
        let old = std::mem::take(&mut self.links);
        for (id, url, used, media) in links {
            if old.get(&id) != Some(&(url.clone(), used)) {
                self.load_sheet(id, &url, used, &media.unwrap_or_default());
            }
            self.links.insert(id, (url, used));
        }
        let here = self.pictures.search(&self.doc, &self.base);
        self.arrived.extend(here);
    }

    fn load_sheet(&mut self, id: NodeId, url: &Url, used: bool, media: &str) {
        // Pages load styles for other media, such as print, to change the media later.
        let applies = media.is_empty() || media_matches(media, self.viewport);
        let blocks = used && self.is_parsing && applies;
        if let Some(file) = self.files.get_mut(url) {
            file.blocks |= blocks;
            if let Some(text) = &file.text {
                self.arrived.push((id, text.is_some()));
            }
            return;
        }
        let mut text = None;
        if self.files.len() >= MAX_SHEET_FILES {
            return self.arrived.push((id, false));
        } else if url.scheme() == "data" {
            text = Some(data(url));
            self.arrived.push((id, true));
        } else {
            self.wanted.push((Wanted::Style, url.clone()));
        }
        self.files.insert(url.clone(), File { text, blocks });
    }

    /// The file of a style sheet arrived, with its type, or failed.
    pub fn sheet(&mut self, url: &Url, file: Option<(&[u8], &str)>) {
        let text = file.map(|(bytes, kind)| decode(bytes, kind));
        let worked = text.is_some();
        if let Some(file) = self.files.get_mut(url) {
            file.text = Some(text);
        }
        let waiting = self.links.iter().filter(|(_, (own, _))| own == url);
        self.arrived.extend(waiting.map(|(id, _)| (*id, worked)));
        if self
            .sheets
            .iter()
            .any(|sheet| sheet.source == Source::Link(url.clone()))
        {
            self.parsed = None;
            self.restyle();
        }
    }

    /// Whether all style sheets are there that the page must not be shown without.
    pub fn is_ready(&self) -> bool {
        !(self.files.values()).any(|file| file.blocks && file.text.is_none())
    }

    /// Whether files are on their way.
    pub fn is_loading(&self) -> bool {
        self.files.values().any(|file| file.text.is_none()) || self.pictures.is_waiting()
    }

    /// Whether there is anything to see yet.
    pub fn has_content(&self) -> bool {
        let names = [
            "p", "h1", "h2", "h3", "a", "img", "li", "td", "pre", "span", "button", "input",
        ];
        let mut elements = self.doc.subtree(self.doc.root());
        elements.any(|id| {
            let element = self.doc.element(id);
            element.is_some_and(|element| names.contains(&&*element.name))
        })
    }

    /// The names that ad blocking rules can refer to, if there are new ones.
    pub fn names(&mut self) -> Option<FromPage> {
        if !std::mem::take(&mut self.has_names) {
            return None;
        }
        let (mut classes, mut ids) = (HashSet::new(), HashSet::new());
        for element in self.doc.ids().filter_map(|id| self.doc.element(id)) {
            classes.extend(element.attr("class").unwrap_or("").split_ascii_whitespace());
            ids.extend(element.attr("id"));
        }
        let count = self.named.len();
        self.named.extend(classes.iter().map(hash));
        self.named.extend(ids.iter().map(|id| hash(("id", id))));
        // Rules without names have to be asked for once too.
        if self.named.len() == count && count > 0 {
            return None;
        }
        let owned = |names: HashSet<&str>| names.into_iter().map(str::to_owned).collect();
        Some(FromPage::Names {
            classes: owned(classes),
            ids: owned(ids),
        })
    }

    /// The answer to the names.
    pub fn hide(&mut self, css: String) {
        if self.hiding != css {
            self.hiding = css;
            self.parsed = None;
            self.restyle();
        }
    }

    pub fn title(&self) -> String {
        let title = self.doc.find("title").map(|id| self.doc.text(id));
        let title = title.unwrap_or_default();
        title.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Where the picture of the site is.
    pub fn icon(&self) -> Option<Url> {
        icon(&self.doc, &self.base, &self.url)
    }

    /// Pictures arrived, or did not.
    pub fn add_pictures(&mut self, files: Vec<(Url, Option<Vec<u8>>)>) {
        let told = self.pictures.add(files);
        self.arrived.extend(told);
        self.changes += 1;
    }

    pub fn add_font(&mut self, url: &Url, font: Option<Vec<u8>>) {
        self.web_fonts.add(url.as_str(), font);
        self.changes += 1;
    }

    /// The installed fonts and those of the page.
    pub fn fonts(&self, fonts: &Fonts) -> Fonts {
        fonts.with(&self.web_fonts)
    }

    /// Nodes that must stay, although they may not be on the page.
    pub fn holds(&self) -> Vec<NodeId> {
        self.forms.holds().chain(self.pictures.holds()).collect()
    }

    /// Nodes do not exist any more.
    pub fn prune(&mut self) {
        self.forms.prune(&self.doc);
        self.pictures.prune(&self.doc);
        self.rules.retain(|id, _| self.doc.contains(*id));
        self.links.retain(|id, _| self.doc.contains(*id));
        self.arrived.retain(|(id, _)| self.doc.contains(*id));
    }

    // Layout.

    /// The text of a style sheet, and the address that others in it are relative to.
    fn css<'a>(&'a self, sheet: &'a Sheet) -> Option<(String, &'a Url)> {
        let (css, base) = match &sheet.source {
            Source::Element(id, _) => match self.rules.get(id) {
                Some(rules) => (rules.join("\n"), &self.base),
                None => (self.doc.text(*id), &self.base),
            },
            Source::Link(url) => (self.files.get(url)?.text.clone()??, url),
        };
        if sheet.media.is_empty() {
            return Some((css, base));
        }
        Some((format!("@media {} {{\n{css}\n}}", sheet.media), base))
    }

    fn parse_sheets(&mut self, viewport: Viewport) -> Vec<Stylesheet> {
        if let Some((_, sheets)) = self.parsed.take_if(|(view, _)| *view == viewport) {
            return sheets;
        }
        let (mut sheets, mut rules) = (Vec::new(), Vec::new());
        for (css, base) in self.sheets.iter().filter_map(|sheet| self.css(sheet)) {
            let join = |url: &str| Some(base.join(url).ok()?.into());
            let sheet = Stylesheet::parse_from(&css, viewport, &join);
            rules.extend(faces(&sheet, base));
            sheets.push(sheet);
        }
        if self.has_scripts {
            sheets.push(Stylesheet::parse(NO_NOSCRIPT, viewport));
        }
        sheets.push(Stylesheet::parse(&self.hiding, viewport));
        if self.web_fonts.rules() != rules {
            self.web_fonts = Arc::new(self.web_fonts.update(rules));
        }
        sheets
    }

    pub fn layout(&mut self, fonts: &Fonts, viewport: Viewport) -> Page {
        self.viewport = viewport;
        self.refresh();
        let start = Instant::now();
        let is_old = std::mem::take(&mut self.is_old);
        let known = (self.styles.take()).filter(|(size, _)| *size == viewport && !is_old);
        let is_new = known.is_none();
        if is_new {
            let sheets = self.parse_sheets(viewport);
            let styles = fang_css::compute_with(&self.doc, &sheets, viewport, &self.forms);
            self.styles = Some((viewport, styles));
            self.parsed = self.scripted.then_some((viewport, sheets));
        } else {
            self.styles = known;
        }
        let (_, styles) = self.styles.as_ref().expect("they were just made");
        let view = View {
            doc: &self.doc,
            styles,
            fonts: &fonts.with(&self.web_fonts),
            forms: &self.forms,
            pictures: &self.pictures,
            boxes: self.scripted,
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
            self.pictures.forget_drawings();
            self.effort = start.elapsed();
        }
        page
    }

    pub fn styles(&self) -> Option<&Styles> {
        self.styles.as_ref().map(|(_, styles)| styles)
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
            boxes: false,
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
                boxes: false,
            };
            view.draw_above(layout, scroll, scale, canvas);
        }
    }

    /// Lets the person do something with the page, or only finds out about it. `None` before the
    /// page was laid out.
    pub fn use_page<T>(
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
            scripted: self.scripted,
            deeds: Vec::new(),
        };
        let answer = run(&mut desk);
        let Desk {
            out, change, deeds, ..
        } = desk;
        self.is_old |= change.styles;
        if change != Change::default() {
            self.changes += 1;
        }
        Some(Used { out, deeds, answer })
    }

    #[cfg(test)]
    pub fn input(
        &mut self,
        layout: &Page,
        fonts: &Fonts,
        look: Look,
        input: Input,
    ) -> Option<Used<()>> {
        self.use_page(layout, fonts, look, |desk| desk.input(input))
    }

    /// Whether finding the styles again takes no time, so that they can follow the mouse.
    pub fn is_quick(&self) -> bool {
        self.effort < HOVER_EFFORT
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

    /// Frees what a page in the background does not need.
    pub fn rest(&mut self) {
        self.styles = None;
        self.parsed = None;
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
        let mut content = Content::new(url, kind.into(), VIEW);
        let html = content.read(body, true);
        content.doc = fang_html::parse(&html);
        content.touch(&Touch::Tree(content.doc.root()));
        content.is_parsing = false;
        content
    }

    #[test]
    fn waits_for_style_sheets() {
        let html = "<link rel=stylesheet href=a.css><link rel=stylesheet media=print href=b.css>\
                    <link rel=preload as=style href=c.css><p>text";
        let mut content = content("text/html", b"");
        content.is_parsing = true;
        content.doc = fang_html::parse(html);
        content.touch(&Touch::Tree(content.doc.root()));
        let wanted: Vec<_> = content.wanted.drain(..).map(|(_, url)| url).collect();
        let paths: Vec<_> = wanted.iter().map(Url::path).collect();
        assert_eq!(paths, ["/b/a.css", "/b/b.css", "/b/c.css"]);
        assert!(!content.is_ready() && content.has_content());
        content.sheet(&wanted[0], None);
        // The others are not needed to show the page.
        assert!(content.is_ready() && content.is_loading());
        let link = content.doc.find("link").unwrap();
        assert_eq!(content.arrived, [(link, false)]);
    }

    #[test]
    fn uses_a_sheet_that_was_loaded_in_advance() {
        let html = b"<link rel=preload as=style href=a.css><p>text";
        let mut content = content("text/html", html);
        let fonts = Fonts::new();
        let url = content.wanted.remove(0).1;
        content.sheet(&url, Some((b"p { display: none }", "text/css")));
        assert_eq!(content.layout(&fonts, VIEW).items.len(), 1);
        let link = content.doc.find("link").unwrap();
        content.arrived.clear();
        content.doc.set_attribute(link, "rel", "stylesheet");
        content.touch(&Touch::Attribute(link, "rel".into()));
        assert_eq!(content.layout(&fonts, VIEW).items.len(), 0);
        // It is not asked for again.
        assert!(content.wanted.is_empty());
        assert_eq!(content.arrived, [(link, true)]);
    }

    #[test]
    fn tells_only_new_names() {
        let mut content = content("text/html", b"<p class='a b' id=c>");
        assert!(content.names().is_some() && content.names().is_none());
        let p = content.doc.find("p").unwrap();
        for (class, is_new) in [("b", false), ("b d", true)] {
            content.doc.set_attribute(p, "class", class);
            content.touch(&Touch::Attribute(p, "class".into()));
            assert_eq!(content.names().is_some(), is_new, "{class}");
        }
    }

    #[test]
    fn asks_for_every_picture_once() {
        let mut content = content("text/html", b"<img src=a><img src=b>");
        let page = content.layout(&Fonts::new(), VIEW);
        assert_eq!(content.pictures.wanted(&page, 0.0, 500.0).len(), 2);
        // Another element with the same picture, outside of the page.
        let img = fang_dom::Element::new("img", vec![("src".into(), "a".into())]);
        let img = content.doc.create_element(img);
        content.touch(&Touch::Attribute(img, "src".into()));
        assert!(content.wanted.is_empty() && content.is_loading());
        let url = content.url.join("a").unwrap();
        content.add_pictures(vec![(url, None)]);
        assert_eq!(content.arrived.len(), 2);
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
        // It is not asked for again after a change.
        old.touch(&Touch::Tree(old.doc.root()));
        old.layout(&fonts, VIEW);
        assert!(old.missing_fonts.is_empty());
        let rules = html.replace("base64,AAEAAA==", &"x".repeat(70_000));
        let rules = rules.replace("url(f)", &format!("url(/{})", "y".repeat(70_000)));
        let mut long = content("text/html", rules.as_bytes());
        long.layout(&fonts, VIEW);
        assert!(long.missing_fonts.is_empty());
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
        assert_eq!(content.title(), "");
        assert_eq!(
            content.doc.text(content.doc.root()),
            "<title>x</title>&amp;"
        );
    }

    #[test]
    fn finds_the_best_icon() {
        let find = |html: &str| {
            let content = content("text/html", html.as_bytes());
            content.icon().map(String::from).unwrap()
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
