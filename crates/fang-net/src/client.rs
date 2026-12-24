//! Sends requests: redirects, connection reuse and the headers of the browser.

use crate::cache::{Cache, CacheMode};
use crate::cookie::{Context, CookieJar, CookiePolicy};
use crate::date;
use crate::error::{Error, Result};
use crate::http::{self, Headers, Parts};
use crate::pool::{Connection, Key, Pool, PoolLimits};
use crate::request::{Kind, Request, check_url};
use crate::site::{Site, origin, same_origin};
use crate::stream;
use rustls::ClientConfig;
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;
use url::Url;

const MAX_REDIRECTS: usize = 20;
const MAX_TLS_SITES: usize = 16;
const USER_AGENT: &str = concat!("Fang/", env!("CARGO_PKG_VERSION"));

#[derive(Debug)]
pub struct Response {
    /// Final address after redirects.
    pub url: Url,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        http::header(&self.headers, name)
    }
}

/// Looks at every address before anything is sent to it, also after redirects.
pub trait Guard: Send + Sync {
    fn check(&self, request: &Request) -> Verdict;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Block,
    /// Load this address instead. It is not checked again.
    Replace(Url),
}

pub struct Config {
    pub pool: PoolLimits,
    pub guard: Option<Arc<dyn Guard>>,
    pub cookies: CookiePolicy,
    /// In bytes. Zero turns the cache off.
    pub cache: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            pool: PoolLimits::default(),
            guard: None,
            cookies: CookiePolicy::default(),
            cache: 8 * 1024 * 1024,
        }
    }
}

/// Loads things. Cheap to clone; clones share everything. Use one client per profile
/// and a separate one for private windows.
#[derive(Clone)]
pub struct Client(Arc<Inner>);

struct Inner {
    pool: Pool,
    guard: Option<Arc<dyn Guard>>,
    cookies: CookieJar,
    cache: Cache,
    /// Newest last.
    tls: Mutex<Vec<(Site, Arc<ClientConfig>)>>,
}

impl Default for Client {
    fn default() -> Self {
        Self::new(Config::default())
    }
}

/// A request on its way through redirects.
struct Hop {
    request: Request,
    deadline: Instant,
    /// A redirect passed through a third origin, so the first one cannot be vouched for.
    tainted: bool,
    /// Another site was part of the redirects.
    cross_site: bool,
}

impl Client {
    pub fn new(config: Config) -> Self {
        Self(Arc::new(Inner {
            pool: Pool::new(config.pool),
            guard: config.guard,
            cookies: CookieJar::new(config.cookies),
            cache: Cache::new(config.cache),
            tls: Mutex::default(),
        }))
    }

    /// Loads `request` and follows redirects. Blocks until the body is complete.
    pub fn send(&self, request: &Request) -> Result<Response> {
        let mut hop = Hop {
            request: request.clone(),
            deadline: Instant::now() + request.timeout,
            tainted: false,
            cross_site: false,
        };
        self.follow(&mut hop)
    }

    pub fn cookies(&self) -> &CookieJar {
        &self.0.cookies
    }

    fn follow(&self, hop: &mut Hop) -> Result<Response> {
        for _ in 0..=MAX_REDIRECTS {
            hop.request.check()?;
            match self.0.guard.as_ref().map(|guard| guard.check(&hop.request)) {
                None | Some(Verdict::Allow) => {}
                Some(Verdict::Block) => return Err(Error::Blocked),
                Some(Verdict::Replace(url)) => {
                    hop.go_to(url);
                    hop.request.check()?;
                }
            }
            let parts = self.load(hop)?;
            let next = match parts.status {
                301 | 302 | 303 | 307 | 308 => http::header(&parts.headers, "location"),
                _ => None,
            };
            let Some(location) = next else {
                return Ok(Response {
                    url: hop.request.url.clone(),
                    status: parts.status,
                    headers: parts.headers,
                    body: parts.body,
                });
            };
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
        cache.store(request, &headers, &parts, date::now());
        Ok(parts)
    }

    /// One request and its answer, over an open connection if possible.
    fn exchange(&self, hop: &Hop, mut headers: Headers) -> Result<Parts> {
        let request = &hop.request;
        let key = Key::new(&request.url, request.top_site());
        if request.credentials {
            let context = Context::of(request, hop.cross_site);
            if let Some(cookies) = self.0.cookies.header(&context, date::now()) {
                headers.push(("Cookie".into(), cookies));
            }
        }
        // A connection can close just before the request arrives. Then nobody knows if the
        // server acted on it, so only requests without effects use old connections.
        let mut fresh = !request.is_safe();
        loop {
            let pool = &self.0.pool;
            let mut slot = pool.slot(&key, fresh, &request.cancel, hop.deadline)?;
            let old = slot.connection.take();
            let reused = old.is_some();
            let mut connection = match old {
                Some(connection) => connection,
                None => Connection::new(stream::open(
                    &request.url,
                    || self.tls(&key.top),
                    &request.cancel,
                    hop.deadline,
                )?),
            };
            let wire = connection.get_mut().wire();
            wire.deadline = hop.deadline;
            wire.cancel = request.cancel.clone();
            if let Err(error) = hop.write(&headers, &mut connection) {
                if reused && !matches!(error, Error::Timeout | Error::Cancelled) {
                    fresh = true;
                    continue;
                }
                return Err(error);
            }
            let (parts, keep) =
                http::read(&mut connection, request.method == "HEAD", request.limit())?;
            if request.credentials {
                let context = Context::of(request, hop.cross_site);
                for line in http::all(&parts.headers, "set-cookie") {
                    self.0.cookies.store(&context, line, date::now());
                }
            }
            if keep && connection.buffer().is_empty() {
                slot.keep(connection);
            }
            return Ok(parts);
        }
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
        *self.0.tls.lock().unwrap_or_else(PoisonError::into_inner) = Vec::new();
    }

    pub fn clear_cache(&self) {
        self.0.cache.clear();
    }

    /// Bytes in the cache.
    pub fn cache_size(&self) -> usize {
        self.0.cache.size()
    }

    /// Forgets the cookies, files and connections of a site.
    pub fn clear_site(&self, url: &Url) {
        self.0.cookies.clear_site(url);
        for scheme in ["http", "https"] {
            let mut url = url.clone();
            if url.set_scheme(scheme).is_ok() {
                self.0.cache.clear_site(&Site::of(&url));
            }
        }
        self.close_idle();
    }

    /// Open connections that wait for the next request.
    pub fn idle_connections(&self) -> usize {
        self.0.pool.idle()
    }
}

/// Header bytes arrive as one char each, but servers mean UTF-8 in addresses.
fn utf8(text: &str) -> String {
    let bytes: Vec<u8> = text.chars().map(|c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

impl Hop {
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
            if secure {
                "gzip, deflate, br"
            } else {
                "gzip, deflate"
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
        let cross_fetch = request.kind == Kind::Fetch && !same_origin(from, &request.url);
        if request.is_safe() && !cross_fetch {
            return None;
        }
        let downgrade = from.scheme() == "https" && request.url.scheme() == "http";
        Some(if self.tainted || downgrade {
            "null".into()
        } else {
            origin(from)
        })
    }

    /// Writes the request and waits for the first byte of the answer.
    fn write(&self, headers: &Headers, connection: &mut Connection) -> Result<()> {
        let Request {
            method, url, body, ..
        } = &self.request;
        let mut head = format!("{method} {}", url.path());
        if let Some(query) = url.query() {
            head += "?";
            head += query;
        }
        head += " HTTP/1.1\r\nHost: ";
        head += url.host_str().unwrap_or("");
        if let Some(port) = url.port() {
            head += &format!(":{port}");
        }
        head += "\r\n";
        for (name, value) in headers {
            head += &format!("{name}: {value}\r\n");
        }
        if !body.is_empty() || !self.request.is_safe() {
            head += &format!("Content-Length: {}\r\n", body.len());
        }
        head += "\r\n";
        let stream = connection.get_mut();
        // Every char of a header is one byte. `Request::check` refuses others.
        let head: Vec<u8> = head.chars().map(|c| c as u8).collect();
        stream.write_all(&head)?;
        stream.write_all(body)?;
        stream.flush()?;
        if connection.fill_buf()?.is_empty() {
            return Err(Error::Io("the server closed it without an answer".into()));
        }
        Ok(())
    }
}
