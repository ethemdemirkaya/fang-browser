//! Files that are saved instead of shown. Every download has its own thread, which writes what
//! arrives straight to the disk.
//!
//! The server is not trusted: it chooses neither where a file goes nor whether it is opened,
//! and a download only goes on where it stopped if the file is surely still the same.

pub mod file;
pub mod name;
pub mod shell;
#[cfg(test)]
mod tests;

use crate::content::mime;
use crate::loader::{Fetch, Loader};
use fang_net::{Cancel, Error, Partial, Receiver, Response, Url, strong_validator};
use fang_shields::Log;
use fang_store::{Download, DownloadState, Time, now};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How often the window hears about the progress.
const NEWS: Duration = Duration::from_millis(250);
/// How often what is written is made safe against a power cut.
const SAVE: Duration = Duration::from_secs(5);
/// Waits before a broken connection is tried again. Every byte that arrives starts them anew.
const RETRIES: [Duration; 5] = if cfg!(test) {
    [Duration::from_millis(20); 5]
} else {
    [
        Duration::from_secs(1),
        Duration::from_secs(2),
        Duration::from_secs(5),
        Duration::from_secs(10),
        Duration::from_secs(20),
    ]
};

/// A server whose parts do not fit together is not asked for ever.
const MAX_RESTARTS: usize = 2;

#[derive(Default)]
struct Tries {
    breaks: usize,
    restarts: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Running,
    Paused,
    /// Complete, but it can do harm, and the person has not said yet that it should stay.
    Asks,
    Done,
    Failed(Reason),
    Canceled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Network,
    /// The server refused with this status.
    Server(u16),
    /// Only secure connections are allowed.
    Insecure,
    Blocked,
    /// There is not enough space.
    Full,
    /// The file cannot be written.
    Disk,
}

#[derive(Clone, Debug)]
pub struct Info {
    /// After redirects.
    pub url: Url,
    /// The page with the link.
    pub source: Option<Url>,
    /// Where the file is or will be. Empty until the server has answered.
    pub path: PathBuf,
    pub stage: Stage,
    pub received: u64,
    /// So much is surely on the disk.
    pub safe: u64,
    pub total: Option<u64>,
    /// Bytes per second.
    pub speed: f64,
    pub started: Time,
    validator: String,
    /// It cannot be asked for again, because it was the answer to a form.
    pub once: bool,
    /// The person is choosing a place right now.
    pub choosing: bool,
    chosen: Option<PathBuf>,
    pub complete: bool,
    kept: bool,
    /// Something was sent without protection although the page was secure.
    insecure: bool,
    /// A thread works on it.
    pub busy: bool,
    cancel: Cancel,
}

impl Info {
    fn new(url: Url, source: Option<Url>) -> Self {
        Self {
            url,
            source,
            path: PathBuf::new(),
            stage: Stage::Running,
            received: 0,
            safe: 0,
            total: None,
            speed: 0.0,
            started: now(),
            validator: String::new(),
            once: false,
            choosing: false,
            chosen: None,
            complete: false,
            kept: false,
            insecure: false,
            busy: false,
            cancel: Cancel::new(),
        }
    }

    pub fn name(&self) -> String {
        let path = self.chosen.as_ref().unwrap_or(&self.path);
        match path.file_name() {
            Some(name) => name.to_string_lossy().into_owned(),
            None => name::choose(None, None, &self.url, ""),
        }
    }

    pub fn is_dangerous(&self) -> bool {
        let own = self.path.file_name().unwrap_or_default().to_string_lossy();
        name::is_dangerous(&own) || name::is_dangerous(&self.name())
    }

    /// Everybody on the way could have changed the file, although its page was secure.
    pub fn is_insecure(&self) -> bool {
        self.insecure
    }

    /// Notes an address on the way to the file.
    fn passed(&mut self, url: &Url) {
        let secure_page = (self.source.as_ref()).is_some_and(|page| page.scheme() == "https");
        self.insecure |= secure_page && url.scheme() == "http";
    }

    /// Whether the rest can be loaded without starting again.
    fn can_go_on(&self) -> bool {
        !self.once && self.received > 0 && !self.validator.is_empty()
    }

    pub fn can_retry(&self) -> bool {
        !self.once
    }

    pub fn saved(&self, id: i64) -> Download {
        let received = match self.stage {
            Stage::Done | Stage::Asks => self.received,
            _ => self.safe,
        };
        Download {
            id,
            // There is a password in the address of a form, or it is of no use any more.
            url: match self.once {
                true => without_query(&self.url).into(),
                false => self.url.clone().into(),
            },
            path: self.path.clone(),
            state: match self.stage {
                Stage::Running => DownloadState::Running,
                Stage::Paused => DownloadState::Paused,
                Stage::Asks => DownloadState::Asks,
                Stage::Done => DownloadState::Done,
                Stage::Failed(_) => DownloadState::Failed,
                Stage::Canceled => DownloadState::Canceled,
            },
            received,
            total: self.total,
            started: self.started,
            validator: self.validator.clone(),
            source: self.source.clone().map(String::from).unwrap_or_default(),
            once: self.once,
        }
    }
}

fn without_query(url: &Url) -> Url {
    let mut url = url.clone();
    url.set_query(None);
    url
}

/// What the window should know.
pub enum News {
    /// A page or link turned out to be a file. `request` is the number of the page.
    New {
        transfer: Arc<Transfer>,
        request: Option<u64>,
    },
    /// The download with this number has changed.
    Changed(u64),
}

/// How downloads are started.
#[derive(Clone)]
pub struct Starter {
    pub folder: PathBuf,
    /// Asks for a place every time.
    pub ask: bool,
    pub send: Arc<dyn Fn(News) + Send + Sync>,
}

/// One download, shared by its thread and the window.
pub struct Transfer {
    pub id: u64,
    starter: Starter,
    info: Mutex<Info>,
    /// `busy` has changed.
    idle: Condvar,
    /// What was blocked for it. The page with the link notes it too.
    log: Arc<Log>,
}

/// Keeps other threads away from the file.
struct Busy(Arc<Transfer>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.info().busy = false;
        self.0.idle.notify_all();
    }
}

/// What a link or menu asks for.
pub struct Wanted {
    pub url: Url,
    pub source: Option<Url>,
    /// From the `download` attribute.
    pub name: Option<String>,
    pub picture: bool,
    /// The log of the page.
    pub log: Option<Arc<Log>>,
}

impl Transfer {
    fn new(starter: Starter, info: Info, log: Arc<Log>) -> Arc<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Arc::new(Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            starter,
            info: Mutex::new(info),
            idle: Condvar::new(),
            log,
        })
    }

    /// A download from an earlier session. It waits until the person wants it to go on.
    pub fn restored(
        starter: Starter,
        saved: Download,
        loader: &'static Loader,
    ) -> Option<Arc<Self>> {
        let source = Url::parse(&saved.source).ok();
        let mut info = Info::new(Url::parse(&saved.url).ok()?, source);
        info.stage = match saved.state {
            DownloadState::Running | DownloadState::Paused | DownloadState::Interrupted => {
                Stage::Paused
            }
            DownloadState::Asks => Stage::Asks,
            DownloadState::Done => Stage::Done,
            DownloadState::Failed => Stage::Failed(Reason::Network),
            DownloadState::Canceled => Stage::Canceled,
        };
        info.complete = info.stage == Stage::Asks;
        (info.received, info.safe) = (saved.received, saved.received);
        (info.path, info.total) = (saved.path, saved.total);
        (info.validator, info.once) = (saved.validator, saved.once);
        info.started = saved.started;
        let url = info.url.clone();
        info.passed(&url);
        Some(Self::new(starter, info, loader.shields().start_page()))
    }

    fn info(&self) -> MutexGuard<'_, Info> {
        self.info.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How it stands now.
    pub fn now(&self) -> Info {
        self.info().clone()
    }

    fn tell(&self) {
        (self.starter.send)(News::Changed(self.id));
    }

    fn start_work(self: &Arc<Self>) -> Busy {
        let info = self.idle.wait_while(self.info(), |info| info.busy);
        info.unwrap_or_else(PoisonError::into_inner).busy = true;
        Busy(self.clone())
    }

    // What the person can do.

    pub fn pause(&self) {
        let mut info = self.info();
        if info.stage == Stage::Running && !info.complete {
            info.stage = Stage::Paused;
            info.cancel.cancel();
        }
    }

    /// Goes on with a paused or failed download, or starts it again.
    pub fn resume(self: &Arc<Self>, loader: &'static Loader) {
        let mut info = self.info();
        if !info.can_retry()
            || !matches!(
                info.stage,
                Stage::Paused | Stage::Failed(_) | Stage::Canceled
            )
        {
            return;
        }
        info.stage = Stage::Running;
        info.speed = 0.0;
        info.cancel = Cancel::new();
        let cancel = info.cancel.clone();
        drop(info);
        let own = self.clone();
        std::thread::spawn(move || {
            let busy = own.start_work();
            own.run(loader, None, &cancel);
            drop(busy);
        });
    }

    /// Stops it and deletes what is there. A complete file stays.
    pub fn cancel(self: &Arc<Self>) {
        let mut info = self.info();
        if matches!(info.stage, Stage::Done | Stage::Canceled) {
            return;
        }
        info.stage = Stage::Canceled;
        info.cancel.cancel();
        (info.received, info.safe) = (0, 0);
        (info.complete, info.choosing, info.chosen) = (false, false, None);
        drop(info);
        let own = self.clone();
        std::thread::spawn(move || {
            let busy = own.start_work();
            own.discard();
            drop(busy);
        });
    }

    fn discard(&self) {
        let info = self.info();
        // The person may have started it again in the meantime.
        if info.stage == Stage::Canceled && !info.path.as_os_str().is_empty() {
            file::discard(&info.path);
        }
    }

    /// Ends the thread, and waits until the file is safe.
    pub fn stop(self: &Arc<Self>) {
        self.info().cancel.cancel();
        drop(self.start_work());
    }

    /// Ends the thread, and gives a complete file its name if the person has just allowed that.
    pub fn settle_now(self: &Arc<Self>) {
        self.info().cancel.cancel();
        let busy = self.start_work();
        self.settle();
        drop(busy);
    }

    /// The answer to "where should it go". Nothing means that the person does not want it.
    pub fn choose(self: &Arc<Self>, place: Option<PathBuf>) {
        let Some(place) = place else {
            return self.cancel();
        };
        let mut info = self.info();
        info.choosing = false;
        info.chosen = Some(place);
        drop(info);
        self.settle_later();
    }

    /// The person wants to keep a file that can do harm.
    pub fn keep(self: &Arc<Self>) {
        let mut info = self.info();
        if info.stage == Stage::Asks {
            info.kept = true;
            info.stage = Stage::Running;
            drop(info);
            self.settle_later();
        }
    }

    /// Moving a file to another disk can take a while.
    fn settle_later(self: &Arc<Self>) {
        let own = self.clone();
        std::thread::spawn(move || {
            let busy = own.start_work();
            own.settle();
            drop(busy);
        });
    }

    /// Gives a complete file its name, if nothing is left to ask.
    fn settle(&self) {
        let mut info = self.info();
        if !info.complete || info.choosing || info.stage != Stage::Running {
            return;
        }
        if !info.kept && (info.is_dangerous() || info.is_insecure()) {
            info.stage = Stage::Asks;
            drop(info);
            return self.tell();
        }
        let path = info.path.clone();
        let wanted = info.chosen.clone().unwrap_or_else(|| path.clone());
        drop(info);
        let result = file::finish(&path, &wanted);
        let mut info = self.info();
        match result {
            Ok(path) => {
                (info.path, info.chosen, info.stage) = (path, None, Stage::Done);
            }
            Err(error) => info.stage = Stage::Failed(reason(&error)),
        }
        drop(info);
        self.tell();
    }

    // The thread.

    /// Loads a link in the background.
    pub fn start(starter: Starter, wanted: Wanted, loader: &'static Loader) {
        std::thread::spawn(move || {
            let mut info = Info::new(wanted.url.clone(), wanted.source.clone());
            info.choosing = starter.ask;
            let own = Self::new(starter, info, loader.shields().start_page());
            let busy = own.start_work();
            (own.starter.send)(News::New {
                transfer: own.clone(),
                request: None,
            });
            let cancel = own.info().cancel.clone();
            own.run(loader, Some(&wanted), &cancel);
            if let Some(log) = wanted.log {
                log.add(&own.log);
            }
            drop(busy);
        });
    }

    /// Loads until the file is complete, the person stops it, or there is no hope.
    fn run(self: &Arc<Self>, loader: &Loader, wanted: Option<&Wanted>, cancel: &Cancel) {
        let mut tries = Tries::default();
        loop {
            let info = self.now();
            let mut sink = Sink::new(self.clone(), cancel.clone());
            sink.wanted = wanted.and_then(|wanted| wanted.name.clone());
            sink.from = if info.can_go_on() { info.received } else { 0 };
            let result = loader.download(
                &Fetch {
                    url: &info.url,
                    source: info.source.as_ref(),
                    picture: wanted.is_some_and(|wanted| wanted.picture),
                    range: (sink.from > 0).then_some((sink.from, &*info.validator)),
                    cancel,
                    log: &self.log,
                },
                &mut sink,
            );
            if !self.follow(sink, result, &mut tries) {
                return;
            }
        }
    }

    /// Looks at how a request ended. Returns whether to ask again.
    fn follow(&self, mut sink: Sink, result: Result<Response, Error>, tries: &mut Tries) -> bool {
        sink.save();
        let mut info = self.info();
        info.speed = 0.0;
        // The person has already decided something else, maybe even to start it again.
        if sink.cancel.is_cancelled() {
            return false;
        }
        let before = sink.from;
        let failed = match (sink.failure, result) {
            (Some(Failure::StartAgain), _) if before > 0 && tries.restarts < MAX_RESTARTS => {
                tries.restarts += 1;
                (info.received, info.safe) = (0, 0);
                info.validator.clear();
                return true;
            }
            (Some(Failure::StartAgain), _) => Reason::Network,
            (Some(Failure::Reason(reason)), _) => reason,
            (None, Ok(_)) if info.total.is_none_or(|total| total == info.received) => {
                info.complete = true;
                info.total = Some(info.received);
                drop(info);
                self.settle();
                // The window may still have to ask where it goes.
                self.tell();
                return false;
            }
            (None, Ok(_)) => Reason::Network,
            (None, Err(Error::Insecure)) => Reason::Insecure,
            (None, Err(Error::Blocked)) => Reason::Blocked,
            (None, Err(Error::Certificate(_) | Error::Tls(_))) => Reason::Insecure,
            (None, Err(Error::Io(_) | Error::Timeout | Error::Dns(_) | Error::Connect(_)))
                if !info.once =>
            {
                // Without a proof that the file is the same, the next try starts at zero.
                if info.received > before && info.can_go_on() {
                    tries.breaks = 0;
                }
                drop(info);
                if let Some(time) = RETRIES.get(tries.breaks) {
                    tries.breaks += 1;
                    return wait(*time, &sink.cancel);
                }
                info = self.info();
                if sink.cancel.is_cancelled() {
                    return false;
                }
                Reason::Network
            }
            (None, Err(_)) => Reason::Network,
        };
        info.stage = Stage::Failed(failed);
        drop(info);
        self.tell();
        false
    }
}

/// Returns `false` if the download was stopped.
fn wait(time: Duration, cancel: &Cancel) -> bool {
    let end = Instant::now() + time;
    while Instant::now() < end {
        if cancel.is_cancelled() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50).min(time));
    }
    !cancel.is_cancelled()
}

fn reason(error: &io::Error) -> Reason {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Reason::Full,
        _ => Reason::Disk,
    }
}

#[derive(Clone, Copy, Debug)]
enum Failure {
    /// The rest does not fit to what is there.
    StartAgain,
    Reason(Reason),
}

/// Writes one answer to the disk.
pub struct Sink {
    transfer: Arc<Transfer>,
    cancel: Cancel,
    /// A name from the page.
    wanted: Option<String>,
    /// Where the answer should start.
    from: u64,
    file: Option<File>,
    failure: Option<Failure>,
    told: Instant,
    /// How much there was then.
    told_at: u64,
    saved: Instant,
}

impl Sink {
    fn new(transfer: Arc<Transfer>, cancel: Cancel) -> Self {
        Self {
            transfer,
            cancel,
            wanted: None,
            from: 0,
            file: None,
            failure: None,
            told: Instant::now(),
            told_at: 0,
            saved: Instant::now(),
        }
    }

    /// Looks at the start of an answer and prepares the file.
    fn accept(&mut self, answer: &Partial) -> Result<(), Failure> {
        let header = |name: &str| {
            let mut headers = answer.headers.iter();
            let found = headers.find(|(known, _)| known.eq_ignore_ascii_case(name));
            found.map(|(_, value)| value.as_str())
        };
        // The length is that of the packed file, and a part of it is of no use.
        let packed = header("content-encoding").is_some_and(|name| name != "identity");
        let length = header("content-length").filter(|_| !packed);
        let length = length.and_then(|length| length.parse::<u64>().ok());
        let disk = |error: io::Error| Failure::Reason(reason(&error));
        let mut info = self.transfer.info();
        match answer.status {
            206 if self.from > 0 => {
                let range = header("content-range").and_then(content_range);
                let tag = header("etag").is_none_or(|tag| {
                    // The validator can also be a date.
                    !info.validator.starts_with('"') || tag == info.validator
                });
                let fits = range.is_some_and(|(start, end, total)| {
                    let same = info.total.is_none_or(|old| old == total);
                    start == self.from && end + 1 == total && same
                });
                if !fits || !tag || packed {
                    return Err(Failure::StartAgain);
                }
                info.total = range.map(|(.., total)| total);
                self.file = Some(file::reopen(&info.path, self.from).map_err(|_| {
                    // Somebody has deleted or changed it.
                    Failure::StartAgain
                })?);
            }
            416 if self.from > 0 => return Err(Failure::StartAgain),
            200 | 203 => {
                (info.received, info.safe, info.total) = (0, 0, length);
                info.validator = match packed {
                    true => String::new(),
                    false => strong_validator(answer.headers).unwrap_or("").into(),
                };
                if info.path.as_os_str().is_empty() {
                    let kind = header("content-type").map_or(String::new(), mime);
                    let wanted = self.wanted.as_deref();
                    let own = header("content-disposition");
                    let name = name::choose(own, wanted, answer.url, &kind);
                    let folder = &self.transfer.starter.folder;
                    let (path, file) = file::create(folder, &name).map_err(disk)?;
                    info.path = path;
                    self.file = Some(file);
                } else {
                    let folder = info.path.parent().unwrap_or(Path::new(""));
                    std::fs::create_dir_all(folder).map_err(disk)?;
                    let file = file::reopen(&info.path, 0);
                    let file = file.or_else(|_| file::create_at(&info.path));
                    self.file = Some(file.map_err(disk)?);
                }
            }
            status => return Err(Failure::Reason(Reason::Server(status))),
        }
        info.passed(answer.url);
        info.url = answer.url.clone();
        info.once |= answer.method != "GET";
        self.told_at = info.received;
        let folder = info.path.parent().unwrap_or(Path::new(""));
        let left = info
            .total
            .map_or(0, |total| total - info.received.min(total));
        if file::free_space(folder).is_some_and(|free| free < left) {
            return Err(Failure::Reason(Reason::Full));
        }
        Ok(())
    }

    /// Makes sure that what was written survives a power cut.
    fn save(&mut self) {
        self.saved = Instant::now();
        let written = self.transfer.info().received;
        if self
            .file
            .as_ref()
            .is_some_and(|file| file.sync_data().is_ok())
        {
            let mut info = self.transfer.info();
            // It can be cancelled in the meantime.
            info.safe = written.min(info.received);
        }
    }
}

/// First and last byte and the length of `bytes 5-9/10`.
fn content_range(text: &str) -> Option<(u64, u64, u64)> {
    let (range, total) = text.trim().strip_prefix("bytes ")?.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let (start, end, total) = (start.parse().ok()?, end.parse().ok()?, total.parse().ok()?);
    (start <= end && end < total).then_some((start, end, total))
}

impl Receiver for Sink {
    fn takes(&mut self, answer: Partial) -> bool {
        self.failure = self.accept(&answer).err();
        self.transfer.tell();
        true
    }

    fn piece(&mut self, piece: &[u8]) -> io::Result<()> {
        if self.failure.is_some() {
            return Err(io::ErrorKind::Other.into());
        }
        let Some(file) = &mut self.file else {
            return Err(io::ErrorKind::NotFound.into());
        };
        if let Err(error) = file.write_all(piece) {
            self.failure = Some(Failure::Reason(reason(&error)));
            return Err(error);
        }
        let mut info = self.transfer.info();
        if self.cancel.is_cancelled() {
            return Err(Error::Cancelled.into());
        }
        info.received += piece.len() as u64;
        if info.total.is_some_and(|total| info.received > total) {
            self.failure = Some(Failure::StartAgain);
            return Err(io::ErrorKind::InvalidData.into());
        }
        let passed = self.told.elapsed();
        if passed >= NEWS {
            let speed = (info.received - self.told_at) as f64 / passed.as_secs_f64();
            info.speed = if info.speed == 0.0 {
                speed
            } else {
                info.speed * 0.8 + speed * 0.2
            };
            (self.told, self.told_at) = (Instant::now(), info.received);
            drop(info);
            self.transfer.tell();
        } else {
            drop(info);
        }
        if self.saved.elapsed() >= SAVE {
            self.save();
        }
        Ok(())
    }

    fn show(&mut self, _: Partial) {}
}

/// A page that turned out to be a file. Its request goes on as a download.
pub struct Turned {
    sink: Sink,
    _busy: Busy,
}

impl Turned {
    /// `secret`: there is a password in the address. `cancel` belongs to the running request.
    pub fn new(
        starter: &Starter,
        answer: &Partial,
        request: u64,
        (source, secret): (Option<&Url>, bool),
        cancel: &Cancel,
        log: &Arc<Log>,
    ) -> Self {
        let mut info = Info::new(answer.url.clone(), source.cloned());
        info.once = secret;
        info.choosing = starter.ask;
        info.cancel = cancel.clone();
        let transfer = Transfer::new(starter.clone(), info, log.clone());
        let busy = transfer.start_work();
        let mut sink = Sink::new(transfer.clone(), cancel.clone());
        sink.failure = sink.accept(answer).err();
        (starter.send)(News::New {
            transfer,
            request: Some(request),
        });
        Self { sink, _busy: busy }
    }

    pub fn receiver(&mut self) -> &mut Sink {
        &mut self.sink
    }

    /// The request has ended. Loads the rest if the connection broke.
    pub fn end(self, result: Result<Response, Error>, loader: &Loader) {
        let (transfer, cancel) = (self.sink.transfer.clone(), self.sink.cancel.clone());
        if transfer.follow(self.sink, result, &mut Tries::default()) {
            transfer.run(loader, None, &cancel);
        }
    }
}
