//! The browser side of a page: starts its process, loads what it may have and shows what it
//! paints.
//!
//! Nothing here parses the bytes of a page. Every message from a page process is treated as
//! hostile. The address of the page and all rights come from this side, never from a message.

use crate::asks::{self, Asks, Place, Wish};
use crate::content::{is_html, mime};
use crate::downloads::{Starter, Turned, name::is_attachment};
use crate::fonts::{self, MAX_DOWNLOADS, MAX_INSTALLED};
use crate::loader::{Loader, Visit};
use crate::pictures::MAX_PICTURES;
use crate::post::Post;
use crate::renderer;
use crate::stage::is_part_of;
use crate::storage::{TabArea, domain};
use crate::strings::strings;
use crate::tabs::is_web;
use fang_forms::File;
use fang_image::Format;
use fang_net::{CacheMode, Cancel, Error, Kind, Partial, Receiver, Request, Response, Url};
use fang_sandbox::forms::{Input, MAX_FILES as MAX_CHOSEN, Pick, Status, Submission};
use fang_sandbox::message::{
    Found, FromPage, Go, Icon, Look, MAX_FIND, MAX_URL, ToPage, VERSION, Wanted,
};
use fang_sandbox::target::Target;
use fang_sandbox::web::{Change, MAX_AREA};
use fang_sandbox::{Frame, Mode, Process};
use fang_shields::Log;
use fang_store::icon_site;
use std::collections::VecDeque;
use std::io::{self, BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

/// A page process may not ask for more. Honest ones stop there, which is a lot for pictures,
/// scripts, style sheets and fonts together.
pub const MAX_FILES: usize = MAX_PICTURES + MAX_DOWNLOADS + 2000;
const MAX_NAMES: usize = 64;
const DOWNLOADS: usize = 6;
/// An honest page asks once for each of the two, unless it is started again.
const MAX_AREAS: usize = 10;
/// Changes for a page that does not read them. Then it gets no more.
const MAX_PENDING: usize = 4 * MAX_AREA;
/// Steps that the window has not seen yet, and bytes in them.
const MAX_STEPS: usize = 50;
const MAX_STATES: usize = 4 << 20;
/// A page that does not answer for so long probably never will. Longer than a script may run
/// at a time, because such a page goes on when the script was stopped.
const HUNG: Duration = Duration::from_secs(8);

static MODE: OnceLock<Mode> = OnceLock::new();

/// Runs pages with all rights. For developers only, and the window says so.
pub fn turn_sandbox_off() {
    let _ = MODE.set(Mode::Open);
}

/// Whether lines that scripts write for developers are printed.
pub fn has_console() -> bool {
    static CONSOLE: OnceLock<bool> = OnceLock::new();
    *CONSOLE.get_or_init(|| std::env::var_os("FANG_CONSOLE").is_some())
}

pub fn is_sandboxed() -> bool {
    *MODE.get_or_init(|| Mode::Locked) == Mode::Locked
}

/// All pages that have a process, to count their memory.
static PAGES: Mutex<Vec<Weak<Link>>> = Mutex::new(Vec::new());

/// RAM in bytes of all page processes.
pub fn memory() -> u64 {
    let mut pages = PAGES.lock().unwrap_or_else(PoisonError::into_inner);
    pages.retain(|page| page.strong_count() > 0);
    let pages = pages.iter().filter_map(Weak::upgrade);
    // One that has already ended uses nothing.
    let used = pages.filter_map(|page| fang_sandbox::memory(Some(page.process.get()?)));
    used.sum()
}

/// All pages of one site, or of all sites, have to forget what they know of `localStorage`.
pub fn storage_cleared(loader: &Loader, site: Option<&str>) {
    tell_pages(loader, None, vec![Change::Clear], |url| {
        site.is_none_or(|site| domain(url) == site)
    });
}

/// Tells pages about changes of `localStorage`, except the one that made them.
fn tell_pages(
    loader: &Loader,
    except: Option<&Link>,
    changes: Vec<Change>,
    concerns: impl Fn(&Url) -> bool,
) {
    let mut pages = PAGES.lock().unwrap_or_else(PoisonError::into_inner);
    pages.retain(|page| page.strong_count() > 0);
    let pages: Vec<_> = pages.iter().filter_map(Weak::upgrade).collect();
    let is = |one: &Link, other: Option<&Link>| other.is_some_and(|other| std::ptr::eq(one, other));
    let from = except.map(|link| link.state().url.to_string());
    let size = size_of_changes(&changes);
    for page in pages {
        if !std::ptr::eq(page.loader, loader) || is(&page, except) {
            continue;
        }
        let url = {
            let state = page.state();
            state.scripts.then(|| state.url.clone())
        };
        let Some(url) = url.filter(&concerns) else {
            continue;
        };
        if page.pending.load(Ordering::SeqCst) + size <= MAX_PENDING {
            page.pending.fetch_add(size, Ordering::SeqCst);
            let from = from.clone().unwrap_or_else(|| url.into());
            let _ = page.send.send(ToPage::Kept(changes.clone(), from));
        }
    }
}

fn size_of_changes(changes: &[Change]) -> usize {
    let sizes = changes.iter().map(|change| match change {
        Change::Clear => 1,
        Change::Set(name, value) => name.len() + value.len() + 1,
        Change::Remove(name) => name.len() + 1,
    });
    sizes.sum()
}

/// Why there is no page.
#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    Load(String),
    /// There is no secure connection to this http address, and the settings want one.
    Insecure(Url),
    /// A type of file that cannot be shown.
    Unsupported(String),
    Crashed,
    /// The process without rights could not be started. The page is not shown instead.
    Sandbox(String),
    /// This page is the answer to a form, which is not sent again on its own. The person can
    /// decide to, unless what was entered is already forgotten.
    Resend(bool),
}

pub enum Event {
    /// The page with this number, or the first part of it, can be shown.
    Page(u64, Box<Loaded>),
    /// [`Loaded::update`] has something new.
    News(u64),
}

pub type Notify = Arc<dyn Fn(Event) + Send + Sync>;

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

/// What to load, and how.
pub struct Order {
    pub url: Url,
    /// The page with the link that led here.
    pub from: Option<Url>,
    /// What a form sends.
    pub post: Option<Arc<Post>>,
    /// There is a password in the address, so it is not written anywhere.
    pub secret: bool,
    pub reload: Reload,
    /// How the page will be shown.
    pub look: Look,
    /// A site and the address of its icon, if the tab has it already. It is not loaded again.
    pub icon: Option<(String, Url)>,
    /// Saves addresses that turn out to be files. Without it they are a problem.
    pub starter: Option<Starter>,
    /// How many steps the history of the tab has.
    pub steps: u32,
    /// What a script kept with this step, the last time that it was shown.
    pub state: Option<Arc<str>>,
    /// `sessionStorage` of the tab.
    pub area: Arc<TabArea>,
}

/// The page has another address, without having been loaded again.
pub struct Step {
    pub url: Url,
    pub state: Option<Arc<str>>,
    /// It takes the place of the current one.
    pub replace: bool,
}

/// How to reach a page process.
struct Connection {
    /// `None` in tests, where the page is a thread.
    process: Option<Process>,
    to: Box<dyn Write + Send>,
    from: Box<dyn Read + Send>,
}

type Connect = fn() -> io::Result<Connection>;

/// Tests of the window use a thread, because their own program is not a page process.
#[cfg(test)]
use tests::thread as start_process;

#[cfg(not(test))]
fn start_process() -> io::Result<Connection> {
    let mode = if is_sandboxed() {
        Mode::Locked
    } else {
        Mode::Open
    };
    let argument = match mode {
        Mode::Locked => "--page-process",
        Mode::Open => "--page-process-with-all-rights",
    };
    let page = fang_sandbox::start(&std::env::current_exe()?, argument, mode)?;
    Ok(Connection {
        process: Some(page.process),
        to: Box::new(page.to),
        from: Box::new(page.from),
    })
}

/// The entry of a page process. Returns `None` for other arguments.
pub fn page_process(arguments: &[&str]) -> Option<io::Result<()>> {
    match arguments {
        ["--page-process", read, write] => Some(renderer::main(read, write, true)),
        ["--page-process-with-all-rights", read, write] => Some(renderer::main(read, write, false)),
        _ => None,
    }
}

/// The picture of the site of a page.
pub struct PageIcon {
    /// `None` if it was in the page itself.
    pub url: Option<Url>,
    /// `None` if it cannot be shown.
    pub picture: Option<Icon>,
}

/// What a page wants from the browser. Only the newest of every kind counts, so a flood of them
/// has no effect. Whether something happens is decided by the window.
#[derive(Default)]
pub struct Wishes {
    pub submit: Option<Submission>,
    pub pick: Option<Pick>,
    pub copy: Option<String>,
    /// What is under the mouse, with the number of the question.
    pub target: Option<(u32, Target)>,
    /// A part of the page that should be visible: top and height.
    pub reveal: Option<(f32, f32)>,
    /// A script goes to another address.
    pub going: Option<Going>,
    /// A script scrolls to this height.
    pub scroll: Option<f32>,
    /// A script goes so many steps back or forward.
    pub go: Option<i32>,
}

/// Where a script wants to go.
pub struct Going {
    pub url: String,
    /// Without a way back to this page.
    pub replace: bool,
    pub new_tab: bool,
}

/// What the page process has told so far. The threads write it, the window reads it.
struct State {
    url: Url,
    /// The address that was loaded. Scripts can change the other one.
    document: Url,
    /// Changes of the address that the window has not seen.
    steps: Vec<Step>,
    title: String,
    complete: bool,
    height: f32,
    link: Option<Url>,
    save: Option<String>,
    /// Number of the last answered request to paint.
    answered: u32,
    waiting: u32,
    /// There are new pixels.
    painted: bool,
    /// The page has to be painted again.
    changed: bool,
    icon: Option<PageIcon>,
    /// The newest answer to a search, and its number.
    found: (u32, Found),
    status: Status,
    wishes: Wishes,
    /// The shown address was asked with POST.
    posted: bool,
    /// The page may run scripts.
    scripts: bool,
    problem: Option<Problem>,
    /// [`Event::Page`] was sent. It is sent only once.
    reported: bool,
    /// An [`Event::News`] is on its way, so a flood of messages does not flood the window.
    notified: bool,
    /// As much of the log as the window was told about.
    logged: usize,
    /// The files that the person chose on this page. The page only knows their numbers.
    files: Vec<PathBuf>,
}

/// What the threads of a page share with the window.
struct Link {
    id: u64,
    process: OnceLock<Process>,
    loader: &'static Loader,
    send: Sender<ToPage>,
    /// Bytes in `send` that other pages caused.
    pending: Arc<AtomicUsize>,
    /// `sessionStorage` of the tab.
    area: Arc<TabArea>,
    /// What the shields blocked on this page.
    log: Arc<Log>,
    closed: AtomicBool,
    /// Stops the downloads of files for the page.
    files: Cancel,
    asks: Asks,
    state: Mutex<State>,
    /// Signals a new `answered` or `problem`.
    answer: Condvar,
    notify: Notify,
    owner: OnceLock<Weak<Owner>>,
}

/// Ends the page process when neither the loading nor the shown page needs it.
struct Owner(Arc<Link>);

impl Drop for Owner {
    fn drop(&mut self) {
        self.0.close();
    }
}

impl Link {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.files.cancel();
        self.asks.close();
        // If it is being started right now, `serve` sees `closed`.
        if let Some(process) = self.process.get() {
            process.stop();
        }
    }

    /// Changes the state and tells the window, unless it already knows that there is news.
    fn change(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state();
        change(&mut state);
        let tell = state.reported && !std::mem::replace(&mut state.notified, true);
        drop(state);
        self.answer.notify_all();
        if tell {
            (self.notify)(Event::News(self.id));
        }
    }

    /// Gives the page to the window. Only the first call has an effect.
    fn report(&self, side: Option<Side>) {
        let mut state = self.state();
        if std::mem::replace(&mut state.reported, true) {
            return;
        }
        let loaded = Loaded::new(&state, side, self.log.clone());
        drop(state);
        (self.notify)(Event::Page(self.id, Box::new(loaded)));
    }

    /// Tells the window if more was blocked.
    fn tell_blocked(&self) {
        let changes = self.log.changes();
        if std::mem::replace(&mut self.state().logged, changes) != changes {
            self.change(|_| {});
        }
    }

    fn fail(&self, problem: Problem) {
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        self.close();
        self.change(|state| {
            state.problem.get_or_insert(problem);
            state.complete = true;
        });
        self.report(None);
    }
}

impl Place for Link {
    fn asks(&self) -> &Asks {
        &self.asks
    }

    fn url(&self) -> Url {
        self.state().url.clone()
    }

    fn log(&self) -> &Log {
        &self.log
    }

    fn file(&self, number: u32) -> Option<PathBuf> {
        let at = (number as usize).checked_sub(1)?;
        self.state().files.get(at).cloned()
    }

    fn tell_blocked(&self) {
        Link::tell_blocked(self);
    }
}

/// A page that is being loaded. Dropping it stops the download. The part that is already
/// shown stays.
pub struct Loading {
    pub id: u64,
    document: Cancel,
    _owner: Arc<Owner>,
}

impl Loading {
    /// It turned out to be a file, which arrives without the tab.
    pub fn let_go(mut self) {
        self.document = Cancel::new();
    }
}

impl Drop for Loading {
    fn drop(&mut self) {
        self.document.cancel();
    }
}

/// Starts to load a page. The events will have the number `id`.
pub fn load(id: u64, order: Order, notify: Notify) -> Loading {
    load_with(Loader::shared(), start_process, id, order, notify)
}

fn load_with(
    loader: &'static Loader,
    connect: Connect,
    id: u64,
    order: Order,
    notify: Notify,
) -> Loading {
    let log = loader.shields().start_page();
    if order.secret {
        log.hide_addresses();
    }
    let (send, messages) = mpsc::channel();
    loader.watch(&order.area);
    let link = Arc::new(Link {
        id,
        process: OnceLock::new(),
        loader,
        send: send.clone(),
        pending: Arc::default(),
        area: order.area.clone(),
        log,
        closed: AtomicBool::new(false),
        files: Cancel::new(),
        asks: Asks::default(),
        state: Mutex::new(State {
            url: order.url.clone(),
            document: order.url.clone(),
            steps: Vec::new(),
            title: String::new(),
            complete: false,
            height: 0.0,
            link: None,
            save: None,
            answered: 0,
            waiting: 0,
            painted: false,
            changed: false,
            icon: None,
            found: Default::default(),
            status: Status::default(),
            wishes: Wishes::default(),
            posted: order.post.is_some(),
            scripts: false,
            problem: None,
            reported: false,
            notified: false,
            logged: 0,
            files: Vec::new(),
        }),
        answer: Condvar::new(),
        notify,
        owner: OnceLock::new(),
    });
    let owner = Arc::new(Owner(link.clone()));
    let _ = link.owner.set(Arc::downgrade(&owner));
    let mut pages = PAGES.lock().unwrap_or_else(PoisonError::into_inner);
    pages.retain(|page| page.strong_count() > 0);
    pages.push(Arc::downgrade(&link));
    drop(pages);
    let document = Cancel::new();
    let loading = Loading {
        id,
        document: document.clone(),
        _owner: owner,
    };
    // The process starts while the server is still thinking, so it costs no time.
    let (serving, sender, cache) = (link.clone(), send.clone(), order.reload.files());
    let known = order.icon.clone();
    std::thread::spawn(move || {
        let icons = Icons {
            known,
            ..Icons::default()
        };
        serve(&serving, loader, (cache, icons), connect, sender, messages);
    });
    std::thread::spawn(move || {
        let mut feed = Feed {
            link: &link,
            send,
            from: order.from.clone(),
            look: order.look,
            sent: None,
            posted: false,
            steps: order.steps,
            state: (order.url.clone(), order.state.clone()),
        };
        feed.load(loader, &order, &document);
    });
    loading
}

/// Whether a page process can show this type.
fn is_supported(kind: &str) -> bool {
    is_html(kind) || mime(kind).starts_with("text/") || mime(kind) == "application/json"
}

/// The start of a `Content-Type`, because the protocol has a limit.
fn short(kind: &str) -> String {
    kind[..kind.floor_char_boundary(1000)].to_owned()
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let mut headers = headers.iter();
    let found = headers.find(|(known, _)| known.eq_ignore_ascii_case(name));
    found.map(|(_, value)| value.as_str())
}

fn kind_of(headers: &[(String, String)]) -> &str {
    header(headers, "content-type").unwrap_or("text/html")
}

/// Decides whether an answer is shown or saved.
struct Reader<'a, 'b> {
    feed: &'a mut Feed<'b>,
    loader: &'a Loader,
    order: &'a Order,
    cancel: &'a Cancel,
    file: Option<Turned>,
}

impl Receiver for Reader<'_, '_> {
    fn takes(&mut self, answer: Partial) -> bool {
        let kind = kind_of(answer.headers);
        let saved = is_attachment(header(answer.headers, "content-disposition"))
            || !(is_supported(kind) || is_picture(kind));
        // Errors with an odd type say nothing that is worth a file.
        let Some(starter) = self.order.starter.as_ref().filter(|_| saved) else {
            return false;
        };
        if !(200..300).contains(&answer.status) {
            return false;
        }
        self.file = Some(Turned::new(
            starter,
            &answer,
            self.feed.link.id,
            (self.order.from.as_ref(), self.order.secret),
            self.cancel,
            &self.feed.link.log,
        ));
        true
    }

    fn piece(&mut self, piece: &[u8]) -> io::Result<()> {
        match &mut self.file {
            Some(file) => file.receiver().piece(piece),
            None => Ok(()),
        }
    }

    fn show(&mut self, answer: Partial) {
        let kind = kind_of(answer.headers);
        self.feed.posted = answer.method == "POST";
        if is_supported(kind) {
            self.feed.add(self.loader, answer.url, kind, answer.body);
        }
    }
}

/// Whether the type is a picture that a page of its own can show.
fn is_picture(kind: &str) -> bool {
    matches!(
        &*mime(kind),
        "image/png"
            | "image/jpeg"
            | "image/gif"
            | "image/webp"
            | "image/svg+xml"
            | "image/bmp"
            | "image/x-icon"
            | "image/vnd.microsoft.icon"
    )
}

/// A page with nothing but this picture. It comes from the cache if the server allows that.
fn picture_page(url: &Url) -> String {
    let url = url.as_str().replace('&', "&amp;").replace('"', "&quot;");
    let title = url.rsplit('/').next().unwrap_or("").replace('<', "&lt;");
    format!(
        "<!doctype html><title>{title}</title><style>body{{margin:0;background:#0e0e0e;\
         text-align:center}}img{{max-width:100%}}</style><img src=\"{url}\">"
    )
}

/// Passes the document on while it arrives.
struct Feed<'a> {
    link: &'a Link,
    send: Sender<ToPage>,
    from: Option<Url>,
    look: Look,
    /// The address, and how much of the body the page process has.
    sent: Option<(Url, usize)>,
    posted: bool,
    steps: u32,
    /// What a script kept at this address.
    state: (Url, Option<Arc<str>>),
}

impl Feed<'_> {
    fn load(&mut self, loader: &'static Loader, order: &Order, cancel: &Cancel) {
        let post = match order.post.as_ref().map(|post| (post, post.read())) {
            Some((_, Err(error))) => {
                let detail = strings().file_unreadable.replace("{}", &error.to_string());
                return self.link.fail(Problem::Load(detail));
            }
            Some((post, Ok(body))) => Some((&*post.kind, body)),
            None => None,
        };
        let cache = if order.secret {
            CacheMode::Off
        } else {
            order.reload.page()
        };
        let log = self.link.log.clone();
        let visit = Visit {
            url: &order.url,
            from: order.from.as_ref(),
            post,
            cache,
            cancel,
            log: &log,
        };
        let mut reader = Reader {
            feed: self,
            loader,
            order,
            cancel,
            file: None,
        };
        let result = loader.page(visit, &mut reader);
        if let Some(file) = reader.file {
            // This thread belongs to the download from now on.
            return file.end(result, loader);
        }
        match result {
            Ok(response) => {
                let kind = kind_of(&response.headers);
                self.posted = response.method == "POST";
                if is_supported(kind) {
                    self.add(loader, &response.url, kind, &response.body);
                    let _ = self.send.send(ToPage::End);
                } else if is_picture(kind) {
                    let page = picture_page(&response.url);
                    let kind = "text/html; charset=utf-8";
                    self.add(loader, &response.url, kind, page.as_bytes());
                    let _ = self.send.send(ToPage::End);
                } else {
                    self.link.change(|state| {
                        state.document = response.url.clone();
                        state.url = response.url;
                        state.posted = self.posted;
                    });
                    self.link.fail(Problem::Unsupported(mime(kind)));
                }
            }
            // What is already visible stays when the connection breaks.
            Err(_) if self.link.state().reported => {
                let _ = self.send.send(ToPage::End);
            }
            Err(error) => {
                let plain = log.trying().filter(|_| error == Error::Insecure);
                let Some(url) = plain else {
                    return self
                        .link
                        .fail(Problem::Load(crate::network::explain(&error)));
                };
                if order.post.is_some() {
                    self.link.change(|state| {
                        // The form is only kept for later if no server has it yet.
                        state.posted = !log.redirected();
                        if log.redirected() {
                            state.url = url.clone();
                            state.document = url.clone();
                        }
                    });
                }
                self.link.fail(Problem::Insecure(url));
            }
        }
    }

    fn add(&mut self, loader: &Loader, url: &Url, kind: &str, body: &[u8]) {
        let same = self
            .sent
            .take()
            .filter(|(from, sent)| from == url && *sent <= body.len());
        let sent = match same {
            Some((_, sent)) => sent,
            None if url.as_str().len() > MAX_URL => {
                let detail = "The address is too long".to_owned();
                return self.link.fail(Problem::Load(detail));
            }
            None => {
                // Before anything of the page can run.
                let scripts = !loader.shields().rules_on(url).no_scripts;
                self.link.change(|state| {
                    state.url = url.clone();
                    state.document = url.clone();
                    state.steps.clear();
                    state.posted = self.posted;
                    state.scripts = scripts;
                });
                // Another site only learns as much as its server did.
                let from = self.from.as_ref();
                let from = from.and_then(|from| Request::link(url.clone(), from).referer());
                // A redirect to another origin must not tell it what this one kept.
                let (own, state) = &self.state;
                let state = state.as_deref().filter(|_| own.origin() == url.origin());
                let _ = self.send.send(ToPage::Open {
                    url: url.as_str().to_owned(),
                    kind: short(kind),
                    look: self.look,
                    from: from
                        .filter(|from| from.len() <= MAX_URL)
                        .unwrap_or_default(),
                    scripts,
                    log: has_console(),
                    steps: self.steps,
                    state: state.map(str::to_owned),
                });
                0
            }
        };
        if sent < body.len() {
            let _ = self.send.send(ToPage::Body(body[sent..].to_vec()));
        }
        self.sent = Some((url.clone(), body.len()));
    }
}

/// Starts the page process and answers its messages until it ends.
fn serve(
    link: &Arc<Link>,
    loader: &'static Loader,
    (cache, icons): (CacheMode, Icons),
    connect: Connect,
    send: Sender<ToPage>,
    messages: mpsc::Receiver<ToPage>,
) {
    let Connection { process, to, from } = match connect() {
        Ok(connection) => connection,
        Err(error) => return link.fail(Problem::Sandbox(error.to_string())),
    };
    if let Some(process) = process {
        let process = link.process.get_or_init(|| process);
        if link.closed.load(Ordering::SeqCst) {
            return process.stop();
        }
    }
    let mut from = BufReader::new(from);
    // It says this after it gave up its rights. Nothing from the web is sent to it before.
    match FromPage::receive(&mut from) {
        Ok(FromPage::Hello { version: VERSION }) => {}
        _ => return link.fail(Problem::Sandbox("the page process did not start".into())),
    }
    let to: Pipe = Arc::new(Mutex::new(to));
    let (writer, pending) = (to.clone(), link.pending.clone());
    // Writing can block for as long as the page is busy, so the window never does it.
    std::thread::spawn(move || {
        while let Ok(message) = messages.recv()
            && write(&writer, &message).is_ok()
        {
            if let ToPage::Kept(changes, _) = &message {
                pending.fetch_sub(size_of_changes(changes), Ordering::SeqCst);
            }
        }
    });
    let mut files = Files {
        link: link.clone(),
        loader,
        cache,
        to,
        asked: 0,
        names: 0,
        areas: 0,
        icons,
        fonts: 0,
        copies: fonts::MAX_COPIED,
        queue: Arc::default(),
    };
    while let Ok(message) = FromPage::receive(&mut from)
        && files.answer(message, &send).is_some()
    {}
    link.fail(Problem::Crashed);
}

pub type Pipe = Arc<Mutex<Box<dyn Write + Send>>>;

pub fn write(to: &Pipe, message: &ToPage) -> io::Result<()> {
    message.send(&mut *to.lock().unwrap_or_else(PoisonError::into_inner))
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<(u32, Wanted, Url)>,
    threads: usize,
}

/// The rules for the icon of a page: one request and one answer.
#[derive(Default)]
struct Icons {
    /// See [`Order::icon`].
    known: Option<(String, Url)>,
    asked: Option<Url>,
    answered: bool,
    /// The tab keeps the icon that it has.
    kept: bool,
}

/// Answers the messages of a page process.
struct Files {
    link: Arc<Link>,
    loader: &'static Loader,
    cache: CacheMode,
    to: Pipe,
    asked: usize,
    names: usize,
    /// How often the page asked for what its origin keeps.
    areas: usize,
    icons: Icons,
    fonts: usize,
    /// Bytes of fonts that may still be copied.
    copies: u64,
    queue: Arc<Mutex<Queue>>,
}

impl Files {
    /// `None` for a message that an honest page process never sends.
    fn answer(&mut self, message: FromPage, send: &Sender<ToPage>) -> Option<()> {
        match message {
            FromPage::Hello { .. } => return None,
            FromPage::Ask { id, kind, url } => {
                self.asked += 1;
                if self.asked > MAX_FILES {
                    return None;
                }
                // The network client checks the scheme, the port and mixed content.
                let url = Url::parse(&url).ok()?;
                if kind == Wanted::Icon {
                    if self.icons.asked.replace(url.clone()).is_some() {
                        return None;
                    }
                    let site = icon_site(self.link.state().url.as_str());
                    if self.icons.known.take() == Some((site, url.clone())) {
                        self.icons.kept = true;
                        let (kind, body) = (String::new(), None);
                        return send.send(ToPage::File { id, kind, body }).ok();
                    }
                }
                self.load(id, kind, url);
            }
            FromPage::Names { classes, ids } => {
                self.names += 1;
                if self.names > MAX_NAMES {
                    return None;
                }
                let page = self.link.state().url.clone();
                let classes = classes.iter().map(String::as_str);
                let ids = ids.iter().map(String::as_str);
                let css = self.loader.hiding_css(&page, classes, ids);
                send.send(ToPage::Hiding(css)).ok()?;
            }
            FromPage::Loaded {
                title,
                complete,
                height,
            } => {
                self.link.change(|state| {
                    // Control characters could break the lines of the interface.
                    state.title = title.replace(char::is_control, " ");
                    state.complete = complete;
                    state.height = height;
                    state.changed = true;
                });
                let owner = self.link.owner.get().and_then(Weak::upgrade)?;
                self.link.report(Some(Side::new(owner, send.clone())));
            }
            FromPage::Changed => self.link.change(|state| state.changed = true),
            FromPage::Shown {
                number,
                painted,
                height,
                waiting,
                link,
                save,
                status,
            } => {
                let link = link.and_then(|link| Url::parse(&link).ok());
                self.link.change(|state| {
                    state.answered = number;
                    state.painted |= painted;
                    state.height = height;
                    state.waiting = waiting;
                    // Only web addresses can be opened from a page.
                    state.link = link.filter(is_web);
                    state.save = save;
                    state.status = status;
                });
            }
            FromPage::Submit(submission) => {
                self.link
                    .change(|state| state.wishes.submit = Some(submission));
            }
            FromPage::Pick(pick) => {
                self.link.change(|state| state.wishes.pick = Some(pick));
            }
            FromPage::Copy(text) => {
                self.link.change(|state| state.wishes.copy = Some(text.0));
            }
            FromPage::Reveal { y, height } => {
                self.link
                    .change(|state| state.wishes.reveal = Some((y, height)));
            }
            FromPage::Target { number, target } => {
                self.link
                    .change(|state| state.wishes.target = Some((number, target)));
            }
            FromPage::Cookies => {
                let text = self.loader.script_cookies(&self.page_with_scripts()?);
                write(&self.to, &ToPage::Cookies(text)).ok()?;
            }
            FromPage::SetCookie(text) => {
                self.loader
                    .set_script_cookie(&self.page_with_scripts()?, &text);
            }
            FromPage::Navigate {
                url,
                replace,
                new_tab,
            } => {
                self.page_with_scripts()?;
                let going = Going {
                    url,
                    replace,
                    new_tab,
                };
                self.link.change(|state| state.wishes.going = Some(going));
            }
            FromPage::Scroll(y) => {
                self.link.change(|state| state.wishes.scroll = Some(y));
            }
            FromPage::Log(text) => {
                if !has_console() {
                    return None;
                }
                // Escape sequences could do something to the terminal.
                let text = text.replace(|c: char| c.is_control() && c != '\n', " ");
                let _ = writeln!(io::stderr(), "page {}: {text}", self.link.id);
            }
            FromPage::Fetch(id, ask) => {
                self.page_with_scripts()?;
                asks::start(&self.link, self.loader, &self.to, id, Wish::Ask(ask))?;
            }
            FromPage::Read {
                id,
                file,
                start,
                length,
            } => {
                self.page_with_scripts()?;
                let wish = Wish::Read {
                    file,
                    start,
                    length,
                };
                asks::start(&self.link, self.loader, &self.to, id, wish)?;
            }
            FromPage::Abort(id) => self.link.asks.abort(id),
            FromPage::Area { always } => {
                self.areas += 1;
                if self.areas > MAX_AREAS {
                    return None;
                }
                let page = self.page_with_scripts()?;
                let tab = (!always).then_some(&*self.link.area);
                // Later changes of other pages come after it.
                let answer = |pairs| send.send(ToPage::Area(pairs)).ok();
                self.loader.read_area(&page, tab, answer)?;
            }
            FromPage::Keep { always, changes } => {
                let page = self.page_with_scripts()?;
                let tab = (!always).then_some(&*self.link.area);
                let origin = page.origin();
                self.loader.change_area(&page, tab, changes, |changes| {
                    let same = |url: &Url| url.origin() == origin;
                    tell_pages(self.loader, Some(&self.link), changes, same);
                });
            }
            FromPage::Step {
                url,
                state,
                replace,
            } => {
                let url = Url::parse(&url).ok()?;
                let mut allowed = false;
                self.link.change(|link| {
                    allowed = may_show(&link.url, &url, link.scripts);
                    if allowed {
                        link.url = url.clone();
                        let state = state.map(Arc::from).filter(|_| link.scripts);
                        let step = Step {
                            url,
                            state,
                            replace,
                        };
                        add_step(&mut link.steps, step);
                    }
                });
                allowed.then_some(())?;
            }
            FromPage::Go(by) => {
                self.page_with_scripts()?;
                self.link.change(|state| state.wishes.go = Some(by));
            }
            FromPage::Found { number, found } => {
                self.link.change(|state| state.found = (number, found));
            }
            FromPage::Icon(picture) => {
                if std::mem::replace(&mut self.icons.answered, true) {
                    return None;
                }
                let url = self.icons.asked.clone();
                if !self.icons.kept {
                    let icon = PageIcon { url, picture };
                    self.link.change(|state| state.icon = Some(icon));
                }
            }
            FromPage::Font { name, style } => {
                self.fonts += 1;
                if self.fonts > MAX_INSTALLED {
                    return None;
                }
                let font = fonts::open(name, style, self.link.process.get(), &mut self.copies);
                write(&self.to, &ToPage::Font(font)).ok()?;
            }
        }
        Some(())
    }

    /// The address of the page, which only this side decides. `None` if it runs no scripts.
    fn page_with_scripts(&self) -> Option<Url> {
        let state = self.link.state();
        state.scripts.then(|| state.url.clone())
    }

    fn load(&self, id: u32, kind: Wanted, url: Url) {
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        queue.waiting.push_back((id, kind, url));
        if queue.threads == DOWNLOADS {
            return;
        }
        queue.threads += 1;
        let (link, loader, to) = (self.link.clone(), self.loader, self.to.clone());
        let (queue, cache) = (self.queue.clone(), self.cache);
        std::thread::spawn(move || {
            loop {
                let mut waiting = queue.lock().unwrap_or_else(PoisonError::into_inner);
                let Some((id, kind, url)) = waiting.waiting.pop_front() else {
                    waiting.threads -= 1;
                    return;
                };
                drop(waiting);
                let top = link.state().url.clone();
                // Writes to the pipe itself, so that a page that does not read its files
                // gets no more of them, and they do not fill the RAM here.
                let answer = fetch(loader, (kind, url), (&top, &link.log), &link.files, cache);
                link.tell_blocked();
                let (kind, body) = answer.map_or((String::new(), None), |(kind, body)| {
                    (short(&kind), Some(body))
                });
                let _ = write(&to, &ToPage::File { id, kind, body });
            }
        });
    }
}

/// Whether a page at `from` may show `to` as its address. Without scripts only links to its
/// parts can do that.
fn may_show(from: &Url, to: &Url, scripts: bool) -> bool {
    is_web(to)
        && from.origin() == to.origin()
        && (from.username(), from.password()) == (to.username(), to.password())
        && (scripts || is_part_of(to, from))
}

/// A page cannot fill the RAM with steps while the window is busy.
fn add_step(steps: &mut Vec<Step>, step: Step) {
    if step.replace
        && let Some(last) = steps.last_mut()
    {
        let replace = last.replace;
        *last = Step { replace, ..step };
    } else {
        steps.push(step);
    }
    let size = |steps: &[Step]| -> usize {
        let states = steps.iter().filter_map(|step| step.state.as_ref());
        states.map(|state| state.len()).sum()
    };
    while steps.len() > MAX_STEPS || steps.len() > 1 && size(steps) > MAX_STATES {
        steps.remove(0);
    }
}

/// Loads a file for a page, if the page may have it.
fn fetch(
    loader: &Loader,
    (kind, url): (Wanted, Url),
    top: (&Url, &Log),
    cancel: &Cancel,
    cache: CacheMode,
) -> Option<(String, Vec<u8>)> {
    let response = match kind {
        Wanted::Style => loader.resource(Kind::Style, url, top, cancel, cache),
        Wanted::Image => loader.resource(Kind::Image, url, top, cancel, cache),
        Wanted::Icon => loader.icon(url, top, cancel, cache),
        Wanted::Font => loader.resource(Kind::Font, url, top, cancel, cache),
        Wanted::Script => loader.resource(Kind::Script, url, top, cancel, cache),
        Wanted::Module => loader.module(url, top, cancel, cache),
    };
    let response = response.ok()?;
    may_have(kind, &response, top.0).then(|| {
        let kind = response.header("content-type").unwrap_or("").to_owned();
        (kind, response.body)
    })
}

/// A page can name any address, and cookies go along with the request. Without this check, a
/// page process that was taken over could read the mail of the person as a "picture".
fn may_have(kind: Wanted, response: &Response, page: &Url) -> bool {
    let mime = response.header("content-type").map(mime);
    let is_own = response.url.origin() == page.origin();
    response.status == 200
        && match kind {
            Wanted::Style => mime.is_none_or(|mime| mime == "text/css"),
            Wanted::Image | Wanted::Icon => match fang_image::sniff(&response.body) {
                // Other pages can also contain "<svg".
                Some(Format::Svg) => mime.is_some_and(|mime| mime == "image/svg+xml"),
                format => format.is_some(),
            },
            Wanted::Font => fang_text::is_font(&response.body),
            Wanted::Script => match mime {
                Some(mime) if is_script(&mime) => true,
                _ if is_strict(response) => false,
                Some(mime) if is_own => {
                    let other = ["image/", "audio/", "video/", "text/csv"];
                    !other.iter().any(|kind| mime.starts_with(kind))
                }
                Some(mime) if mime != "text/plain" && mime != "application/octet-stream" => false,
                _ => is_own || !looks_like_data(&response.body),
            },
            Wanted::Module => {
                mime.is_some_and(|mime| is_script(&mime))
                    && (is_own || response.is_shared_with(page))
            }
        }
}

/// The types that servers use for JavaScript.
fn is_script(mime: &str) -> bool {
    let Some((group, name)) = mime.split_once('/') else {
        return false;
    };
    let name = name.strip_prefix("x-").unwrap_or(name);
    matches!(group, "text" | "application") && matches!(name, "javascript" | "ecmascript")
        || group == "text" && (name.starts_with("javascript1.") || name == "jscript")
}

/// The server says that its types are right.
fn is_strict(response: &Response) -> bool {
    let options = response.header("x-content-type-options");
    options.is_some_and(|options| options.trim().eq_ignore_ascii_case("nosniff"))
}

/// Whether this may be a page or data of another site, and no script.
fn looks_like_data(body: &[u8]) -> bool {
    let body = body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(body);
    let first = body.trim_ascii_start().first();
    // Without a byte order mark, a zero is also a sign of UTF-16.
    first.is_none_or(|first| matches!(first, b'<' | b'{' | b'[' | b')' | 0 | 0xfe | 0xff))
}

/// A page of a tab, as the window sees it.
pub struct Loaded {
    pub url: Url,
    /// The address that was loaded. Scripts can change the other one.
    pub document: Url,
    steps: Vec<Step>,
    /// The person used the page since the last step in its history.
    pub touched: bool,
    pub title: String,
    /// `false` while more of the page is arriving.
    pub complete: bool,
    pub problem: Option<Problem>,
    /// Height in CSS pixels.
    pub height: f32,
    /// The link under the mouse.
    pub link: Option<Url>,
    /// This link is meant for saving, with this name if there is one.
    pub save: Option<String>,
    /// Pictures and fonts that the page process is still waiting for.
    pub waiting: u32,
    pub found: Found,
    /// Comes once, after the page is complete.
    pub icon: Option<PageIcon>,
    /// The person searched for something, and this is where it is.
    pub jump: Option<(f32, f32)>,
    /// Which keys the page wants, and what is under the mouse.
    pub status: Status,
    pub posted: bool,
    /// The page may run scripts, which can do some things without the person.
    pub scripts: bool,
    wishes: Wishes,
    /// The page knows that keys go to it.
    active: bool,
    /// The page was used, and has not told yet whether something was entered. The number is
    /// that of the answer which will tell.
    used: Option<Option<u32>>,
    /// The files that the person chose on this page. The page only knows their numbers.
    pub files: Vec<PathBuf>,
    /// What the shields blocked on this page.
    pub log: Arc<Log>,
    /// How much of it the window has shown.
    logged: usize,
    /// There are new pixels, or something else is new. Kept until the window asks.
    painted: bool,
    changed: bool,
    side: Option<Side>,
}

/// The connection to the page process and the pixels.
struct Side {
    owner: Arc<Owner>,
    send: Sender<ToPage>,
    /// What is on the screen.
    frame: Option<Frame>,
    /// Memory of another size. It becomes `frame` when the page has painted in it.
    next: Option<Frame>,
    sent: Option<(Look, (u32, u32))>,
    asked: u32,
    answered: u32,
    since: Instant,
    /// The last answer took too long, so do not wait for it again.
    late: bool,
    /// Number of the last search.
    searched: u32,
    /// Its answer has not come yet.
    searching: bool,
}

impl Side {
    fn new(owner: Arc<Owner>, send: Sender<ToPage>) -> Self {
        Self {
            owner,
            send,
            frame: None,
            next: None,
            sent: None,
            asked: 0,
            answered: 0,
            since: Instant::now(),
            late: false,
            searched: 0,
            searching: false,
        }
    }

    fn is_busy(&self) -> bool {
        self.asked != self.answered
    }

    /// Asks for new pixels. `None` if that is not possible.
    fn ask(&mut self, look: Look, size: (u32, u32)) -> Option<()> {
        let old = self.frame.as_ref().map(|frame| (frame.width, frame.height));
        let mut handle = None;
        if old != Some(size) {
            let frame = Frame::new(size.0, size.1).ok()?;
            handle = Some(frame.give(self.owner.0.process.get()).ok()?);
            self.next = Some(frame);
        }
        self.asked = self.asked.wrapping_add(1);
        self.since = Instant::now();
        self.sent = Some((look, size));
        let message = ToPage::Show {
            number: self.asked,
            look,
            frame: handle,
        };
        self.send.send(message).ok()
    }
}

const WHITE: u32 = 0x00ff_ffff;

impl Loaded {
    fn new(state: &State, side: Option<Side>, log: Arc<Log>) -> Self {
        Self {
            url: state.url.clone(),
            document: state.document.clone(),
            steps: Vec::new(),
            touched: false,
            title: state.title.clone(),
            complete: state.complete,
            problem: state.problem.clone(),
            height: state.height,
            link: None,
            save: None,
            waiting: 0,
            found: Found::default(),
            icon: None,
            jump: None,
            status: Status::default(),
            posted: state.posted,
            scripts: state.scripts,
            wishes: Wishes::default(),
            active: true,
            used: None,
            files: Vec::new(),
            logged: log.changes(),
            log,
            painted: true,
            changed: true,
            side,
        }
    }

    /// Tells about a problem without having tried to load anything.
    pub fn problem(url: Url, problem: Problem) -> Self {
        Self {
            document: url.clone(),
            url,
            steps: Vec::new(),
            touched: false,
            title: String::new(),
            complete: true,
            problem: Some(problem),
            height: 0.0,
            link: None,
            save: None,
            waiting: 0,
            found: Found::default(),
            icon: None,
            jump: None,
            status: Status::default(),
            posted: true,
            scripts: false,
            wishes: Wishes::default(),
            active: true,
            used: None,
            files: Vec::new(),
            log: Arc::default(),
            logged: 0,
            painted: true,
            changed: true,
            side: None,
        }
    }

    /// What a page process could say at any time.
    #[cfg(test)]
    pub fn wish(&mut self, submission: Submission) {
        self.wishes.submit = Some(submission);
    }

    /// What the page wants since the last call.
    pub fn take_wishes(&mut self) -> Wishes {
        std::mem::take(&mut self.wishes)
    }

    /// The changes of the address since the last call.
    pub fn take_steps(&mut self) -> Vec<Step> {
        self.changed |= !self.steps.is_empty();
        std::mem::take(&mut self.steps)
    }

    /// Goes to another step in the history of this page.
    pub fn travel(&mut self, url: Url, state: Option<&str>) {
        let Some(side) = &mut self.side else { return };
        side.sent = None;
        side.owner.0.state().url = url.clone();
        let message = ToPage::Travel {
            url: url.as_str().to_owned(),
            state: state.map(str::to_owned),
        };
        let _ = side.send.send(message);
        self.url = url;
        self.changed = true;
    }

    /// Passes on what the person does with the page.
    pub fn input(&mut self, input: Input) {
        if let Some(side) = &mut self.side {
            // It may look different now.
            side.sent = None;
            if !matches!(input, Input::Active(_) | Input::Wheel { .. }) {
                self.used = Some(None);
                self.touched = true;
            }
            let _ = side.send.send(ToPage::Input(input));
        }
    }

    /// Whether the person entered something that would be lost with the page. It is also `true`
    /// as long as the page has not told. Tabs with it should not be unloaded.
    pub fn has_input(&self) -> bool {
        self.status.filled || self.used.is_some()
    }

    /// Whether keys go to the page.
    pub fn set_active(&mut self, active: bool) {
        if self.active != active {
            self.active = active;
            self.input(Input::Active(active));
        }
    }

    /// The person chose these files for a field.
    pub fn give_files(&mut self, paths: Vec<PathBuf>) {
        let mut files = Vec::new();
        for path in paths.into_iter().take(MAX_CHOSEN) {
            let name = path.file_name().map(|name| name.to_string_lossy());
            let name = name.unwrap_or_default();
            let size = std::fs::metadata(&path).map_or(0, |about| about.len());
            let name = name[..name.floor_char_boundary(1000)].to_owned();
            self.files.push(path);
            let number = self.files.len() as u32;
            files.push(File { number, name, size });
        }
        if let Some(side) = &self.side {
            side.owner.0.state().files.clone_from(&self.files);
        }
        self.input(Input::Files(files));
    }

    /// Takes over what the page process has told.
    pub fn update(&mut self) {
        let Some(side) = &mut self.side else { return };
        let mut state = side.owner.0.state();
        state.notified = false;
        self.changed |= (&self.url, &self.title, self.complete, self.height)
            != (&state.url, &state.title, state.complete, state.height);
        self.url.clone_from(&state.url);
        self.document.clone_from(&state.document);
        self.steps.append(&mut state.steps);
        self.title.clone_from(&state.title);
        self.complete = state.complete;
        self.height = state.height;
        self.link.clone_from(&state.link);
        self.save.clone_from(&state.save);
        self.status = state.status;
        self.posted = state.posted;
        self.scripts = state.scripts;
        let new = std::mem::take(&mut state.wishes);
        let own = &mut self.wishes;
        own.submit = new.submit.or(own.submit.take());
        own.pick = new.pick.or(own.pick.take());
        own.copy = new.copy.or(own.copy.take());
        own.target = new.target.or(own.target.take());
        own.reveal = new.reveal.or(own.reveal);
        own.going = new.going.or(own.going.take());
        own.scroll = new.scroll.or(own.scroll);
        own.go = new.go.or(own.go);
        self.waiting = state.waiting;
        if let Some(icon) = state.icon.take() {
            self.icon = Some(icon);
        }
        side.answered = state.answered;
        if self.used == Some(Some(state.answered)) {
            self.used = None;
        }
        self.painted |= std::mem::take(&mut state.painted);
        if std::mem::take(&mut state.changed) {
            side.sent = None;
            self.painted = true;
        }
        // Answers to earlier searches are too late.
        if state.found.0 == side.searched && self.found != state.found.1 {
            self.found = state.found.1;
            self.changed = true;
        }
        if state.found.0 == side.searched && std::mem::take(&mut side.searching) {
            self.jump = self.found.place;
        }
        let problem = state.problem.clone();
        drop(state);
        if !side.is_busy() {
            side.late = false;
            if let Some(frame) = side.next.take() {
                side.frame = Some(frame);
            }
        }
        if problem.is_some() {
            self.problem = problem;
            self.link = None;
            self.status = Status::default();
            self.height = 0.0;
            self.side = None;
            self.changed = true;
        }
    }

    /// Whether there are new pixels since the last call.
    pub fn take_painted(&mut self) -> bool {
        std::mem::take(&mut self.painted)
    }

    /// Whether more was blocked since the last call.
    pub fn take_blocked(&mut self) -> bool {
        let changes = self.log.changes();
        std::mem::replace(&mut self.logged, changes) != changes
    }

    /// Whether the title, the size or something else is new since the last call.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Asks the page to paint, if something changed, and waits a short time for it. Only one
    /// request is on its way, so a busy page does not get a pile of old ones.
    pub fn show(&mut self, look: Look, size: (u32, u32), wait: Duration) {
        let end = Instant::now() + wait;
        loop {
            self.update();
            let Some(side) = &mut self.side else { return };
            if !side.is_busy() {
                if side.sent == Some((look, size)) {
                    return;
                }
                if side.ask(look, size).is_none() {
                    side.owner.0.fail(Problem::Crashed);
                    continue;
                }
                if self.used == Some(None) {
                    self.used = Some(Some(side.asked));
                }
            }
            let left = end.saturating_duration_since(Instant::now());
            if side.late || left.is_zero() {
                return;
            }
            let (link, asked) = (&side.owner.0, side.asked);
            let result = link.answer.wait_timeout_while(link.state(), left, |state| {
                state.answered != asked && state.problem.is_none()
            });
            let (state, result) = result.unwrap_or_else(PoisonError::into_inner);
            drop(state);
            side.late = result.timed_out();
        }
    }

    /// Marks a text in the page. The result comes later, in `found`. `jump` says that the
    /// window wants to go there.
    pub fn find(&mut self, text: &str, match_case: bool, go: Go, jump: bool) {
        let Some(side) = &mut self.side else { return };
        side.searched = side.searched.wrapping_add(1);
        side.searching = jump;
        side.sent = None;
        let _ = side.send.send(ToPage::Find {
            number: side.searched,
            text: text[..text.floor_char_boundary(MAX_FIND)].to_owned(),
            match_case,
            go,
        });
    }

    /// Copies the last pixels. Returns `false` if there are none. A page of another size does
    /// not fill everything until it is painted again, so the rest is white.
    pub fn copy_to(&self, pixels: &mut [u32], width: usize) -> bool {
        let Some(frame) = self.side.as_ref().and_then(|side| side.frame.as_ref()) else {
            pixels.fill(WHITE);
            return false;
        };
        for (row, pixels) in (0..).zip(pixels.chunks_mut(width.max(1))) {
            if row >= frame.height || frame.width < pixels.len() as u32 {
                pixels.fill(WHITE);
            }
            frame.read_row(row, pixels);
        }
        true
    }

    /// Frees what a page in the background does not need.
    pub fn rest(&mut self) {
        if let Some(side) = &mut self.side {
            let _ = side.send.send(ToPage::Rest);
            side.frame = None;
            side.next = None;
            side.sent = None;
            self.found = Found::default();
        }
    }

    /// When the page counts as hung, if it does not answer until then.
    pub fn hung_at(&self) -> Option<Instant> {
        let side = self.side.as_ref().filter(|side| side.is_busy())?;
        Some(side.since + HUNG)
    }

    pub fn is_hung(&self) -> bool {
        self.hung_at().is_some_and(|time| time <= Instant::now())
    }

    /// RAM of the page process in bytes.
    pub fn memory(&self) -> Option<u64> {
        let process = self.side.as_ref()?.owner.0.process.get()?;
        fang_sandbox::memory(Some(process))
    }

    /// Ends the page process.
    pub fn stop(&mut self) {
        if let Some(side) = &self.side {
            side.owner.0.fail(Problem::Crashed);
        }
        self.update();
    }
}

#[cfg(test)]
mod tests;
