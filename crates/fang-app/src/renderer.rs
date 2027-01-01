//! The page process: waits for messages, keeps one page and paints it into shared memory.
//!
//! It has no rights, see `fang-sandbox`. A page that takes it over can send wrong messages,
//! so nothing here protects the person; the checks are in `page.rs`.

use crate::app::motion::wants_animations;
use crate::content::Content;
use crate::damage::{self, Area};
use crate::decode::decode_script;
use crate::find::{self, Match};
use crate::fonts::finder;
use crate::forms::Deed;
use crate::page::MAX_FILES;
use crate::select;
use crate::stage::{Cookies, Out, Stage, viewport};
use crate::strings::{language, strings};
use crate::zone;
use data_url::DataUrl;
use fang_dom::NodeId;
use fang_image::Limits;
use fang_net::Url;
use fang_sandbox::forms::{Input, Key, Status};
use fang_sandbox::message::{
    Found, FromPage, Go, ICON_SIDE, Icon, Look, MAX_TITLE, MAX_URL, Painted, ToPage, VERSION, Wanted,
};
use fang_sandbox::{Canvas, lock_down, pipes};
use fang_script::{Page, Press, Scripts, Stroke};
use fang_text::{Fonts, unpack};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{self, BufReader, Read, Write};
use std::ops::Range;
use std::rc::Rc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Pictures and fonts that arrive within this time are shown together, because each new size can
/// move the whole page.
const GATHER: Duration = Duration::from_millis(200);

/// A growing page is not laid out more often, because that takes most of the time.
const BETWEEN_PARTS: Duration = Duration::from_millis(500);
/// Pages that change all the time get at most half of the time for their layout, and the pause
/// is never longer than this.
const MAX_PAUSE: Duration = Duration::from_secs(1);
/// Animations of scripts run this often.
const FRAME: Duration = Duration::from_millis(16);
/// After this time without anything to do, scripts give back what they do not need.
const QUIET: Duration = Duration::from_secs(2);
/// A page that nobody looks at after this time was opened in the background.
const UNSEEN: Duration = Duration::from_secs(5);
/// For a picture of the page, timers of scripts are waited for that end soon.
const SOON: Duration = Duration::from_secs(1);
const SETTLE: Duration = Duration::from_secs(5);
/// Questions about names in the page, and how often scripts may cause one.
const MAX_NAMES: usize = 60;
const BETWEEN_NAMES: Duration = Duration::from_secs(1);

/// An icon is small, so a large picture in its place is not worth the time.
const ICON_LIMITS: Limits = Limits {
    max_width: 2048,
    max_height: 2048,
    max_pixels: 2048 * 2048,
    max_bytes: 16 << 20,
};

/// Runs as a page process. `read` and `write` are the arguments of `fang_sandbox::start`.
pub fn main(read: &str, write: &str, locked: bool) -> io::Result<()> {
    let (from, to) = pipes(read, write).ok_or(io::ErrorKind::InvalidInput)?;
    // Asks Windows for the language and the time zone, which is not possible later.
    strings();
    language();
    zone::learn();
    fang_css::prefer_reduced_motion(!wants_animations());
    if locked {
        lock_down()?;
    }
    run(from, to)
}

/// Serves until the browser process closes the pipe.
pub fn run(from: impl Read + Send + 'static, to: impl Write + 'static) -> io::Result<()> {
    let (send, messages) = mpsc::channel();
    let (send_font, fonts) = mpsc::channel();
    let (send_cookies, cookies) = mpsc::channel();
    // Reads all the time, so the browser process never has to wait for a busy page.
    std::thread::spawn(move || {
        let mut from = BufReader::new(from);
        while let Ok(message) = ToPage::receive(&mut from) {
            let sent = match message {
                // The page is waiting for these in the middle of its work.
                ToPage::Font(font) => send_font.send(font).is_ok(),
                ToPage::Cookies(text) => send_cookies.send(text).is_ok(),
                message => send.send(message).is_ok(),
            };
            if !sent {
                return;
            }
        }
    });
    let to = Arc::new(Mutex::new(to));
    let pipe = to.clone();
    let ask_cookies = move |new: Option<&str>| {
        let message = match new {
            Some(text) => FromPage::SetCookie(text.to_owned()),
            None => FromPage::Cookies,
        };
        let sent = message.send(&mut *pipe.lock().unwrap_or_else(PoisonError::into_inner));
        match (sent, new) {
            (Ok(()), None) => cookies.recv().unwrap_or_default(),
            _ => String::new(),
        }
    };
    let ask_cookies: Cookies = Rc::new(RefCell::new(ask_cookies));
    let mut page = Renderer {
        fonts: Fonts::asking(finder(to.clone(), fonts)),
        cookies: ask_cookies,
        to,
        stage: None,
        scripts: Scripts::new(false, zone::offset),
        reported: false,
        complete: None,
        title: String::new(),
        height: 0.0,
        told: 0,
        changed: false,
        waited: false,
        laid: None,
        unanswered: 0,
        named: (0, None),
        canvas: None,
        show: None,
        painted: None,
        drawn: (0, 0),
        look: None,
        heard: None,
        find: None,
        asked: HashMap::new(),
        next_id: 0,
        files: Vec::new(),
        new_fonts: Vec::new(),
        gather: None,
        wake: None,
        frame: None,
        quiet: None,
        moved: None,
        move_effort: Duration::ZERO,
        kept: 0,
        pressed: None,
    };
    page.tell(&FromPage::Hello { version: VERSION })?;
    let mut wake: Option<Instant> = None;
    loop {
        let first = match wake {
            Some(time) => messages.recv_timeout(time.saturating_duration_since(Instant::now())),
            None => messages.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match first {
            Ok(message) => page.take(message)?,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
        while let Ok(message) = messages.try_recv() {
            page.take(message)?;
        }
        wake = page.work()?;
    }
}

struct Renderer<W> {
    to: Arc<Mutex<W>>,
    fonts: Fonts,
    cookies: Cookies,
    /// The page. `None` before the first message, and while scripts have it.
    stage: Option<Box<Stage>>,
    scripts: Scripts,
    /// The browser process knows that there is something to show.
    reported: bool,
    /// Since when the page is complete, also for the browser process.
    complete: Option<Instant>,
    /// What the browser process knows.
    title: String,
    height: f32,
    /// [`Content::changes`] when the browser process last heard of them.
    told: u64,
    /// It was told, and has not asked for new pixels yet.
    changed: bool,
    /// The last answer said that more is coming.
    waited: bool,
    /// When a growing or changing page was last laid out.
    laid: Option<Instant>,
    /// Questions about names in the page without an answer, how many there were, and when.
    unanswered: usize,
    named: (usize, Option<Instant>),
    canvas: Option<Canvas>,
    /// The request to paint that has no answer yet.
    show: Option<(u32, Look)>,
    /// What the canvas shows. `None` if it is out of date.
    painted: Option<Look>,
    /// The changes that it shows, without those that the layout knows about, and the layout.
    drawn: (u64, u64),
    /// The last request to paint, which is what the person sees.
    look: Option<Look>,
    /// The last one that scripts know, starting with how the page was opened.
    heard: Option<Look>,
    /// The text to mark, if any.
    find: Option<Find>,
    /// Files that were asked for, by number. The last one is the number for the scripts.
    asked: HashMap<u32, (Wanted, Url, u32)>,
    next_id: u32,
    /// Pictures and fonts that are not on the page yet, and when they will be. Those without
    /// bytes failed.
    files: Vec<(Url, Option<Vec<u8>>)>,
    new_fonts: Vec<(Url, Option<Vec<u8>>)>,
    gather: Option<Instant>,
    /// When scripts want to go on, when their last animation was, when they count as idle, and
    /// their memory after they were last cleaned up.
    wake: Option<Instant>,
    frame: Option<Instant>,
    quiet: Option<Instant>,
    /// When transitions and animations of the page went on.
    moved: Option<Instant>,
    /// How long the last layout for them took.
    move_effort: Duration,
    kept: usize,
    /// The press of the mouse that scripts have seen, until it ends.
    pressed: Option<Press>,
}

struct Find {
    number: u32,
    text: String,
    match_case: bool,
    go: Go,
    matches: Vec<Match>,
    /// The layout that was searched. `None` if the text is newer.
    layout: Option<u64>,
}

/// The earlier of both times.
fn earliest(one: Option<Instant>, other: Option<Instant>) -> Option<Instant> {
    match (one, other) {
        (Some(one), Some(other)) => Some(one.min(other)),
        (one, other) => one.or(other),
    }
}

impl<W: Write> Renderer<W> {
    fn tell(&mut self, message: &FromPage) -> io::Result<()> {
        message.send(&mut *self.to.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn take(&mut self, message: ToPage) -> io::Result<()> {
        match message {
            ToPage::Open {
                url,
                kind,
                look,
                from,
                scripts,
                log,
            } => {
                let url = Url::parse(&url).map_err(io::Error::other)?;
                self.heard = Some(look);
                let mut content = Content::new(url, kind, viewport(&look));
                content.has_scripts = scripts;
                let ask = self.cookies.clone();
                let mut stage = Stage::new(content, self.fonts.clone(), look, ask);
                stage.from = from;
                if log {
                    stage.allow_log();
                }
                self.stage = Some(Box::new(stage));
                self.scripts = Scripts::new(scripts, zone::offset);
                // Answers for an earlier start are not wanted any more.
                self.asked.clear();
                self.files.clear();
                self.new_fonts.clear();
                (self.painted, self.told) = (None, 0);
            }
            ToPage::Body(bytes) => {
                if let Some(stage) = &mut self.stage {
                    let text = stage.content.read(&bytes, false);
                    self.scripts.push(&text);
                }
            }
            ToPage::End => {
                if let Some(stage) = &mut self.stage {
                    let text = stage.content.read(&[], true);
                    self.scripts.push(&text);
                    self.scripts.end();
                }
            }
            ToPage::Hiding(css) => {
                self.unanswered = self.unanswered.saturating_sub(1);
                if let Some(stage) = &mut self.stage
                    && self.unanswered == 0
                {
                    stage.content.hide(css);
                }
            }
            ToPage::File { id, kind, body } => {
                if let Some((wanted, url, number)) = self.asked.remove(&id) {
                    self.arrive(wanted, url, number, body.map(|body| (body, kind)))?;
                }
            }
            ToPage::Show {
                number,
                look,
                frame,
            } => {
                self.show = Some((number, look));
                if let Some(frame) = frame {
                    self.canvas = Some(Canvas::open(frame)?);
                    self.painted = None;
                }
            }
            ToPage::Find {
                number,
                text,
                match_case,
                go,
            } => {
                self.painted = None;
                self.find = Some(Find {
                    number,
                    text,
                    match_case,
                    go,
                    matches: Vec::new(),
                    layout: None,
                });
            }
            // They go to those who wait for them instead.
            ToPage::Font(_) | ToPage::Cookies(_) => {}
            ToPage::Input(input) => self.input(input)?,
            ToPage::Rest => {
                self.find = None;
                self.canvas = None;
                self.painted = None;
                self.hide(true);
                if let Some(stage) = &mut self.stage {
                    stage.rest();
                }
            }
        }
        Ok(())
    }

    /// A file arrived with its type, or it is not available.
    fn arrive(
        &mut self,
        wanted: Wanted,
        url: Url,
        number: u32,
        file: Option<(Vec<u8>, String)>,
    ) -> io::Result<()> {
        let Some(stage) = &mut self.stage else {
            return Ok(());
        };
        match wanted {
            Wanted::Style => {
                let file = file.as_ref().map(|(body, kind)| (&body[..], &**kind));
                stage.content.sheet(&url, file);
            }
            Wanted::Image => {
                self.files.push((url, file.map(|(body, _)| body)));
                self.gather();
            }
            Wanted::Font => {
                let font = file.and_then(|(body, _)| unpack(body));
                self.new_fonts.push((url, font));
                self.gather();
            }
            Wanted::Icon => {
                let icon = file.and_then(|(body, _)| icon(&body));
                self.tell(&FromPage::Icon(icon))?;
            }
            Wanted::Script | Wanted::Module => {
                let charset = stage.content.charset;
                let text = file.map(|(body, kind)| decode_script(&body, &kind, charset));
                self.scripts.file(number, text);
            }
        }
        Ok(())
    }

    // Scripts.

    /// Lets scripts do something with the page.
    fn run<T>(
        &mut self,
        run: impl FnOnce(&mut Scripts, Box<dyn Page>) -> (Box<dyn Page>, T),
    ) -> Option<T> {
        let stage = self.stage.take()?;
        let (page, answer) = run(&mut self.scripts, stage);
        self.stage = page.into_any().downcast().ok();
        Some(answer)
    }

    fn tell_scripts(&mut self, event: &str) {
        self.run(|scripts, page| (scripts.tell(page, event), ()));
    }

    /// Whether scripts have to hear of what happens. Pages without any do not pay for them.
    fn is_scripted(&mut self) -> bool {
        let runs = self.scripts.is_running();
        let Some(stage) = &mut self.stage else {
            return false;
        };
        let content = &mut stage.content;
        content.scripted = self.scripts.is_on() && (runs || content.has_handlers);
        content.scripted
    }

    fn is_running(&self) -> bool {
        self.scripts.is_on() && self.scripts.is_running()
    }

    /// Nobody sees the page any more, or somebody does again.
    fn hide(&mut self, hidden: bool) {
        let Some(stage) = &mut self.stage else { return };
        if std::mem::replace(&mut stage.hidden, hidden) != hidden && self.is_running() {
            self.tell_scripts("visibilitychange");
            if hidden {
                self.clean();
            }
        }
    }

    fn clean(&mut self) {
        self.quiet = None;
        self.run(|scripts, page| (scripts.rest(page), ()));
        self.kept = self.scripts.memory();
    }

    fn input(&mut self, input: Input) -> io::Result<()> {
        if self.look.is_none() {
            return Ok(());
        }
        if !self.is_scripted() {
            self.lay_out(false)?;
            if let Some(stage) = &mut self.stage {
                stage.use_page(|desk| desk.input(input));
                stage.deeds.clear();
                // The browser process asks for new pixels after every input.
                self.told = stage.content.changes;
            }
            self.send_out()?;
            return Ok(());
        }
        self.lay_out(true)?;
        let allowed = self.before(&input);
        if allowed {
            // Scripts may have changed the page.
            self.lay_out(true)?;
            if let Some(stage) = &mut self.stage {
                stage.use_page(|desk| desk.input(input.clone()));
            }
        }
        if let Input::Active(active) = input {
            self.tell_scripts(if active { "focus" } else { "blur" });
        }
        self.after()?;
        self.run(|scripts, page| (scripts.focus_moved(page), ()));
        self.send_out()?;
        Ok(())
    }

    /// Lets scripts hear of an input before it has an effect. `false` if they prevent that.
    fn before(&mut self, input: &Input) -> bool {
        let allowed = match input {
            Input::Press {
                x,
                y,
                clicks,
                shift,
            } => {
                let stage = self.stage.as_mut();
                let above = stage
                    .and_then(|stage| stage.use_page(|desk| desk.over_popup(*x, *y).is_some()));
                // What lies above the page is nobody else's business.
                if above == Some(true) {
                    return true;
                }
                let press = Press {
                    x: *x,
                    y: *y,
                    clicks: *clicks,
                    shift: *shift,
                    control: false,
                };
                self.pressed = Some(press);
                self.run(|scripts, page| scripts.press(page, press))
            }
            Input::Release { x, y, control } => {
                let Some(press) = self.pressed.take() else {
                    return true;
                };
                let press = Press {
                    x: *x,
                    y: *y,
                    control: *control,
                    ..press
                };
                self.run(|scripts, page| scripts.release(page, press));
                None
            }
            Input::Drag { x, y } => {
                let press = self.pressed.unwrap_or_default();
                let press = Press {
                    x: *x,
                    y: *y,
                    ..press
                };
                self.run(|scripts, page| (scripts.point(page, Some(press), true), ()));
                None
            }
            Input::Key {
                key,
                shift,
                control,
            } => {
                let (key, code, number) = names(*key);
                let stroke = Stroke {
                    key,
                    code,
                    number,
                    shift: *shift,
                    control: *control,
                };
                self.run(|scripts, page| scripts.key(page, stroke))
            }
            Input::Text(text) => self.before_text(&text.0),
            Input::Wheel { .. } | Input::Menu { .. } | Input::Active(_) | Input::Files(_) => None,
        };
        allowed.unwrap_or(true)
    }

    fn before_text(&mut self, text: &str) -> Option<bool> {
        let mut signs = text.chars();
        // Longer text comes from the clipboard or an input method, and not from one key.
        if let (Some(sign), None) = (signs.next(), signs.next()) {
            let upper = sign.to_ascii_uppercase();
            let code = match upper {
                'A'..='Z' => format!("Key{upper}"),
                '0'..='9' => format!("Digit{upper}"),
                ' ' => "Space".into(),
                _ => String::new(),
            };
            let stroke = Stroke {
                key: text,
                code: &code,
                number: if code.is_empty() { 0 } else { upper.into() },
                shift: sign.is_uppercase(),
                control: false,
            };
            let allowed = self.run(|scripts, page| scripts.key(page, stroke));
            if allowed == Some(false) {
                return allowed;
            }
        }
        self.run(|scripts, page| scripts.before_text(page, text))
    }

    /// Tells scripts what the person has done, and does what they allow.
    fn after(&mut self) -> io::Result<()> {
        let deeds = self.stage.as_mut().map(|stage| &mut stage.deeds);
        for deed in deeds.map(std::mem::take).unwrap_or_default() {
            let is_there = |id: NodeId| {
                let stage = self.stage.as_ref();
                stage.is_some_and(|stage| stage.content.doc.contains(id))
            };
            match deed {
                Deed::Click(id, new_tab) if is_there(id) => {
                    let press = Press {
                        control: new_tab,
                        ..Press::default()
                    };
                    self.run(|scripts, page| (scripts.click(page, id, press), ()));
                }
                Deed::Submit(form) if is_there(form) => {
                    let press = Press::default();
                    self.run(|scripts, page| (scripts.submit(page, form, None, press), ()));
                }
                Deed::Enter => {
                    self.run(|scripts, page| (scripts.entered(page), ()));
                }
                Deed::Edited(id, text, done) if is_there(id) => {
                    let text = text.as_deref();
                    self.run(|scripts, page| (scripts.edited(page, id, text, done), ()));
                }
                _ => {}
            }
        }
        // Whatever these have changed was not done by the person.
        if let Some(stage) = &mut self.stage {
            stage.deeds.clear();
        }
        Ok(())
    }

    // Work.

    /// Pictures and fonts on their way.
    fn loading(&self) -> usize {
        let on_page =
            |(kind, ..): &&(Wanted, Url, u32)| matches!(kind, Wanted::Image | Wanted::Font);
        self.asked.values().filter(on_page).count()
    }

    /// How much will still change the page soon.
    fn waiting(&mut self) -> usize {
        let mut count = self.loading() + usize::from(self.gather.is_some());
        if self.is_running() {
            let settles = self.complete.is_none_or(|since| since.elapsed() < SETTLE);
            let soon = self.wake.is_some_and(|at| at < Instant::now() + SOON);
            let files = self.asked.values();
            count += files
                .filter(|(kind, ..)| {
                    matches!(kind, Wanted::Style | Wanted::Script | Wanted::Module)
                })
                .count();
            count += usize::from(settles && (soon || !self.scripts.is_complete()));
        }
        count
    }

    fn gather(&mut self) {
        let now = Instant::now();
        if self.loading() == 0 {
            self.gather = Some(now);
        } else {
            self.gather.get_or_insert(now + GATHER);
        }
    }

    /// Does everything that is due, and returns when there is more to do.
    fn work(&mut self) -> io::Result<Option<Instant>> {
        if self.stage.is_none() {
            return Ok(None);
        }
        let mut wake = None;
        if let Some(time) = self.gather {
            if time <= Instant::now() {
                self.gather = None;
                if let Some(stage) = &mut self.stage {
                    if !self.files.is_empty() {
                        stage.content.add_pictures(std::mem::take(&mut self.files));
                    }
                    for (url, font) in self.new_fonts.drain(..) {
                        stage.content.add_font(&url, font);
                    }
                    stage.layout = None;
                }
            } else {
                wake = Some(time);
            }
        }
        self.is_scripted();
        self.wake = self.run(Scripts::work).flatten();
        if let Some(stage) = &mut self.stage {
            stage.content.is_parsing = self.scripts.is_parsing();
        }
        wake = earliest(wake, self.wake);
        wake = earliest(wake, self.animate());
        self.send_out()?;
        wake = earliest(wake, self.refresh()?);
        if self.reported {
            // The answer comes before the pixels, so the window can scroll to the match.
            self.search()?;
            if let Some((number, look)) = self.show.take() {
                self.show(number, look)?;
            }
        }
        wake = earliest(wake, self.move_on()?);
        // Answers that were already here give the scripts more to do.
        if self.send_out()? {
            wake = Some(Instant::now());
        }
        Ok(earliest(wake, self.idle()))
    }

    /// Sends what the page wants. Returns whether there is an answer for scripts already.
    fn send_out(&mut self) -> io::Result<bool> {
        let Some(stage) = &mut self.stage else {
            return Ok(false);
        };
        stage.content.refresh();
        let wanted = stage.content.wanted.drain(..);
        let mut out: Vec<_> = wanted.map(|(kind, url)| Out::Load(kind, url, 0)).collect();
        out.append(&mut stage.out);
        let inside = std::mem::take(&mut stage.inside);
        let moved = std::mem::take(&mut stage.moved);
        let mut has_answer = !inside.is_empty() || moved || !stage.content.arrived.is_empty();
        for (number, text) in inside {
            self.scripts.file(number, text);
        }
        for out in out {
            match out {
                Out::Load(kind, url, number) => has_answer |= !self.ask(kind, url, number)?,
                Out::Say(message) => {
                    if matches!(message, FromPage::Scroll(_)) {
                        self.tell_height()?;
                    }
                    self.tell(&message)?;
                }
            }
        }
        if moved {
            self.tell_scripts("hashchange");
        }
        Ok(has_answer && self.scripts.is_on())
    }

    /// The window does not scroll further than it thinks that the page goes.
    fn tell_height(&mut self) -> io::Result<()> {
        let layout = self.stage.as_ref().and_then(|stage| stage.layout.as_ref());
        let height = layout.map_or(self.height, |layout| finite(layout.height));
        if !self.reported || height == self.height {
            return Ok(());
        }
        self.height = height;
        self.tell(&FromPage::Loaded {
            title: self.title.clone(),
            complete: self.complete.is_some(),
            height,
        })
    }

    /// Runs the animations of scripts, if it is time for them. Otherwise returns when it is.
    fn animate(&mut self) -> Option<Instant> {
        let hidden = self.stage.as_ref().is_none_or(|stage| stage.hidden);
        // The last picture has to be on the screen before the next one is made.
        if !self.reported || hidden || self.changed || !self.scripts.wants_frame() {
            return None;
        }
        let now = Instant::now();
        let due = self.frame.map_or(now, |last| last + FRAME);
        if due > now {
            return Some(due);
        }
        self.frame = Some(now);
        self.run(|scripts, page| (scripts.frame(page), ()));
        self.scripts.wants_frame().then_some(now + FRAME)
    }

    /// Lets transitions and animations go on, if it is time for that. Otherwise returns when it
    /// is.
    fn move_on(&mut self) -> io::Result<Option<Instant>> {
        let Some(stage) = &mut self.stage else {
            return Ok(None);
        };
        // Nothing moves for nobody, and one picture has to be seen before the next.
        if !self.reported || stage.hidden || self.changed || self.show.is_some() {
            return Ok(None);
        }
        let Some(rows) = stage.painted.clone() else {
            return Ok(None);
        };
        let Some(next) = stage.content.next_move(rows) else {
            return Ok(None);
        };
        let now = Instant::now();
        let last = self.moved.map_or(now, |last| last + FRAME.max(2 * self.move_effort));
        let due = (now + Duration::from_secs_f64(next.min(1e6))).max(last);
        if due > now {
            return Ok(Some(due));
        }
        self.moved = Some(now);
        let is_new = stage.advance();
        let is_heard = self.tell_motion();
        if is_new && let Some(stage) = &self.stage {
            self.changed = true;
            self.told = stage.content.changes;
            self.tell(&FromPage::Changed)?;
        }
        // Scripts that have run can want more.
        Ok((!is_new || is_heard).then_some(now))
    }

    /// Lets scripts hear of transitions and animations that began or ended. Returns whether there
    /// was anything to hear.
    fn tell_motion(&mut self) -> bool {
        let stage = self.stage.as_mut();
        let events = stage.map(|stage| stage.content.motion_events());
        let events = events.unwrap_or_default();
        for event in &events {
            self.run(|scripts, page| (scripts.moved(page, event), ()));
        }
        !events.is_empty()
    }

    /// Cleans up when scripts have nothing to do for some time, and notes pages that were
    /// opened in the background.
    fn idle(&mut self) -> Option<Instant> {
        let now = Instant::now();
        let mut wake = None;
        if self.look.is_none()
            && self.is_running()
            && let Some(complete) = self.complete
            && self.stage.as_ref().is_some_and(|stage| !stage.hidden)
        {
            match complete + UNSEEN {
                at if at <= now => self.hide(true),
                at => wake = Some(at),
            }
        }
        // Then a picture of the page does not have to wait any more.
        if self.waited
            && self.is_running()
            && let Some(settled) = self.complete.map(|complete| complete + SETTLE)
            && settled > now
        {
            wake = earliest(wake, Some(settled));
        }
        let grown = self.scripts.memory() > self.kept + self.kept / 4 + (1 << 20);
        if self.is_running() && (grown || self.scripts.is_dirty()) {
            let quiet = *self.quiet.get_or_insert(now + QUIET);
            if quiet > now {
                return earliest(wake, Some(quiet));
            }
            self.clean();
            if let Some(stage) = &mut self.stage
                && stage.hidden
            {
                stage.rest();
            }
        }
        wake
    }

    /// Tells the browser process about a new part of the page, or a change, as soon as that
    /// makes sense. Returns when that is, if it is later.
    fn refresh(&mut self) -> io::Result<Option<Instant>> {
        let is_read = self.scripts.is_read();
        let Some(stage) = &mut self.stage else {
            return Ok(None);
        };
        let content = &mut stage.content;
        content.refresh();
        let now = Instant::now();
        let is_ready = content.is_ready();
        let finishes = self.complete.is_none() && is_read && is_ready;
        let mut title = content.title();
        title.truncate(title.floor_char_boundary(MAX_TITLE));
        let news = content.changes != self.told;
        if !finishes && !news && title == self.title {
            return self.tell_settled();
        }
        if !is_ready && self.complete.is_none() {
            return Ok(None);
        }
        if !self.reported && !finishes && !content.has_content() {
            return Ok(None);
        }
        let grows = self.complete.is_none();
        if !finishes && let Some(laid) = self.laid {
            let pause = content.effort.min(MAX_PAUSE);
            let pause = if grows { BETWEEN_PARTS } else { pause };
            if laid + pause > now {
                return Ok(Some(laid + pause));
            }
        }
        if grows && self.unanswered > 0 {
            return Ok(None);
        }
        let (count, at) = self.named;
        if count < MAX_NAMES
            && (grows || at.is_none_or(|at| at + BETWEEN_NAMES <= now))
            && let Some(names) = content.names()
        {
            self.named = (count + 1, Some(now));
            self.unanswered += 1;
            self.tell(&names)?;
            if grows {
                return Ok(None);
            }
        }
        if grows {
            return self.grow(title, finishes);
        }
        let Some(stage) = &self.stage else {
            return Ok(None);
        };
        let (changes, hidden) = (stage.content.changes, stage.hidden);
        if title != self.title {
            self.title.clone_from(&title);
            self.tell(&FromPage::Loaded {
                title,
                complete: true,
                height: self.height,
            })?;
        }
        // It asks again anyway if there is a question or if it was told before.
        if news && !hidden && !self.changed && self.show.is_none() {
            self.changed = true;
            self.told = changes;
            self.tell(&FromPage::Changed)?;
        }
        Ok(None)
    }

    /// Nothing looks different, but the last answer said that something would come.
    fn tell_settled(&mut self) -> io::Result<Option<Instant>> {
        if self.waited && !self.changed && self.show.is_none() && self.waiting() == 0 {
            self.waited = false;
            self.changed = true;
            self.tell(&FromPage::Changed)?;
        }
        Ok(None)
    }

    /// Shows more of a page that is still arriving. `complete`: this is all of it.
    fn grow(&mut self, title: String, complete: bool) -> io::Result<Option<Instant>> {
        let Some(stage) = &mut self.stage else {
            return Ok(None);
        };
        self.laid = Some(Instant::now());
        self.told = stage.content.changes;
        if !self.reported || !stage.hidden {
            let layout = stage.lay_out();
            let is_empty = layout.items.is_empty();
            self.height = finite(layout.height);
            self.laid = Some(Instant::now());
            // Nothing is reported until there is something to see.
            if is_empty && !self.reported && !complete {
                return Ok(None);
            }
        }
        self.reported = true;
        self.painted = None;
        self.title.clone_from(&title);
        self.tell(&FromPage::Loaded {
            title,
            complete,
            height: self.height,
        })?;
        if complete {
            self.complete = Some(Instant::now());
            let icon = self.stage.as_ref().and_then(|stage| stage.content.icon());
            match icon {
                Some(url) if url.scheme() == "data" => {
                    let file = DataUrl::process(url.as_str()).ok();
                    let bytes = file.and_then(|file| Some(file.decode_to_vec().ok()?.0));
                    let icon = bytes.and_then(|bytes| self::icon(&bytes));
                    self.tell(&FromPage::Icon(icon))?;
                }
                Some(url) => {
                    self.ask(Wanted::Icon, url, 0)?;
                }
                None => {}
            }
        }
        self.ask_fonts()?;
        Ok(None)
    }

    /// Asks for the fonts that the last layout missed. The text is already there in others.
    fn ask_fonts(&mut self) -> io::Result<()> {
        let stage = self.stage.as_mut();
        let missing = stage.map(|stage| std::mem::take(&mut stage.content.missing_fonts));
        for url in missing.unwrap_or_default() {
            self.ask(Wanted::Font, url, 0)?;
        }
        Ok(())
    }

    /// Asks for a file. Returns `false` if the answer is already known, because the browser
    /// process would take the question for an attack.
    fn ask(&mut self, kind: Wanted, url: Url, number: u32) -> io::Result<bool> {
        if url.as_str().len() > MAX_URL || self.next_id as usize >= MAX_FILES {
            self.arrive(kind, url, number, None)?;
            return Ok(false);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.tell(&FromPage::Ask {
            id,
            kind,
            url: url.as_str().to_owned(),
        })?;
        self.asked.insert(id, (kind, url, number));
        Ok(true)
    }

    /// Makes sure that there is a layout. `current`: it must not be older than the document.
    fn lay_out(&mut self, current: bool) -> io::Result<()> {
        if let Some(stage) = &mut self.stage
            && (current || stage.layout.is_none())
        {
            stage.lay_out();
        }
        self.ask_fonts()
    }

    /// Looks for the text to mark, if the page or the text changed.
    fn search(&mut self) -> io::Result<()> {
        // A page in the background does not need its layout.
        if self.find.is_none() {
            return Ok(());
        }
        self.lay_out(false)?;
        let (Some(find), Some(stage)) = (&mut self.find, &self.stage) else {
            return Ok(());
        };
        let Some(layout) = &stage.layout else {
            return Ok(());
        };
        if find.layout.replace(stage.layouts) == Some(stage.layouts) {
            return Ok(());
        }
        let fonts = &stage.content.fonts(&stage.fonts);
        find.matches = find::search(layout, fonts, &find.text, find.match_case);
        let place = |found: &Match| find::place(layout, fonts, *found);
        let at = match find.go {
            Go::From(height) => {
                let below = |found| place(found).is_some_and(|area| area.y >= height);
                find.matches.iter().position(below).unwrap_or(0)
            }
            // After a change there may be fewer.
            Go::To(at) => (at as usize).min(find.matches.len().saturating_sub(1)),
        };
        find.go = Go::To(at as u32);
        let found = Found {
            count: find.matches.len() as u32,
            at: at as u32,
            place: (find.matches.get(at).and_then(place))
                .map(|area| (finite(area.y), finite(area.height))),
        };
        let number = find.number;
        self.tell(&FromPage::Found { number, found })
    }

    /// Lets scripts hear that the window looks at another part of the page, or that the mouse
    /// is over something else.
    fn look_changed(&mut self, look: Look) -> io::Result<()> {
        let old = self.heard.replace(look);
        let is = |same: fn(Look, Look) -> bool| old.is_some_and(|old| !same(old, look));
        if is(|a, b| (a.width, a.height) == (b.width, b.height)) {
            self.tell_scripts("resize");
        }
        if is(|a, b| a.scroll == b.scroll) {
            self.tell_scripts("scroll");
        }
        let moved = old.is_none_or(|old| old.pointer != look.pointer);
        let press = look.pointer.map(|(x, y)| Press {
            x,
            y,
            ..Press::default()
        });
        self.run(|scripts, page| (scripts.point(page, press, moved), ()));
        let now = Instant::now();
        // Observers look at the layout before each picture.
        if self.scripts.has_frame() && self.frame.is_none_or(|last| last + FRAME / 2 <= now) {
            self.frame = Some(now);
            self.run(|scripts, page| (scripts.frame(page), ()));
        }
        Ok(())
    }

    fn show(&mut self, number: u32, look: Look) -> io::Result<()> {
        self.look = Some(look);
        self.changed = false;
        self.hide(false);
        let Some(stage) = &mut self.stage else {
            return Ok(());
        };
        if viewport(&look) != stage.viewport {
            stage.viewport = viewport(&look);
            stage.layout = None;
            self.painted = None;
        }
        stage.look = look;
        // The next part of a growing page is shown when it is complete enough.
        let current = self.complete.is_some();
        self.lay_out(current)?;
        // What is under the mouse can change the styles.
        if let Some(stage) = &mut self.stage {
            stage.use_page(|desk| desk.autofocus());
            let quick = stage.content.is_quick();
            stage.use_page(|desk| desk.follow_mouse());
            let changes = stage.content.changes;
            stage.use_page(|desk| desk.hover(look.pointer, quick));
            // That only leads to other styles.
            stage.content.soft += stage.content.changes - changes;
        }
        if self.is_scripted() {
            self.look_changed(look)?;
        }
        if let Some(stage) = &mut self.stage {
            // Whatever moves is painted where it is at this moment.
            let start = Instant::now();
            let layouts = stage.layouts;
            if stage.advance() {
                self.moved = Some(start);
            }
            if stage.layout.is_none() && current {
                stage.lay_out();
                self.move_effort = start.elapsed();
            } else if stage.layouts == layouts {
                self.move_effort = Duration::ZERO;
            }
        }
        self.tell_motion();
        self.lay_out(current)?;
        self.search()?;
        let Some(stage) = &mut self.stage else {
            return Ok(());
        };
        let content = &mut stage.content;
        if stage.layout.is_none() {
            return Ok(());
        }
        if current {
            self.told = content.changes;
            self.laid = Some(Instant::now());
        }
        // Whatever scripts have changed has to be painted again.
        let drawn = (content.changes - content.soft, stage.layouts);
        let old = std::mem::replace(&mut self.drawn, drawn);
        let is_marked = self.find.is_some() || !content.selection().is_empty();
        let has_ring = content.forms.has_above() && old.1 != drawn.1;
        let damage = if old.0 == drawn.0 && !is_marked && !has_ring && !content.has_popup() {
            stage.damage()
        } else {
            stage.damage();
            None
        };
        let Some(layout) = &stage.layout else {
            return Ok(());
        };
        let content = &mut stage.content;
        let end = (layout.height - look.height).max(0.0);
        let scroll = look.scroll.clamp(0.0, end);
        let first = fang_paint::first_row(scroll, look.scale);
        let place = Look {
            pointer: None,
            scroll: first,
            ..look
        };
        let mut painted = None;
        if let Some(canvas) = &mut self.canvas {
            let (width, height) = (canvas.width as usize, canvas.height as usize);
            let pixels = canvas.pixels();
            let fixed = layout.has_fixed_pictures();
            let old = self.painted.filter(|old| {
                let same = Look {
                    scroll: first,
                    ..*old
                };
                same == place && !content.has_popup() && (!fixed || *old == place)
            });
            let areas = damage.and_then(|places| {
                damage::areas(&places, look.scale, first, (width, height))
            });
            // Only the rows that come into view are painted, and what looks different.
            let (rows, areas) = match (old, areas) {
                (Some(old), Some(areas)) => {
                    let by = (first - old.scroll) as i64;
                    (move_rows(pixels, width, height, by), areas)
                }
                _ => (0..height, Vec::new()),
            };
            let whole = Area {
                x: 0,
                y: 0,
                width,
                height,
            };
            painted = if rows.is_empty() {
                areas.iter().copied().reduce(|all, area| all.join(&area))
            } else {
                Some(whole)
            };
            let (fonts, scale) = (&content.fonts(&stage.fonts), look.scale);
            for area in &areas {
                let mut part = vec![0; area.width * area.height];
                let mut canvas = fang_paint::Canvas {
                    pixels: &mut part,
                    width: area.width,
                    height: area.height,
                };
                let corner = (area.x, area.y);
                content.paint_part(layout, fonts, scale, (corner, first), &mut canvas);
                let rows = pixels[area.y * width..].chunks_mut(width);
                for (row, part) in rows.zip(part.chunks(area.width)) {
                    row[area.x..area.x + area.width].copy_from_slice(part);
                }
            }
            if !rows.is_empty() {
                let scroll = (first + rows.start as f32) / scale;
                let mut canvas = fang_paint::Canvas {
                    pixels: &mut pixels[rows.start * width..rows.end * width],
                    width,
                    height: rows.len(),
                };
                content.paint(layout, fonts, scroll, scale, &mut canvas);
                if let Some(find) = &self.find
                    && let Go::To(at) = find.go
                {
                    let matches = (&find.matches[..], at as usize);
                    find::draw(layout, fonts, matches, scroll, scale, &mut canvas);
                }
                let selection = content.selection();
                if !selection.is_empty() {
                    select::draw(layout, fonts, selection.range(), scroll, scale, &mut canvas);
                }
                content.paint_above(layout, fonts, scroll, scale, &mut canvas);
            }
            if painted.is_some() {
                let kept = rows.len() < height;
                let pictures = &content.pictures;
                pictures.release_hidden(first, height as f32, kept);
            }
            self.painted = Some(place);
            stage.painted = Some(first / scale..(first + height as f32) / scale);
        }
        let known = content.status(layout, &stage.fonts, look);
        let (link, mut status) = known.unwrap_or((None, Status::default()));
        status.clicks = content.scripted;
        status.keys = self.scripts.hears(&["keydown", "keypress", "keyup"]);
        let link = link.filter(|(url, _)| url.as_str().len() <= MAX_URL);
        let (link, save) = link.map_or((None, None), |(url, save)| (Some(url.into()), save));
        self.height = finite(layout.height);
        for url in content.pictures.wanted(layout, scroll, look.height) {
            self.ask(Wanted::Image, url, 0)?;
        }
        let waiting = self.waiting();
        self.waited = waiting > 0;
        self.tell(&FromPage::Shown {
            number,
            painted: painted.map(|area| Painted {
                x: area.x as u32,
                y: area.y as u32,
                width: area.width as u32,
                height: area.height as u32,
            }),
            height: self.height,
            waiting: waiting as u32,
            link,
            save,
            status,
        })
    }
}

/// Moves the picture up by `by` rows, or down if that is negative. Returns the rows that have
/// to be painted.
fn move_rows(pixels: &mut [u32], width: usize, height: usize, by: i64) -> Range<usize> {
    let distance = by.unsigned_abs() as usize;
    if distance >= height {
        return 0..height;
    }
    let (kept, all) = ((height - distance) * width, height * width);
    if by >= 0 {
        pixels.copy_within(distance * width..all, 0);
        height - distance..height
    } else {
        pixels.copy_within(..kept, distance * width);
        0..distance
    }
}

/// How scripts call a key: its name, its place on the keyboard and its number.
fn names(key: Key) -> (&'static str, &'static str, u32) {
    match key {
        Key::Enter => ("Enter", "Enter", 13),
        Key::Space => (" ", "Space", 32),
        Key::Escape => ("Escape", "Escape", 27),
        Key::Tab => ("Tab", "Tab", 9),
        Key::Backspace => ("Backspace", "Backspace", 8),
        Key::Delete => ("Delete", "Delete", 46),
        Key::Left => ("ArrowLeft", "ArrowLeft", 37),
        Key::Right => ("ArrowRight", "ArrowRight", 39),
        Key::Up => ("ArrowUp", "ArrowUp", 38),
        Key::Down => ("ArrowDown", "ArrowDown", 40),
        Key::Home => ("Home", "Home", 36),
        Key::End => ("End", "End", 35),
        Key::PageUp => ("PageUp", "PageUp", 33),
        Key::PageDown => ("PageDown", "PageDown", 34),
        Key::SelectAll => ("a", "KeyA", 65),
        Key::Copy => ("c", "KeyC", 67),
        Key::Cut => ("x", "KeyX", 88),
        Key::Undo => ("z", "KeyZ", 90),
        Key::Redo => ("y", "KeyY", 89),
    }
}

/// The picture of a site in the size that the browser process wants.
fn icon(bytes: &[u8]) -> Option<Icon> {
    let image = fang_image::decode(bytes, Some((ICON_SIDE, ICON_SIDE)), &ICON_LIMITS).ok()?;
    Some(Icon {
        width: image.width,
        height: image.height,
        pixels: image.pixels,
    })
}

/// Strange styles can lead to heights that the protocol does not allow.
fn finite(height: f32) -> f32 {
    if height.is_nan() {
        0.0
    } else {
        height.clamp(0.0, 1e9)
    }
}

#[cfg(test)]
mod tests {
    use super::move_rows;

    #[test]
    fn moves_rows() {
        let moved = |by| {
            let mut pixels = [1, 1, 2, 2, 3, 3];
            (move_rows(&mut pixels, 2, 3, by), pixels)
        };
        assert_eq!(moved(1), (2..3, [2, 2, 3, 3, 3, 3]));
        assert_eq!(moved(-2), (0..2, [1, 1, 2, 2, 1, 1]));
        assert_eq!(moved(0), (3..3, [1, 1, 2, 2, 3, 3]));
        for far in [3, -3, i64::MIN, i64::MAX] {
            assert_eq!(moved(far), (0..3, [1, 1, 2, 2, 3, 3]));
        }
    }
}
