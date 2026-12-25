//! The browser side of requests from scripts. The network client decides what a page learns
//! about the answers of other sites, so nothing else ever reaches the page process.

use crate::loader::Loader;
use crate::page::{Pipe, write};
use fang_net::{CacheMode, Cancel, Error, Kind, Partial, Receiver, Request, Response, Rules, Url};
use fang_sandbox::message::ToPage;
use fang_sandbox::web::{self, Ask, Freshness, Head, News, Part};
use fang_shields::Log;
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// Requests at a time. Some of them can wait for news from their server for minutes, so they
/// do not share their threads with the files of the page.
const THREADS: usize = 16;
/// Requests without an answer, and what they send together. Honest pages stay far below.
const MAX_ASKS: usize = 1000;
const MAX_SENT: usize = 128 << 20;
/// Files that the person chose are read into RAM to send them.
const MAX_FILES: u64 = 256 << 20;
/// Bytes of a file that go to the page at once.
const PIECE: u64 = 1 << 20;
/// Servers can take their time to have news, and answers can be large.
const TIME: Duration = Duration::from_secs(300);

/// What a page wants.
pub enum Wish {
    Ask(Ask),
    /// A part of a file that the person chose.
    Read {
        file: u32,
        start: u64,
        length: u64,
    },
}

impl Wish {
    fn size(&self) -> usize {
        let Self::Ask(ask) = self else { return 0 };
        let size = |part: &Part| match part {
            Part::Bytes(bytes) => bytes.len(),
            Part::File { .. } => 0,
        };
        ask.body.iter().map(size).sum()
    }
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<(u32, Wish, Cancel)>,
    /// Those without an answer, also the waiting ones.
    running: HashMap<u32, Cancel>,
    /// Bytes of the waiting ones.
    size: usize,
    threads: usize,
    closed: bool,
}

/// The requests of one page.
#[derive(Default)]
pub struct Asks(Mutex<Queue>);

/// What a request needs to know of its page.
pub trait Place: Send + Sync + 'static {
    fn asks(&self) -> &Asks;
    /// The address of the page.
    fn url(&self) -> Url;
    fn log(&self) -> &Log;
    /// The file with this number that the person chose on the page.
    fn file(&self, number: u32) -> Option<PathBuf>;
    fn tell_blocked(&self);
}

impl Asks {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Stops everything, because the page is gone.
    pub fn close(&self) {
        let mut queue = self.queue();
        queue.closed = true;
        queue.waiting.clear();
        for cancel in queue.running.values() {
            cancel.cancel();
        }
    }

    /// The page does not want this answer any more.
    pub fn abort(&self, id: u32) {
        let mut queue = self.queue();
        if let Some(cancel) = queue.running.get(&id) {
            cancel.cancel();
        }
        let Some(at) = queue.waiting.iter().position(|(own, ..)| *own == id) else {
            return;
        };
        if let Some((_, wish, _)) = queue.waiting.remove(at) {
            queue.size -= wish.size();
            queue.running.remove(&id);
        }
    }

    /// The next request for a thread, which ends if there is none.
    fn next(&self) -> Option<(u32, Wish, Cancel)> {
        let mut queue = self.queue();
        let next = queue.waiting.pop_front();
        match &next {
            Some((_, wish, _)) => queue.size -= wish.size(),
            None => queue.threads -= 1,
        }
        next
    }
}

/// Starts a request, or lets it wait for others. `None` if an honest page never does that.
pub fn start(
    place: &Arc<impl Place>,
    loader: &'static Loader,
    to: &Pipe,
    id: u32,
    wish: Wish,
) -> Option<()> {
    let mut queue = place.asks().queue();
    let cancel = Cancel::new();
    queue.size += wish.size();
    if queue.running.len() >= MAX_ASKS
        || queue.size > MAX_SENT
        || queue.running.insert(id, cancel.clone()).is_some()
    {
        return None;
    }
    if queue.closed {
        return Some(());
    }
    queue.waiting.push_back((id, wish, cancel));
    if queue.threads == THREADS {
        return Some(());
    }
    queue.threads += 1;
    let (place, to) = (place.clone(), to.clone());
    std::thread::spawn(move || {
        while let Some((id, wish, cancel)) = place.asks().next() {
            let result = match wish {
                Wish::Ask(ask) => send(&*place, loader, &to, (id, ask), &cancel),
                Wish::Read {
                    file,
                    start,
                    length,
                } => read(&*place, &to, id, (file, start, length), &cancel),
            };
            place.asks().queue().running.remove(&id);
            place.tell_blocked();
            let _ = write(&to, &ToPage::News(id, News::End(result)));
        }
    });
    Some(())
}

fn send(
    place: &impl Place,
    loader: &Loader,
    to: &Pipe,
    (id, ask): (u32, Ask),
    cancel: &Cancel,
) -> Result<(), String> {
    let page = place.url();
    let url = Url::parse(&ask.url).map_err(|error| error.to_string())?;
    let body = body(place, &ask.body).map_err(|error| error.to_string())?;
    let request = Request {
        method: ask.method,
        headers: ask.headers,
        body,
        rules: Some(rules(ask.mode, ask.credentials, ask.redirects)),
        cache: match ask.freshness {
            Freshness::Default => CacheMode::Default,
            Freshness::Reload => CacheMode::Reload,
            Freshness::Nothing => CacheMode::Off,
        },
        timeout: TIME,
        cancel: cancel.clone(),
        page: place.log().id(),
        ..Request::resource(Kind::Fetch, url, &page)
    };
    let mut passing = Passing {
        id,
        to,
        started: false,
        sent: 0,
        broken: false,
    };
    let result = loader.ask(&request, &mut passing);
    passing
        .end(result)
        .map_err(|error| shown(&error.to_string()))
}

/// What a developer may read about it. The page itself never learns the reason.
fn shown(error: &str) -> String {
    match crate::page::has_console() {
        true => error.to_owned(),
        false => String::new(),
    }
}

fn rules(mode: web::Mode, credentials: web::Credentials, redirects: web::Redirects) -> Rules {
    Rules {
        mode: match mode {
            web::Mode::SameOrigin => fang_net::Mode::SameOrigin,
            web::Mode::NoCors => fang_net::Mode::NoCors,
            web::Mode::Cors => fang_net::Mode::Cors,
        },
        credentials: match credentials {
            web::Credentials::Omit => fang_net::Credentials::Omit,
            web::Credentials::SameOrigin => fang_net::Credentials::SameOrigin,
            web::Credentials::Include => fang_net::Credentials::Include,
        },
        redirects: match redirects {
            web::Redirects::Follow => fang_net::Redirects::Follow,
            web::Redirects::Refuse => fang_net::Redirects::Refuse,
            web::Redirects::Manual => fang_net::Redirects::Manual,
        },
    }
}

/// The part of a file, which must be one that the person chose on this page.
fn open(place: &impl Place, number: u32, start: u64, length: u64) -> io::Result<impl Read> {
    let path = place.file(number).ok_or(io::ErrorKind::NotFound)?;
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(start))?;
    Ok(file.take(length))
}

fn body(place: &impl Place, parts: &[Part]) -> io::Result<Vec<u8>> {
    let mut body = Vec::new();
    for part in parts {
        match part {
            Part::Bytes(bytes) => body.extend(bytes),
            Part::File {
                number,
                start,
                length,
            } => {
                if body.len() as u64 + length > MAX_FILES {
                    return Err(io::Error::other("the files are too large"));
                }
                let taken = open(place, *number, *start, *length)?.read_to_end(&mut body)?;
                if taken as u64 != *length {
                    return Err(io::Error::other("the file has changed"));
                }
            }
        }
    }
    Ok(body)
}

/// Gives the page a part of a file that the person chose.
fn read(
    place: &impl Place,
    to: &Pipe,
    id: u32,
    (number, start, length): (u32, u64, u64),
    cancel: &Cancel,
) -> Result<(), String> {
    let failed = |_| "the file cannot be read".to_owned();
    let mut file = open(place, number, start, length).map_err(failed)?;
    if length > MAX_FILES {
        return Err("the file is too large".into());
    }
    let mut left = length;
    while left > 0 && !cancel.is_cancelled() {
        let mut piece = Vec::new();
        let taken = (&mut file)
            .take(left.min(PIECE))
            .read_to_end(&mut piece)
            .map_err(failed)?;
        if taken == 0 {
            return Err("the file has changed".into());
        }
        left -= taken as u64;
        write(to, &ToPage::News(id, News::Piece(piece))).map_err(failed)?;
    }
    Ok(())
}

/// Passes an answer on while it arrives.
struct Passing<'a> {
    id: u32,
    to: &'a Pipe,
    started: bool,
    /// How much of the body the page has.
    sent: usize,
    /// The answer started again and is different.
    broken: bool,
}

impl Passing<'_> {
    fn tell(&self, news: News) -> io::Result<()> {
        write(self.to, &ToPage::News(self.id, news))
    }

    fn start(&mut self, answer: &Partial) -> io::Result<()> {
        if std::mem::replace(&mut self.started, true) {
            return Ok(());
        }
        self.tell(News::Head(Head {
            status: answer.status,
            url: answer.url.as_str().to_owned(),
            headers: answer.headers.to_vec(),
            shape: match answer.shape {
                fang_net::Shape::Basic => web::Shape::Basic,
                fang_net::Shape::Shared => web::Shape::Shared,
                fang_net::Shape::Opaque => web::Shape::Opaque,
                fang_net::Shape::Moved => web::Shape::Moved,
            },
        }))
    }

    fn end(mut self, result: Result<Response, Error>) -> Result<(), Error> {
        let response = result?;
        self.show(Partial {
            url: &response.url,
            method: &response.method,
            status: response.status,
            headers: &response.headers,
            body: &response.body,
            shape: response.shape,
        });
        match self.broken {
            true => Err(Error::Refused("the answer has changed on its way")),
            false => Ok(()),
        }
    }
}

impl Receiver for Passing<'_> {
    /// Events of a server come for as long as the page is open.
    fn takes(&mut self, answer: Partial) -> bool {
        let mut headers = answer.headers.iter();
        let kind = headers.find(|(name, _)| name.eq_ignore_ascii_case("content-type"));
        let events = kind.is_some_and(|(_, kind)| {
            let start = kind.trim_start().get(..17);
            start.is_some_and(|start| start.eq_ignore_ascii_case("text/event-stream"))
        });
        if events && !self.started {
            let _ = self.start(&answer);
        }
        events
    }

    fn piece(&mut self, piece: &[u8]) -> io::Result<()> {
        self.sent += piece.len();
        self.tell(News::Piece(piece.to_vec()))
    }

    fn show(&mut self, answer: Partial) {
        let _ = self.start(&answer);
        match answer.body.get(self.sent..) {
            Some([]) => {}
            Some(new) => {
                let _ = self.tell(News::Piece(new.to_vec()));
                self.sent = answer.body.len();
            }
            // What the server sent as events is not repeated at the end.
            None => self.broken |= !answer.body.is_empty(),
        }
    }
}
