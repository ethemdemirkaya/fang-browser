//! Sends requests: redirects, connection reuse and the headers of the browser.

use crate::cache::{Cache, CacheMode};
use crate::certificate::Certificate;
use crate::cookie::{Context, CookieJar, CookiePolicy};
use crate::cors::{self, Mode, Permits, Redirects, Rules, Shape};
use crate::date;
use crate::error::{Error, ProxyProblem, Result};
use crate::h2;
use crate::hsts::Hsts;
use crate::http::{self, Headers, Parts, Watch};
use crate::pool::{Connection, Key, Pool, PoolLimits, Slot, Turn};
use crate::request::{Kind, Request, check_url};
use crate::resolver::Wants;
use crate::route::{Network, Route};
use crate::site::{Site, origin, same_origin};
use crate::stream::{self, Deadline, Forward, Way};
use rustls::ClientConfig;
use std::cell::{Cell, RefCell};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use url::Url;

const MAX_REDIRECTS: usize = 20;
/// A server that refuses again and again is not worth more tries.
const MAX_TRIES: usize = 3;
const MAX_TLS_SITES: usize = 16;
const MAX_CERTIFICATES: usize = 64;
/// Connections that are opened early at the same time.
const MAX_EARLY: usize = 3;
/// A server that takes longer than this is asked again by the real request.
const EARLY_TIMEOUT: Duration = Duration::from_secs(8);
/// How the browser calls itself.
pub const USER_AGENT: &str = concat!("Fang/", env!("CARGO_PKG_VERSION"));

#[derive(Debug)]
pub struct Response {
    /// Final address after redirects.
    pub url: Url,
    /// How the final address was asked. Most redirects turn a POST into a GET.
    pub method: String,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// How much of the answer this is, for requests with [`Request::rules`].
    pub shape: Shape,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        http::header(&self.headers, name)
    }

    /// Whether the server lets pages of another origin read this, if they asked without cookies.
    pub fn is_shared_with(&self, page: &Url) -> bool {
        let shared = self.header("access-control-allow-origin").map(str::trim);
        shared.is_some_and(|shared| shared == "*" || shared == origin(page))
    }
}

/// The part of a response that has arrived so far.
#[derive(Clone, Copy, Debug)]
pub struct Partial<'a> {
    /// Address after the redirects.
    pub url: &'a Url,
    pub method: &'a str,
    pub status: u16,
    pub headers: &'a [(String, String)],
    /// Everything since the start, decompressed.
    pub body: &'a [u8],
    pub shape: Shape,
}

/// Gets an answer while it arrives.
pub trait Receiver {
    /// The start of the final answer is there, without its body. True means that
    /// [`Receiver::piece`] gets the body, however long it is and however long it takes. Such
    /// an answer is not repeated and not kept. It is asked once.
    fn takes(&mut self, answer: Partial) -> bool;

    /// The next bytes, decompressed. An error ends the request.
    fn piece(&mut self, piece: &[u8]) -> io::Result<()>;

    /// More of a body that was not taken is there. If the request is repeated, it starts again.
    fn show(&mut self, answer: Partial);
}

/// Keeps every body in memory.
struct Watched<'a>(&'a mut dyn FnMut(Partial));

impl Receiver for Watched<'_> {
    fn takes(&mut self, _: Partial) -> bool {
        false
    }

    fn piece(&mut self, _: &[u8]) -> io::Result<()> {
        Ok(())
    }

    fn show(&mut self, answer: Partial) {
        (self.0)(answer);
    }
}

/// Looks at every address before anything is sent to it, also after redirects.
pub trait Guard: Send + Sync {
    fn check(&self, request: &Request) -> Verdict;

    /// The rule for the cookies of this request. Nothing means the rule of the cookie jar.
    fn cookies(&self, _request: &Request) -> Option<CookiePolicy> {
        None
    }

    /// The server wanted to set cookies, but the rule did not allow it.
    fn cookies_refused(&self, _request: &Request) {}
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Block,
    /// Load this address instead. It is not checked again.
    Replace(Url),
    /// Like `Replace`, but nobody knows if a server is there. The request ends with
    /// [`Error::Timeout`] when no answer starts within [`Config::try_time`].
    Try(Url),
    /// Nothing may be sent, because everybody on the way could read and change it.
    Insecure,
}

pub struct Config {
    pub pool: PoolLimits,
    pub guard: Option<Arc<dyn Guard>>,
    pub cookies: CookiePolicy,
    /// Size of the cache in bytes. Zero turns it off.
    pub cache: usize,
    /// A folder for the cache. Without one it is in memory, as private windows need it.
    pub cache_dir: Option<PathBuf>,
    /// How long a connection from [`Client::preconnect`] waits for a request.
    pub early_time: Duration,
    /// How long to wait for an answer after [`Verdict::Try`].
    pub try_time: Duration,
    /// Can be changed later with [`Client::set_network`].
    pub network: Network,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            pool: PoolLimits::default(),
            guard: None,
            cookies: CookiePolicy::default(),
            cache: 8 * 1024 * 1024,
            cache_dir: None,
            early_time: Duration::from_secs(10),
            try_time: Duration::from_secs(3),
            network: Network::default(),
        }
    }
}

/// Loads things. Cheap to clone; clones share everything. Use one client per profile
/// and a separate one for private windows.
#[derive(Clone)]
pub struct Client(Arc<Inner>);

struct Inner {
    pool: Pool,
    route: Mutex<Arc<Route>>,
    guard: Option<Arc<dyn Guard>>,
    cookies: CookieJar,
    hsts: Hsts,
    cache: Cache,
    permits: Permits,
    /// Newest last.
    tls: Mutex<Vec<(Site, Arc<ClientConfig>)>>,
    /// By host and port, newest last.
    certificates: Mutex<Vec<(String, Certificate)>>,
    early_time: Duration,
    try_time: Duration,
    /// Connections that are being opened early right now.
    early: Mutex<Vec<Key>>,
}

impl Default for Client {
    fn default() -> Self {
        Self::new(Config::default())
    }
}

/// A request on its way through redirects.
struct Hop<'a> {
    request: Request,
    deadline: Deadline,
    /// A redirect passed through a third origin, so the first one cannot be vouched for.
    tainted: bool,
    /// Another site was part of the redirects.
    cross_site: bool,
    /// The request of a script is or was at another origin than its page.
    crossed: bool,
    /// The body was already sent over https.
    was_secure: bool,
    receiver: RefCell<&'a mut dyn Receiver>,
    /// Whether the receiver takes the body. Nothing before it was asked.
    taken: Cell<Option<bool>>,
    /// A proxy reads the request and could answer itself.
    through_proxy: Cell<bool>,
}

impl Client {
    pub fn new(config: Config) -> Self {
        let route = Route::new(config.network.clone());
        Self::with_route(config, route)
    }

    pub(crate) fn with_route(config: Config, route: Route) -> Self {
        Self(Arc::new(Inner {
            pool: Pool::new(config.pool),
            route: Mutex::new(Arc::new(route)),
            guard: config.guard,
            cookies: CookieJar::new(config.cookies),
            hsts: Hsts::default(),
            cache: Cache::new(config.cache, config.cache_dir),
            permits: Permits::default(),
            tls: Mutex::default(),
            certificates: Mutex::default(),
            early_time: config.early_time,
            try_time: config.try_time,
            early: Mutex::default(),
        }))
    }

    /// Loads `request` and follows redirects. Blocks until the body is complete.
    pub fn send(&self, request: &Request) -> Result<Response> {
        self.send_watched(request, &mut |_| {})
    }

    /// Like [`Client::send`]. `watch` also sees the body while it arrives. It must be quick,
    /// because it holds up the download. If a request is repeated, the body starts again.
    pub fn send_watched(
        &self,
        request: &Request,
        watch: &mut dyn FnMut(Partial),
    ) -> Result<Response> {
        self.send_to(request, &mut Watched(watch))
    }

    /// Like [`Client::send`], but `receiver` can take the body, for files that are too large
    /// for the memory. The body in the response is empty then.
    pub fn send_to(&self, request: &Request, receiver: &mut dyn Receiver) -> Result<Response> {
        let mut hop = Hop {
            request: request.clone(),
            deadline: Deadline::new(Instant::now() + request.timeout),
            tainted: false,
            cross_site: false,
            crossed: false,
            was_secure: false,
            receiver: RefCell::new(receiver),
            taken: Cell::new(None),
            through_proxy: Cell::new(false),
        };
        if let Some(rules) = request.rules {
            rules.check(&mut hop.request)?;
        }
        let mut response = self.follow(&mut hop)?;
        // Nobody was asked about a file from the cache or an answer without a body.
        if hop.taken.get().is_none() && hop.takes(response.status, &response.headers) {
            let body = std::mem::take(&mut response.body);
            hop.piece(&body)?;
        }
        if request.rules.is_some() {
            let credentials = hop.request.credentials;
            response.headers = cors::visible(&response.headers, response.shape, credentials);
            if matches!(response.shape, Shape::Opaque | Shape::Moved) {
                response.status = 0;
                response.url = request.url.clone();
                response.body = Vec::new();
            }
        }
        Ok(response)
    }

    /// Changes the way to the servers. Requests that are under way still finish on the old one.
    pub fn set_network(&self, network: Network) {
        let mut route = self.0.route.lock().unwrap_or_else(PoisonError::into_inner);
        if route.network == network {
            return;
        }
        *route = Arc::new(route.next(network));
        drop(route);
        self.close_idle();
    }

    fn route(&self) -> Arc<Route> {
        let route = self.0.route.lock();
        route.unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn cookies(&self) -> &CookieJar {
        &self.0.cookies
    }

    /// Hosts that only want secure connections.
    pub fn hsts(&self) -> &Hsts {
        &self.0.hsts
    }

    /// The address to use for a page whose host only wants secure connections.
    fn secure(&self, request: &Request) -> Option<Url> {
        let page = request.kind == Kind::Document;
        page.then(|| self.0.hsts.upgrade(&request.url, date::now()))?
    }

    fn follow(&self, hop: &mut Hop) -> Result<Response> {
        for _ in 0..=MAX_REDIRECTS {
            hop.request.check()?;
            hop.request.cancel = hop.request.cancel.without_limit();
            if let Some(url) = self.secure(&hop.request) {
                hop.go_to(url);
            }
            match self.0.guard.as_ref().map(|guard| guard.check(&hop.request)) {
                None | Some(Verdict::Allow) => {}
                Some(Verdict::Block) => return Err(Error::Blocked),
                Some(Verdict::Replace(url)) => {
                    hop.go_to(url);
                    hop.request.check()?;
                }
                Some(Verdict::Try(url)) => {
                    hop.go_to(url);
                    hop.request.check()?;
                    hop.request.cancel = hop.request.cancel.within(self.0.try_time);
                }
                Some(Verdict::Insecure) => return Err(Error::Insecure),
            }
            // Only now, because the guard can turn http into https.
            hop.request.check_mixed()?;
            hop.request.check_body(hop.was_secure)?;
            hop.was_secure |= hop.request.url.scheme() == "https";
            if let Some(rules) = hop.request.rules {
                hop.apply(rules)?;
                self.ask_first(hop, rules)?;
            }
            let parts = self.load(hop)?;
            if !hop.may_read(&parts.headers) {
                return Err(Error::Refused("the other site does not share this"));
            }
            // Only pages count. As a picture on other sites, a host could store a number in
            // this list and know the person again.
            if hop.request.kind == Kind::Document
                && let Some(line) = http::header(&parts.headers, "strict-transport-security")
            {
                self.0.hsts.store(&hop.request.url, line, date::now());
            }
            let next = match parts.status {
                301 | 302 | 303 | 307 | 308 => http::header(&parts.headers, "location"),
                _ => None,
            };
            let redirects = hop.request.rules.map(|rules| rules.redirects);
            let moved = next.is_some() && redirects == Some(Redirects::Manual);
            let Some(location) = next.filter(|_| !moved) else {
                return Ok(Response {
                    url: hop.request.url.clone(),
                    method: hop.request.method.clone(),
                    status: parts.status,
                    headers: parts.headers,
                    body: parts.body,
                    shape: if moved { Shape::Moved } else { hop.shape() },
                });
            };
            if redirects == Some(Redirects::Refuse) {
                return Err(Error::Refused("the server redirected"));
            }
            let url = hop
                .request
                .url
                .join(&utf8(location))
                .map_err(|_| Error::Protocol("the redirect has no valid address".into()))?;
            // The web must not lead to local files or other programs.
            check_url(&url)?;
            let method = hop.request.method.as_str();
            if (parts.status == 303 && method != "HEAD")
                || (matches!(parts.status, 301 | 302) && method == "POST")
            {
                hop.request.drop_body();
            }
            hop.go_to(url);
        }
        Err(Error::TooManyRedirects)
    }

    /// Asks another origin whether a script may send this, if not every page could do it.
    fn ask_first(&self, hop: &Hop, rules: Rules) -> Result<()> {
        let request = &hop.request;
        if rules.mode != Mode::Cors || !hop.crossed {
            return Ok(());
        }
        let headers = cors::unusual_headers(&request.headers);
        if cors::is_simple_method(&request.method) && headers.is_empty() {
            return Ok(());
        }
        let origin = hop.asker();
        let permits = &self.0.permits;
        if permits.has(request, &origin, &headers) {
            return Ok(());
        }
        let mut question = Request {
            method: "OPTIONS".into(),
            headers: vec![(
                "Access-Control-Request-Method".into(),
                request.method.clone(),
            )],
            body: Vec::new(),
            credentials: false,
            ..request.clone()
        };
        if !headers.is_empty() {
            let names = ("Access-Control-Request-Headers".into(), headers.join(","));
            question.headers.push(names);
        }
        let mut nobody = |_: Partial| {};
        let mut nobody = Watched(&mut nobody);
        let question = Hop {
            request: question,
            deadline: hop.deadline.clone(),
            tainted: hop.tainted,
            cross_site: hop.cross_site,
            crossed: true,
            was_secure: hop.was_secure,
            receiver: RefCell::new(&mut nobody),
            through_proxy: Cell::new(false),
            taken: Cell::new(None),
        };
        let parts = self.exchange(&question, question.headers())?;
        if !cors::permits(parts.status, &parts.headers, &origin, request, &headers) {
            return Err(Error::Refused("the other site does not allow this request"));
        }
        permits.add(request, &origin, headers, &parts.headers);
        Ok(())
    }

    /// Answers from the cache, or asks the server.
    fn load(&self, hop: &Hop) -> Result<Parts> {
        let request = &hop.request;
        let mut headers = hop.headers();
        let cache = &self.0.cache;
        let known = cache.find(request, &headers);
        if let Some(entry) = &known {
            if entry.is_fresh(date::now()) {
                return Ok(entry.parts());
            }
            headers.extend(entry.conditions());
        }
        if request.cache == CacheMode::Reload {
            headers.push(("Cache-Control".into(), "no-cache".into()));
        }
        let parts = self.exchange(hop, headers.clone())?;
        if let Some(entry) = known.filter(|_| parts.status == 304) {
            return Ok(cache.renew(&entry, &parts.headers, date::now()));
        }
        if hop.taken.get() != Some(true) {
            cache.store(request, &headers, &parts, date::now());
        }
        Ok(parts)
    }

    /// One request and its answer, over an open connection if possible.
    fn exchange(&self, hop: &Hop, mut headers: Headers) -> Result<Parts> {
        let request = &hop.request;
        let route = self.route();
        let key = Key::new(&request.url, request.top_site(), route.number);
        let guard = self.0.guard.as_ref();
        let policy = guard.and_then(|guard| guard.cookies(request));
        if request.credentials {
            let context = Context::of(request, hop.cross_site, policy);
            if let Some(cookies) = self.0.cookies.header(&context, date::now()) {
                headers.push(("Cookie".into(), cookies));
            }
        }
        let parts = self.transfer(hop, &route, &key, &headers)?;
        if request.credentials {
            let context = Context::of(request, hop.cross_site, policy);
            let mut refused = false;
            for line in http::all(&parts.headers, "set-cookie") {
                refused |= !self.0.cookies.store(&context, line, date::now());
            }
            if let Some(guard) = guard.filter(|_| refused) {
                guard.cookies_refused(request);
            }
        }
        Ok(parts)
    }

    /// Chooses a connection, and repeats the request if that cannot do any harm.
    fn transfer(
        &self,
        hop: &Hop,
        route: &Arc<Route>,
        key: &Key,
        headers: &Headers,
    ) -> Result<Parts> {
        let request = &hop.request;
        let pool = &self.0.pool;
        // A connection can close just before the request arrives. Then nobody knows if the
        // server acted on it, so only requests without effects use old connections.
        let mut fresh = !request.is_safe();
        let mut tries = 0;
        loop {
            tries += 1;
            match pool.turn(key, fresh, &request.cancel, hop.deadline.at)? {
                Turn::Shared(connection) => {
                    let failure = match hop.send_shared(&connection, headers) {
                        Ok(parts) => return Ok(parts),
                        Err(failure) => failure,
                    };
                    let error = after_sending(failure.error);
                    let broken = matches!(error, Error::Io(_)) && request.is_safe();
                    let taken = hop.taken.get() == Some(true);
                    if tries == MAX_TRIES || taken || !(failure.untouched || broken) {
                        return Err(error);
                    }
                }
                Turn::Slot(mut slot) => {
                    let old = slot.connection.take();
                    let reused = old.is_some();
                    let connection = match old {
                        Some(connection) => connection,
                        None => {
                            match self.open(request, route, key, hop.deadline.at) {
                                Ok(Some(connection)) => connection,
                                // HTTP/2: take a turn on the new shared connection.
                                Ok(None) => {
                                    tries -= 1;
                                    continue;
                                }
                                // Busy servers hang up on some. They got no request yet.
                                Err(Error::Io(_)) if tries < MAX_TRIES => continue,
                                Err(error) => return Err(error),
                            }
                        }
                    };
                    let result = hop.send_alone(slot, connection, headers);
                    let again = reused || request.is_safe() && tries < MAX_TRIES;
                    match result.map_err(after_sending) {
                        Err(Error::Io(_)) if again && hop.taken.get() != Some(true) => fresh = true,
                        result => return result,
                    }
                }
            }
        }
    }

    /// Opens a connection. Nothing means that it speaks HTTP/2 and is in the pool now.
    fn open(
        &self,
        request: &Request,
        route: &Arc<Route>,
        key: &Key,
        deadline: Instant,
    ) -> Result<Option<Connection>> {
        let url = &request.url;
        let tls = || self.tls(&key.top);
        let way = Way {
            route,
            top: &key.top,
            wants: match request.kind {
                Kind::Document => Wants::Page,
                _ => Wants::Part,
            },
            cancel: &request.cancel,
            deadline,
        };
        let stream = stream::open(url, tls, &way)?;
        if let Some(certificate) = stream.certificate() {
            self.remember(url, certificate);
        }
        let pool = &self.0.pool;
        if stream.is_h2() {
            let (tcp, tls) = stream.into_parts();
            pool.share(key, h2::Connection::start(tcp, tls, pool.idle_time())?);
            return Ok(None);
        }
        if key.secure {
            pool.mark_old(key);
        }
        Ok(Some(Connection::new(stream)))
    }

    fn remember(&self, url: &Url, certificate: Certificate) {
        let host = host(url);
        let mut known = self.certificates();
        known.retain(|(other, _)| *other != host);
        if known.len() == MAX_CERTIFICATES {
            known.remove(0);
        }
        known.push((host, certificate));
    }

    fn certificates(&self) -> std::sync::MutexGuard<'_, Vec<(String, Certificate)>> {
        let known = self.0.certificates.lock();
        known.unwrap_or_else(PoisonError::into_inner)
    }

    /// The certificate that a host showed last. Nothing if there was no connection since the
    /// start, for example because all files came from the cache.
    pub fn certificate(&self, url: &Url) -> Option<Certificate> {
        let host = host(url);
        let known = self.certificates();
        let (_, found) = known.iter().find(|(other, _)| *other == host)?;
        Some(found.clone())
    }

    /// Opens the connection for a request that will probably follow, so that it is faster.
    /// Nothing is sent over it. Does not block, and does nothing when the guard blocks the
    /// request, when there is a connection, or when several others are being opened.
    pub fn preconnect(&self, request: &Request) {
        let mut request = request.clone();
        if request.check().is_err() {
            return;
        }
        request.page = 0;
        if let Some(url) = self.secure(&request) {
            request.go_to(url);
        }
        match self.0.guard.as_ref().map(|guard| guard.check(&request)) {
            None | Some(Verdict::Allow) => {}
            Some(Verdict::Block | Verdict::Insecure) => return,
            Some(Verdict::Replace(url) | Verdict::Try(url)) => request.go_to(url),
        }
        let route = self.route();
        let key = Key::new(&request.url, request.top_site(), route.number);
        if request.check().is_err() || request.check_mixed().is_err() || self.0.pool.has(&key) {
            return;
        }
        let mut early = self.early();
        if early.len() >= MAX_EARLY || early.contains(&key) {
            return;
        }
        early.push(key.clone());
        drop(early);
        let client = self.clone();
        let started = std::thread::Builder::new()
            .name("fang-early".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                let opened = client.open_early(&request, &route, &key);
                client.early().retain(|other| *other != key);
                // The wait must not keep a client alive that nobody uses any more.
                let (inner, wait) = (Arc::downgrade(&client.0), client.0.early_time);
                drop(client);
                if opened.is_ok() {
                    std::thread::sleep(wait);
                    if let Some(inner) = inner.upgrade() {
                        inner.pool.close_unused(&key);
                    }
                }
            });
        if started.is_err() {
            self.early().clear();
        }
    }

    fn early(&self) -> std::sync::MutexGuard<'_, Vec<Key>> {
        self.0.early.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn open_early(&self, request: &Request, route: &Arc<Route>, key: &Key) -> Result<()> {
        let deadline = Instant::now() + EARLY_TIMEOUT;
        let pool = &self.0.pool;
        // Holding the slot makes a request that comes now wait for this connection.
        if let Turn::Slot(mut slot) = pool.turn(key, false, &request.cancel, deadline)? {
            match slot.connection.take() {
                Some(connection) => slot.keep(connection),
                None => {
                    if let Some(new) = self.open(request, route, key, deadline)? {
                        slot.keep_unused(new);
                    }
                }
            }
        }
        Ok(())
    }

    fn tls(&self, site: &Site) -> Arc<ClientConfig> {
        let mut configs = self.0.tls.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = match configs.iter().position(|(other, _)| other == site) {
            Some(at) => configs.remove(at),
            None => (site.clone(), stream::tls_config()),
        };
        if configs.len() == MAX_TLS_SITES {
            configs.remove(0);
        }
        let config = entry.1.clone();
        configs.push(entry);
        config
    }

    /// Closes connections that wait for work and forgets TLS sessions.
    /// For background and low memory.
    pub fn close_idle(&self) {
        self.0.pool.close_idle();
        self.route().resolver.close_idle();
        *self.0.tls.lock().unwrap_or_else(PoisonError::into_inner) = Vec::new();
    }

    /// Forgets all files, and which hosts showed a certificate.
    pub fn clear_cache(&self) {
        self.0.cache.clear();
        self.route().resolver.forget();
        self.0.permits.clear();
        self.certificates().clear();
    }

    /// Bytes in the cache. Slow when it is on disk.
    pub fn cache_size(&self) -> usize {
        self.0.cache.size()
    }

    /// Forgets the cookies, files, connections and security rules of a site.
    pub fn clear_site(&self, url: &Url) {
        self.0.cookies.clear_site(url);
        let host = url.host_str().unwrap_or("");
        let domain = crate::site::registrable(host).unwrap_or(host);
        self.0.hsts.clear_domain(domain);
        for scheme in ["http", "https"] {
            let mut url = url.clone();
            if url.set_scheme(scheme).is_ok() {
                self.0.cache.clear_site(&Site::of(&url));
            }
        }
        self.0.permits.clear();
        self.close_idle();
    }

    /// Open connections that wait for the next request.
    pub fn idle_connections(&self) -> usize {
        self.0.pool.idle()
    }
}

/// [`Error::Tls`] means that the connection could not be made, so the server got nothing. When
/// the secure connection breaks later, it may have got the request.
fn after_sending(error: Error) -> Error {
    match error {
        Error::Tls(why) => Error::Io(why),
        error => error,
    }
}

/// Header bytes arrive as one char each, but servers mean UTF-8 in addresses.
fn utf8(text: &str) -> String {
    let bytes: Vec<u8> = text.chars().map(|c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The final answer, not redirects.
impl http::Watch for Hop<'_> {
    fn takes(&self, status: u16, headers: &Headers) -> bool {
        self.request.cancel.lift_limit();
        if (300..400).contains(&status) || self.is_from_proxy(status) || !self.may_show(headers) {
            return false;
        }
        let seen = self.seen(headers);
        let answer = self.partial(status, seen.as_ref().unwrap_or(headers), &[]);
        let takes = self.receiver.borrow_mut().takes(answer);
        self.taken.set(Some(takes));
        if takes {
            self.deadline.lift();
        }
        takes
    }

    fn piece(&self, piece: &[u8]) -> io::Result<()> {
        self.request.cancel.check()?;
        self.receiver.borrow_mut().piece(piece)
    }

    fn show(&self, status: u16, headers: &Headers, body: &[u8]) {
        if !(300..400).contains(&status) && !self.is_from_proxy(status) && self.may_show(headers) {
            let seen = self.seen(headers);
            let answer = self.partial(status, seen.as_ref().unwrap_or(headers), body);
            self.receiver.borrow_mut().show(answer);
        }
    }
}

impl Hop<'_> {
    /// The proxy wants a password. Its page must not look like one of the server.
    fn is_from_proxy(&self, status: u16) -> bool {
        self.through_proxy.get() && status == 407
    }

    /// The rules of a script for the address where the request is now.
    fn apply(&mut self, rules: Rules) -> Result<()> {
        let request = &mut self.request;
        let from = request.initiator.as_ref().unwrap_or(&request.url);
        self.crossed |= !same_origin(from, &request.url);
        if self.crossed && rules.mode == Mode::SameOrigin {
            return Err(Error::Refused("this is another site"));
        }
        request.credentials = rules.sends_cookies(self.crossed);
        Ok(())
    }

    fn shape(&self) -> Shape {
        match self.request.rules {
            Some(rules) if self.crossed && rules.mode == Mode::NoCors => Shape::Opaque,
            Some(_) if self.crossed => Shape::Shared,
            _ => Shape::Basic,
        }
    }

    /// Whether the page that asked may go on with this answer.
    fn may_read(&self, headers: &Headers) -> bool {
        self.shape() != Shape::Shared
            || cors::shares(headers, &self.asker(), self.request.credentials)
    }

    /// Whether the page may see this while it arrives.
    fn may_show(&self, headers: &Headers) -> bool {
        self.shape() != Shape::Opaque && self.may_read(headers)
    }

    /// The headers without those that the page must not see.
    fn seen(&self, headers: &Headers) -> Option<Headers> {
        self.request.rules?;
        let credentials = self.request.credentials;
        Some(cors::visible(headers, self.shape(), credentials))
    }

    fn partial<'a>(&'a self, status: u16, headers: &'a Headers, body: &'a [u8]) -> Partial<'a> {
        Partial {
            url: &self.request.url,
            method: &self.request.method,
            status,
            headers,
            body,
            shape: self.shape(),
        }
    }

    fn go_to(&mut self, url: Url) {
        let from = &self.request.url;
        let initiator = self.request.initiator.as_ref();
        if !same_origin(from, &url) && initiator.is_some_and(|first| !same_origin(first, from)) {
            self.tainted = true;
        }
        // The visited site chose the next address, so a file request can now be a forgery.
        if self.request.kind != Kind::Document && Site::of(from) != Site::of(&url) {
            self.cross_site = true;
        }
        self.request.go_to(url);
    }

    /// Everything except `Host` and the headers about the connection.
    fn headers(&self) -> Headers {
        let request = &self.request;
        let mut headers = Headers::new();
        let mut add = |name: &str, value: &str| headers.push((name.into(), value.into()));
        for (name, value) in [
            ("User-Agent", USER_AGENT),
            ("Accept", request.kind.accept()),
        ] {
            if http::header(&request.headers, name).is_none() {
                add(name, value);
            }
        }
        // Old proxies break brotli on plain http, so browsers do not ask for it there.
        let secure = request.url.scheme() == "https";
        add(
            "Accept-Encoding",
            match secure {
                _ if request.plain => "identity",
                true => "gzip, deflate, br",
                false => "gzip, deflate",
            },
        );
        if request.gpc {
            add("Sec-GPC", "1");
        }
        if let Some(referer) = request.referer() {
            add("Referer", &referer);
        }
        if let Some(origin) = self.origin() {
            add("Origin", &origin);
        }
        headers.extend(request.headers.iter().cloned());
        headers
    }

    /// Tells the server who asks. Servers use it to refuse forged forms.
    fn origin(&self) -> Option<String> {
        let request = &self.request;
        let from = request.initiator.as_ref()?;
        let is_silent = request
            .rules
            .is_some_and(|rules| rules.mode == Mode::NoCors);
        // Scripts without cookies are asked for in the same way, see `Response::is_shared_with`.
        let asks = match request.kind {
            Kind::Fetch => !is_silent,
            Kind::Script => !request.credentials,
            _ => false,
        };
        let cross_fetch = asks && (self.crossed || !same_origin(from, &request.url));
        if request.is_safe() && !cross_fetch {
            return None;
        }
        let downgrade = from.scheme() == "https" && request.url.scheme() == "http";
        Some(if self.tainted || downgrade && request.rules.is_none() {
            "null".into()
        } else {
            origin(from)
        })
    }

    /// The name of the page that asks, as [`Self::origin`] tells it.
    fn asker(&self) -> String {
        match &self.request.initiator {
            Some(from) if !self.tainted => origin(from),
            _ => "null".into(),
        }
    }

    /// One request on a connection that serves nobody else at the same time.
    fn send_alone(
        &self,
        slot: Slot,
        mut connection: Connection,
        headers: &Headers,
    ) -> Result<Parts> {
        let request = &self.request;
        let wire = connection.get_mut().wire();
        wire.deadline = self.deadline.clone();
        wire.cancel = request.cancel.clone();
        let forward = wire.forward.clone();
        self.write(headers, connection.get_mut(), forward.as_ref())?;
        let bodiless = request.method == "HEAD";
        self.through_proxy.set(forward.is_some());
        let (parts, keep) = http::read(&mut connection, bodiless, request.limit(), self)?;
        if self.is_from_proxy(parts.status) {
            return Err(Error::Proxy(ProxyProblem::Login));
        }
        if keep && connection.buffer().is_empty() {
            slot.keep(connection);
        }
        Ok(parts)
    }

    fn send_shared(
        &self,
        connection: &Arc<h2::Connection>,
        headers: &Headers,
    ) -> std::result::Result<Parts, h2::Failure> {
        // Only a secure tunnel gets here.
        self.through_proxy.set(false);
        let request = &self.request;
        let headers: Vec<_> = headers
            .iter()
            .map(|(name, value)| (name.to_ascii_lowercase(), value.as_str()))
            .collect();
        let length = request.body.len().to_string();
        let (host, path) = (host(&request.url), path(&request.url));
        let mut head = vec![
            (":method", request.method.as_str()),
            (":scheme", request.url.scheme()),
            (":authority", host.as_str()),
            (":path", path),
        ];
        head.extend(headers.iter().map(|(name, value)| (name.as_str(), *value)));
        if self.has_body() {
            head.push(("content-length", &length));
        }
        connection.request(
            &head,
            &request.body,
            request.limit(),
            &request.cancel,
            &self.deadline,
            self,
        )
    }

    /// POST and others send a length even if the body is empty.
    fn has_body(&self) -> bool {
        !self.request.body.is_empty() || !self.request.is_safe()
    }

    fn write(
        &self,
        headers: &Headers,
        stream: &mut impl Write,
        forward: Option<&Forward>,
    ) -> Result<()> {
        let request = &self.request;
        let mut head = format!(
            "{} {}{} HTTP/1.1\r\nHost: {}\r\n",
            request.method,
            // A proxy needs the whole address.
            forward.map_or(String::new(), |_| format!("http://{}", host(&request.url))),
            path(&request.url),
            host(&request.url)
        );
        if let Some(login) = forward.and_then(|forward| forward.authorization.as_ref()) {
            head += &format!("Proxy-Authorization: {login}\r\n");
        }
        for (name, value) in headers {
            head += &format!("{name}: {value}\r\n");
        }
        if self.has_body() {
            head += &format!("Content-Length: {}\r\n", request.body.len());
        }
        head += "\r\n";
        // Every char of a header is one byte. `Request::check` refuses others.
        let head: Vec<u8> = head.chars().map(|c| c as u8).collect();
        stream.write_all(&head)?;
        stream.write_all(&request.body)?;
        Ok(stream.flush()?)
    }
}

/// Host and port, if it is not the usual one.
fn host(url: &Url) -> String {
    let host = url.host_str().unwrap_or("");
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.into(),
    }
}

/// Path and query as they are sent.
fn path(url: &Url) -> &str {
    let text = &url[url::Position::BeforePath..url::Position::AfterQuery];
    if text.is_empty() { "/" } else { text }
}
