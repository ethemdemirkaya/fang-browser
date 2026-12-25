//! The page of a page process as scripts see it: the document with its layout, and what it asks
//! the browser process for. Scripts take it over while they run.

use crate::content::Content;
use crate::decode::{charset, decode_script};
use crate::forms::{Deed, Desk};
use data_url::DataUrl;
use fang_css::{States, Viewport, computed};
use fang_dom::{Document, NodeId};
use fang_forms::Controls;
use fang_net::Url;
use fang_sandbox::message::{FromPage, Look, MAX_COOKIE, MAX_LOG, MAX_URL, Wanted};
use fang_sandbox::web::{self, Change, Head, MAX_AREA, Pairs};
use fang_script::{Blobs, Page, Rect, Rules, Touch, Wish};
use fang_text::Fonts;
use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Lines for developers that one page may write.
const MAX_LINES: usize = 1000;
/// Scripts often ask for the cookies several times in a row.
const COOKIE_TIME: Duration = Duration::from_millis(100);
/// Changes of what the origin keeps that go together.
const MAX_KEEP: usize = 1000;
/// So often a page may change its address in this time.
const MAX_STEPS: usize = 200;
const STEPS_TIME: Duration = Duration::from_secs(10);

/// What the page wants from outside.
pub enum Out {
    /// A file. The number is that of a script.
    Load(Wanted, Url, u32),
    Say(FromPage),
    /// A request of a script.
    Fetch(u32, web::Ask),
}

/// Questions to the browser process for which scripts wait in the middle of their work.
pub trait Ask {
    /// The cookies of the page.
    fn cookies(&mut self) -> String;
    fn set_cookie(&mut self, text: &str);
    /// What the origin keeps, for always or for this tab. `None` if it may not.
    fn area(&mut self, always: bool) -> Option<Pairs>;
    /// Sends a request and waits for the whole answer, but not for long.
    fn fetch(&mut self, number: u32, ask: web::Ask) -> Option<(Head, Vec<u8>)>;
}

pub type Browser = Rc<RefCell<dyn Ask>>;

pub struct Stage {
    pub content: Content,
    /// Only a visible page has a layout, to save memory.
    pub layout: Option<fang_layout::Page>,
    /// Counts the layouts.
    pub layouts: u64,
    pub fonts: Fonts,
    pub viewport: Viewport,
    /// What the person sees.
    pub look: Look,
    /// Nobody sees the page.
    pub hidden: bool,
    pub out: Vec<Out>,
    pub deeds: Vec<Deed>,
    /// Scripts that were written into their address.
    pub inside: Vec<(u32, Option<String>)>,
    /// The address before the part after `#` changed.
    pub moved: Option<Url>,
    /// How often the address changed, and since when.
    steps: (usize, Option<Instant>),
    /// Bytes in the last message about what the origin keeps.
    kept: usize,
    /// The page may keep nothing: for this tab, and for always.
    refused: [bool; 2],
    /// The page with the link that led here.
    pub from: String,
    blobs: Blobs,
    /// How many lines for developers may still be written.
    lines: usize,
    browser: Browser,
    pub cookies: Option<(String, Instant)>,
}

/// Whether an address is a part of the page with the other one: only what comes after `#` is
/// different.
pub fn is_part_of(url: &Url, page: &Url) -> bool {
    let whole = |url: &Url| {
        let mut url = url.clone();
        url.set_fragment(None);
        url
    };
    url.fragment().is_some() && whole(url) == whole(page)
}

pub fn viewport(look: &Look) -> Viewport {
    Viewport {
        width: look.width.max(1.0),
        height: look.height.max(1.0),
    }
}

impl Stage {
    pub fn new(content: Content, fonts: Fonts, look: Look, browser: Browser) -> Self {
        Self {
            content,
            layout: None,
            layouts: 0,
            fonts,
            viewport: viewport(&look),
            look,
            hidden: false,
            out: Vec::new(),
            deeds: Vec::new(),
            inside: Vec::new(),
            moved: None,
            steps: (0, None),
            kept: 0,
            refused: [false; 2],
            from: String::new(),
            blobs: Blobs::new(),
            lines: 0,
            browser,
            cookies: None,
        }
    }

    pub fn allow_log(&mut self) {
        self.lines = MAX_LINES;
    }

    /// Lays the page out as it is now.
    pub fn lay_out(&mut self) -> &fang_layout::Page {
        self.content.refresh();
        let lacks_boxes = |page: &fang_layout::Page| self.content.scripted && page.boxes.is_empty();
        if self.content.is_old || self.layout.as_ref().is_none_or(lacks_boxes) {
            // Its memory can be used for the new one.
            self.layout = None;
            self.layouts += 1;
        }
        self.layout
            .get_or_insert_with(|| self.content.layout(&self.fonts, self.viewport))
    }

    /// Uses the page in the last layout. Lays it out if there is none.
    pub fn use_page<T>(&mut self, run: impl FnOnce(&mut Desk) -> T) -> Option<T> {
        if self.layout.is_none() {
            self.lay_out();
        }
        let layout = self.layout.as_ref()?;
        let used = (self.content).use_page(layout, &self.fonts, self.look, run)?;
        self.deeds.extend(used.deeds);
        for message in used.out {
            // A link to another part of this page does not load it again.
            if let FromPage::Submit(wish) = &message
                && wish.entries.is_none()
                && !wish.new_tab
                && wish.save.is_none()
                && let Ok(url) = Url::parse(&wish.url)
                && self.go_to_part(&url, false)
            {
                continue;
            }
            self.out.push(Out::Say(message));
        }
        Some(used.answer)
    }

    /// Goes to a place on this page, if the address only differs after `#`.
    pub fn go_to_part(&mut self, url: &Url, replace: bool) -> bool {
        let name = url.fragment();
        let Some(name) = name.filter(|_| is_part_of(url, &self.content.url)) else {
            return false;
        };
        let name = fang_script::percent_decoded(name);
        let doc = &self.content.doc;
        let has = |id: &NodeId, key| {
            let element = doc.element(*id);
            element.is_some_and(|element| element.attr(key) == Some(name.as_str()))
        };
        let all = || doc.subtree(doc.root());
        let found = all().find(|id| has(id, "id"));
        let found = found.or_else(|| all().find(|id| has(id, "name")));
        let old = self.content.url.clone();
        if *url != old && self.step(url.clone(), None, replace) {
            self.moved.get_or_insert(old);
        }
        let is_top = name.is_empty() || name.eq_ignore_ascii_case("top");
        if let Some(id) = found {
            // Without scripts, layouts do not note where everything is.
            let scripted = std::mem::replace(&mut self.content.scripted, true);
            let area = self.areas(id).first().copied();
            self.content.scripted = scripted;
            if let Some(area) = area {
                self.scroll_to(area.y);
            }
        } else if is_top {
            self.scroll_to(0.0);
        }
        true
    }

    /// Frees what a page in the background does not need.
    pub fn rest(&mut self) {
        self.layout = None;
        self.fonts.rest();
        self.content.rest();
    }
}

impl Page for Stage {
    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }

    fn doc(&self) -> &Document {
        &self.content.doc
    }

    fn doc_mut(&mut self) -> &mut Document {
        &mut self.content.doc
    }

    fn changed(&mut self, touch: Touch) {
        self.content.touch(&touch);
    }

    fn holds(&self) -> Vec<NodeId> {
        self.content.holds()
    }

    fn pruned(&mut self) {
        self.content.prune();
        // The nodes in it may be gone.
        self.layout = None;
    }

    fn url(&self) -> &Url {
        &self.content.url
    }

    fn base(&self) -> Url {
        self.content.base.clone()
    }

    fn referrer(&self) -> &str {
        &self.from
    }

    fn charset(&self) -> &'static str {
        self.content.charset.name()
    }

    fn agent(&self) -> (String, String) {
        (
            fang_net::USER_AGENT.into(),
            crate::strings::language().into(),
        )
    }

    fn states(&self) -> &dyn States {
        &self.content.forms
    }

    fn controls(&self) -> &Controls {
        &self.content.forms.controls
    }

    fn forms(&mut self) -> (&Document, &mut Controls) {
        (&self.content.doc, &mut self.content.forms.controls)
    }

    fn rules(&mut self) -> &mut Rules {
        &mut self.content.rules
    }

    fn look(&self) -> fang_script::Look {
        fang_script::Look {
            width: self.viewport.width,
            height: self.viewport.height,
            scale: self.look.scale,
            scroll: self.look.scroll,
            hidden: self.hidden,
            active: self.content.forms.is_active,
        }
    }

    fn areas(&mut self, id: NodeId) -> Vec<Rect> {
        let boxes = self.lay_out().boxes.iter();
        let own = boxes.filter(|(_, node)| *node == id);
        own.map(|(area, _)| Rect {
            x: area.x,
            y: area.y,
            width: area.width,
            height: area.height,
        })
        .collect()
    }

    fn height(&mut self) -> f32 {
        self.lay_out().height
    }

    fn style(&mut self, id: NodeId, property: &str) -> Option<String> {
        let sized = matches!(property, "width" | "height");
        let area = if sized {
            self.areas(id).first().map(|area| (area.width, area.height))
        } else {
            self.lay_out();
            None
        };
        let styles = self.content.styles()?;
        match property.starts_with("--") {
            true => styles.custom(id, property).map(str::to_owned),
            false => computed(styles.get(id), property, area),
        }
    }

    fn hit(&mut self, x: f32, y: f32) -> Option<NodeId> {
        let y = y + self.look.scroll;
        let mut boxes = self.lay_out().boxes.iter();
        Some(boxes.rfind(|(area, _)| area.contains(x, y))?.1)
    }

    fn scroll_to(&mut self, y: f32) {
        let end = (self.lay_out().height - self.look.height).max(0.0);
        let y = if y.is_nan() { 0.0 } else { y.clamp(0.0, end) };
        if y != self.look.scroll {
            self.look.scroll = y;
            // Only the last place counts.
            (self.out).retain(|out| !matches!(out, Out::Say(FromPage::Scroll(_))));
            self.out.push(Out::Say(FromPage::Scroll(y.min(1e9))));
        }
    }

    fn picture(&self, id: NodeId) -> Option<(f32, f32, bool)> {
        self.content.pictures.state(id)
    }

    fn focus(&self) -> Option<NodeId> {
        self.content.forms.focus
    }

    fn can_focus(&self, id: NodeId) -> bool {
        let element = self.content.doc.element(id);
        let element = element.filter(|_| !fang_forms::is_disabled(&self.content.doc, id));
        element.is_some_and(|element| {
            let has = |name| element.attr(name).is_some();
            match fang_forms::Kind::of(element) {
                Some(kind) => kind != fang_forms::Kind::Hidden,
                None => has("tabindex") || &*element.name == "a" && has("href"),
            }
        })
    }

    fn set_focus(&mut self, id: Option<NodeId>) {
        self.lay_out();
        self.use_page(|desk| {
            desk.focus(id, false);
            if let Some(id) = id {
                desk.reveal(id);
            }
        });
    }

    fn activate(&mut self, id: NodeId, new_tab: bool) {
        if !new_tab
            && let Some(url) = self.content.link(id)
            && self.go_to_part(&url, false)
        {
            return;
        }
        self.use_page(|desk| desk.activate(id, new_tab));
    }

    fn check_form(&mut self, form: NodeId, button: Option<NodeId>) -> bool {
        self.lay_out();
        let checked = self.use_page(|desk| desk.check_form(form, button));
        checked.unwrap_or(true)
    }

    fn send_form(&mut self, form: NodeId, button: Option<NodeId>, at: (i32, i32), new_tab: bool) {
        self.use_page(|desk| desk.send_form(form, button, at, new_tab));
    }

    fn navigate(&mut self, url: Url, replace: bool, new_tab: bool) {
        let is_web = matches!(url.scheme(), "http" | "https");
        if !is_web || url.as_str().len() > MAX_URL || !new_tab && self.go_to_part(&url, replace) {
            return;
        }
        self.out.push(Out::Say(FromPage::Navigate {
            url: url.into(),
            replace,
            new_tab,
        }));
    }

    fn cookies(&mut self) -> String {
        let known = self.cookies.take();
        let (text, at) = known
            .filter(|(_, at)| at.elapsed() < COOKIE_TIME)
            .unwrap_or_else(|| (self.browser.borrow_mut().cookies(), Instant::now()));
        self.cookies = Some((text.clone(), at));
        text
    }

    fn set_cookie(&mut self, text: &str) {
        if text.len() <= MAX_COOKIE {
            self.browser.borrow_mut().set_cookie(text);
            self.cookies = None;
        }
    }

    fn step(&mut self, url: Url, state: Option<String>, replace: bool) -> bool {
        let now = Instant::now();
        let since = *self.steps.1.get_or_insert(now);
        if now - since > STEPS_TIME {
            self.steps = (0, Some(now));
        }
        self.steps.0 += 1;
        if self.steps.0 > MAX_STEPS || url.as_str().len() > MAX_URL {
            return false;
        }
        if url != self.content.url {
            self.content.go(url.clone());
        }
        self.out.push(Out::Say(FromPage::Step {
            url: url.into(),
            state,
            replace,
        }));
        true
    }

    fn go(&mut self, by: i32) {
        self.out.push(Out::Say(FromPage::Go(by)));
    }

    fn area(&mut self, always: bool) -> Option<Pairs> {
        let refused = usize::from(always);
        if self.refused[refused] {
            return None;
        }
        let pairs = self.browser.borrow_mut().area(always);
        self.refused[refused] = pairs.is_none();
        pairs
    }

    fn keep(&mut self, always: bool, change: Change) {
        let (name, value) = match &change {
            Change::Clear => (None, 0),
            Change::Set(name, value) => (Some(name), value.len()),
            Change::Remove(name) => (Some(name), 0),
        };
        let name_of = |change: &Change| match change {
            Change::Clear => None,
            Change::Set(name, _) | Change::Remove(name) => Some(name.clone()),
        };
        let size = name.map_or(0, Vec::len) + value;
        // Pages often change the same value many times in a row.
        if let Some(Out::Say(FromPage::Keep {
            always: own,
            changes,
        })) = self.out.last_mut()
            && *own == always
        {
            if let Some(last) = changes.last_mut()
                && name_of(last).as_ref() == name
            {
                self.kept -= match &*last {
                    Change::Clear => 0,
                    Change::Set(name, value) => name.len() + value.len(),
                    Change::Remove(name) => name.len(),
                };
                self.kept += size;
                *last = change;
                return;
            }
            if changes.len() < MAX_KEEP && self.kept + size <= MAX_AREA {
                self.kept += size;
                return changes.push(change);
            }
        }
        self.kept = size;
        let changes = vec![change];
        self.out.push(Out::Say(FromPage::Keep { always, changes }));
    }

    fn load(&mut self, number: u32, wish: Wish, url: Url) {
        if url.scheme() == "data" {
            let file = DataUrl::process(url.as_str()).ok();
            let file = file.and_then(|file| Some(file.decode_to_vec().ok()?.0));
            let text = file.map(|bytes| decode_script(&bytes, "", self.content.charset));
            return self.inside.push((number, text));
        }
        let kind = match wish {
            Wish::Script => Wanted::Script,
            Wish::Module => Wanted::Module,
        };
        self.out.push(Out::Load(kind, url, number));
    }

    fn fetch(&mut self, number: u32, ask: web::Ask) {
        self.out.push(Out::Fetch(number, ask));
    }

    fn fetch_now(&mut self, number: u32, ask: web::Ask) -> Option<(Head, Vec<u8>)> {
        self.cookies = None;
        let mut browser = self.browser.borrow_mut();
        ask.fits(MAX_URL).then(|| browser.fetch(number, ask))?
    }

    fn read_file(&mut self, id: u32, file: u32, start: u64, length: u64) {
        self.out.push(Out::Say(FromPage::Read {
            id,
            file,
            start,
            length,
        }));
    }

    fn abort(&mut self, number: u32) {
        let waiting = |out: &Out| matches!(out, Out::Fetch(own, _) if *own == number);
        match self.out.iter().position(waiting) {
            // The browser process has not heard of it.
            Some(at) => {
                self.out.remove(at);
            }
            None => self.out.push(Out::Say(FromPage::Abort(number))),
        }
    }

    fn inside(&self, url: &str) -> Option<(Vec<u8>, String)> {
        // The part after this sign is for the page.
        let url = url.split('#').next()?;
        if url.starts_with("blob:") {
            return self.blobs.get(url).cloned();
        }
        let file = DataUrl::process(url).ok()?;
        let kind = file.mime_type().to_string();
        Some((file.decode_to_vec().ok()?.0, kind))
    }

    fn blobs(&mut self) -> &mut Blobs {
        &mut self.blobs
    }

    fn decode(&self, bytes: &[u8], kind: &str) -> (String, bool) {
        let encoding = charset(kind).unwrap_or(encoding_rs::UTF_8);
        let (text, wrong) = if kind.starts_with("raw") {
            encoding.decode_without_bom_handling(bytes)
        } else {
            let (text, _, wrong) = encoding.decode(bytes);
            (text, wrong)
        };
        (text.into_owned(), !wrong)
    }

    fn encoding(&self, label: &str) -> Option<String> {
        let encoding = encoding_rs::Encoding::for_label_no_replacement(label.as_bytes())?;
        Some(encoding.name().to_ascii_lowercase())
    }

    fn waits_for_styles(&self) -> bool {
        !self.content.is_ready()
    }

    fn is_loading(&self) -> bool {
        self.content.is_loading()
    }

    fn arrived(&mut self) -> Vec<(NodeId, bool)> {
        let mut arrived = std::mem::take(&mut self.content.arrived);
        // Films do not tell when the picture in front of them is there.
        let doc = &self.content.doc;
        arrived.retain(|(id, _)| (doc.element(*id)).is_none_or(|own| &*own.name != "video"));
        arrived
    }

    fn log(&mut self, text: &str) {
        if self.lines > 0 {
            self.lines -= 1;
            let text = text[..text.floor_char_boundary(MAX_LOG)].to_owned();
            self.out.push(Out::Say(FromPage::Log(text)));
        }
    }
}
