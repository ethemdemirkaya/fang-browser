//! The page of a page process as scripts see it: the document with its layout, and what it asks
//! the browser process for. Scripts take it over while they run.

use crate::content::Content;
use crate::damage::{self, Prints};
use crate::decode::decode_script;
use crate::forms::{Deed, Desk};
use data_url::DataUrl;
use fang_css::{States, Viewport, computed};
use fang_dom::{Document, NodeId};
use fang_forms::Controls;
use fang_net::Url;
use fang_sandbox::message::{FromPage, Look, MAX_COOKIE, MAX_LOG, MAX_URL, Wanted};
use fang_layout::Rect;
use fang_script::{Page, Rules, Touch, Wish};
use fang_text::Fonts;
use std::any::Any;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Lines for developers that one page may write.
const MAX_LINES: usize = 1000;
/// Scripts often ask for the cookies several times in a row.
const COOKIE_TIME: Duration = Duration::from_millis(100);

/// What the page wants from outside.
pub enum Out {
    /// A file. The number is that of a script.
    Load(Wanted, Url, u32),
    Say(FromPage),
}

/// Asks the browser process for the cookies of the page, or changes one.
pub type AskCookies = dyn FnMut(Option<&str>) -> String;
pub type Cookies = Rc<RefCell<AskCookies>>;

pub struct Stage {
    pub content: Content,
    /// Only a visible page has a layout, to save memory.
    pub layout: Option<fang_layout::Page>,
    /// Counts the layouts.
    pub layouts: u64,
    /// The rows of the page that were painted, in CSS pixels, and what was there if the layout
    /// is a new one.
    pub painted: Option<Range<f32>>,
    pub prints: Option<Prints>,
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
    /// The part of the address after `#` changed.
    pub moved: bool,
    /// The page with the link that led here.
    pub from: String,
    /// How many lines for developers may still be written.
    lines: usize,
    ask_cookies: Cookies,
    cookies: Option<(String, Instant)>,
}

pub fn viewport(look: &Look) -> Viewport {
    Viewport {
        width: look.width.max(1.0),
        height: look.height.max(1.0),
    }
}

impl Stage {
    pub fn new(content: Content, fonts: Fonts, look: Look, cookies: Cookies) -> Self {
        Self {
            content,
            layout: None,
            layouts: 0,
            painted: None,
            prints: None,
            fonts,
            viewport: viewport(&look),
            look,
            hidden: false,
            out: Vec::new(),
            deeds: Vec::new(),
            inside: Vec::new(),
            moved: false,
            from: String::new(),
            lines: 0,
            ask_cookies: cookies,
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
            self.forget_layout();
            self.layouts += 1;
        }
        self.layout
            .get_or_insert_with(|| self.content.layout(&self.fonts, self.viewport))
    }

    /// Lets go of a layout that is not right any more.
    pub fn forget_layout(&mut self) {
        let layout = self.layout.take();
        if let (Some(layout), Some(rows), None) = (layout, &self.painted, &self.prints) {
            let prints = self.content.prints(&layout, rows.clone(), self.look.scale, true);
            self.prints = Some(prints);
        }
    }

    /// The places on the page that look different since it was painted, or `None` if everything
    /// may.
    pub fn damage(&mut self) -> Option<Vec<Rect>> {
        let mut places = std::mem::take(&mut self.content.damage);
        let old = self.prints.take();
        let rows = self.painted.clone()?;
        if let Some(old) = old {
            let new = self.content.prints(self.layout.as_ref()?, rows, self.look.scale, false);
            places.extend(damage::compare(&old, &new)?);
        }
        Some(places)
    }

    /// Lets time go by for what moves on the page. Returns whether something looks different.
    pub fn advance(&mut self) -> bool {
        if !self.content.is_moving() {
            return false;
        }
        let changed = self.content.advance();
        if changed.layout {
            self.forget_layout();
        } else if let Some(layout) = &mut self.layout {
            self.content.move_boxes(layout, &self.fonts, &changed);
        }
        !changed.is_nothing()
    }

    /// Uses the page in the last layout. Lays it out if there is none.
    pub fn use_page<T>(&mut self, run: impl FnOnce(&mut Desk) -> T) -> Option<T> {
        if self.layout.is_none() {
            self.lay_out();
        }
        let layout = self.layout.as_ref()?;
        let used = (self.content).use_page(layout, &self.fonts, self.look, run)?;
        self.out.extend(used.out.into_iter().map(Out::Say));
        self.deeds.extend(used.deeds);
        Some(used.answer)
    }

    /// Goes to a place on this page, if the address only differs after `#`.
    fn go_to_part(&mut self, url: &Url) -> bool {
        let without = |url: &Url| {
            let mut url = url.clone();
            url.set_fragment(None);
            url
        };
        let Some(name) = url.fragment() else {
            return false;
        };
        if without(url) != without(&self.content.url) {
            return false;
        }
        let name = fang_script::percent_decoded(name);
        let doc = &self.content.doc;
        let has = |id: &NodeId, key| {
            let element = doc.element(*id);
            element.is_some_and(|element| element.attr(key) == Some(name.as_str()))
        };
        let all = || doc.subtree(doc.root());
        let found = all().find(|id| has(id, "id"));
        let found = found.or_else(|| all().find(|id| has(id, "name")));
        self.moved |= *url != self.content.url;
        self.content.url = url.clone();
        let is_top = name.is_empty() || name.eq_ignore_ascii_case("top");
        if let Some(id) = found {
            let area = self.areas(id).first().copied();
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
        (self.painted, self.prints) = (None, None);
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
        self.forget_layout();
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

    fn areas(&mut self, id: NodeId) -> Vec<fang_script::Rect> {
        let boxes = self.lay_out().boxes.iter();
        let own = boxes.filter(|(_, node)| *node == id);
        own.map(|(area, _)| fang_script::Rect {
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
            && self.go_to_part(&url)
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
        if !is_web || url.as_str().len() > MAX_URL || !new_tab && self.go_to_part(&url) {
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
            .unwrap_or_else(|| (self.ask_cookies.borrow_mut()(None), Instant::now()));
        self.cookies = Some((text.clone(), at));
        text
    }

    fn set_cookie(&mut self, text: &str) {
        if text.len() <= MAX_COOKIE {
            self.ask_cookies.borrow_mut()(Some(text));
            self.cookies = None;
        }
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
