//! What to load, for whom, and within which limits.

use crate::cache::CacheMode;
use crate::cors::Rules;
use crate::error::{Error, Result};
use crate::site::{self, Site};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use url::Url;

const MB: u64 = 1024 * 1024;

/// What the answer is used for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A page in a tab. It is always its own top-level site.
    Document,
    Frame,
    Style,
    Script,
    Image,
    Font,
    Media,
    /// Requests made by scripts.
    Fetch,
    Other,
}

impl Kind {
    /// Limit after decompression, so a small response cannot fill the memory.
    pub fn max_body(self) -> u64 {
        match self {
            Self::Style => 8 * MB,
            Self::Script | Self::Font => 16 * MB,
            Self::Media => 64 * MB,
            _ => 32 * MB,
        }
    }

    pub(crate) fn accept(self) -> &'static str {
        match self {
            Self::Document | Self::Frame => "text/html,application/xhtml+xml,*/*;q=0.8",
            Self::Style => "text/css,*/*;q=0.1",
            Self::Image => "image/*,*/*;q=0.8",
            _ => "*/*",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    pub url: Url,
    /// Extra headers. `Host`, `Cookie`, `Origin`, `Referer` and headers about the
    /// connection are made by the client and are refused here. Each `char` of a value is
    /// sent as one byte.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub kind: Kind,
    /// The page in the address bar. Without it the request counts as its own page.
    pub top: Option<Url>,
    /// The document that asked for this. `None` means that a person typed the address.
    pub initiator: Option<Url>,
    /// Sent as `Referer`, but other origins only ever see the origin part.
    pub referrer: Option<Url>,
    /// Send and store cookies.
    pub credentials: bool,
    /// A script asks. The initiator is its page, and the answer only has what that may see.
    pub rules: Option<Rules>,
    pub cache: CacheMode,
    /// Ask for the bytes as the server has them, not compressed for the way. Only then a part
    /// of a file fits to the rest.
    pub plain: bool,
    /// Send `Sec-GPC: 1`: do not sell or share my data.
    pub gpc: bool,
    /// For the whole request, including redirects.
    pub timeout: Duration,
    /// Replaces the limit of [`Kind::max_body`].
    pub max_body: Option<u64>,
    pub cancel: Cancel,
    /// Number of the page that needs this, for the guard. 0 if it is for no page.
    pub page: u64,
}

impl Request {
    /// A page that a person opens.
    pub fn page(url: Url) -> Self {
        Self {
            method: "GET".into(),
            url,
            headers: Vec::new(),
            body: Vec::new(),
            kind: Kind::Document,
            top: None,
            initiator: None,
            referrer: None,
            credentials: true,
            rules: None,
            cache: CacheMode::Default,
            plain: false,
            gpc: true,
            timeout: Duration::from_secs(60),
            max_body: None,
            cancel: Cancel::default(),
            page: 0,
        }
    }

    /// A page opened by a link or form on another page.
    pub fn link(url: Url, from: &Url) -> Self {
        Self {
            initiator: Some(from.clone()),
            referrer: Some(from.clone()),
            ..Self::page(url)
        }
    }

    /// Something that the page `top` needs.
    pub fn resource(kind: Kind, url: Url, top: &Url) -> Self {
        Self {
            kind,
            top: Some(top.clone()),
            ..Self::link(url, top)
        }
    }

    /// The site that cookies, cache and connections are kept apart by.
    pub fn top_site(&self) -> Site {
        Site::of(self.top_url())
    }

    pub(crate) fn top_url(&self) -> &Url {
        match &self.top {
            Some(top) if self.kind != Kind::Document => top,
            _ => &self.url,
        }
    }

    pub(crate) fn limit(&self) -> u64 {
        self.max_body.unwrap_or(self.kind.max_body())
    }

    /// GET and HEAD change nothing on the server, so they can be sent again.
    pub(crate) fn is_safe(&self) -> bool {
        matches!(self.method.as_str(), "GET" | "HEAD")
    }

    /// Refuses everything that could change the meaning of the bytes on the wire.
    pub(crate) fn check(&self) -> Result<()> {
        check_url(&self.url)?;
        if !is_token(&self.method) || matches!(self.method.as_str(), "CONNECT" | "TRACE" | "TRACK")
        {
            return Err(Error::BadRequest(format!("method {:?}", self.method)));
        }
        if self.headers.len() > 100 {
            return Err(Error::BadRequest("too many headers".into()));
        }
        for (name, value) in &self.headers {
            let value_ok = value.len() <= 16 * 1024
                && value
                    .chars()
                    .all(|c| c == '\t' || (' '..='\u{ff}').contains(&c) && c != '\x7f');
            if !is_token(name) || !value_ok || is_reserved(name) {
                return Err(Error::BadRequest(format!("header {name:?}")));
            }
        }
        Ok(())
    }

    /// A secure page must not depend on files that anyone on the way can change.
    pub(crate) fn check_mixed(&self) -> Result<()> {
        if self.url.scheme() == "http" && self.top_url().scheme() == "https" {
            return Err(Error::MixedContent);
        }
        Ok(())
    }

    /// What was entered on the way to a secure server must not be repeated for everyone to read,
    /// even if that server asks for it.
    pub(crate) fn check_body(&self, was_secure: bool) -> Result<()> {
        if was_secure && self.url.scheme() == "http" && !self.body.is_empty() {
            return Err(Error::InsecureForm);
        }
        Ok(())
    }

    /// Points the request to another address, after a redirect or a decision of the guard.
    /// Secrets that were meant for the first server do not go along.
    pub(crate) fn go_to(&mut self, mut url: Url) {
        if url.fragment().is_none() {
            url.set_fragment(self.url.fragment());
        }
        if !site::same_origin(&self.url, &url) {
            self.headers
                .retain(|(name, _)| !name.eq_ignore_ascii_case("authorization"));
        }
        self.url = url;
    }

    /// Turns the request into a plain GET, as browsers do after most redirects.
    pub(crate) fn drop_body(&mut self) {
        self.method = "GET".into();
        self.body = Vec::new();
        self.headers.retain(|(name, _)| {
            !name
                .get(..8)
                .is_some_and(|start| start.eq_ignore_ascii_case("content-"))
        });
    }

    /// `strict-origin-when-cross-origin`, the default of the web.
    pub fn referer(&self) -> Option<String> {
        let mut from = self.referrer.clone()?;
        if !matches!(from.scheme(), "http" | "https")
            || (from.scheme() == "https" && self.url.scheme() == "http")
        {
            return None;
        }
        if !site::same_origin(&from, &self.url) {
            return Some(site::origin(&from) + "/");
        }
        from.set_fragment(None);
        from.set_username("").ok()?;
        from.set_password(None).ok()?;
        Some(from.into())
    }
}

fn is_token(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 256
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

fn is_reserved(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("proxy-")
        || matches!(
            name.as_str(),
            "accept-encoding"
                | "connection"
                | "content-length"
                | "cookie"
                | "expect"
                | "host"
                | "http2-settings"
                | "keep-alive"
                | "origin"
                | "referer"
                | "sec-gpc"
                | "te"
                | "trailer"
                | "transfer-encoding"
                | "upgrade"
        )
}

/// Ports of other services. A page could use the browser to talk to them.
/// The list comes from the Fetch standard.
const BAD_PORTS: &[u16] = &[
    1, 7, 9, 11, 13, 15, 17, 19, 20, 21, 22, 23, 25, 37, 42, 43, 53, 69, 77, 79, 87, 95, 101, 102,
    103, 104, 109, 110, 111, 113, 115, 117, 119, 123, 135, 137, 139, 143, 161, 179, 389, 427, 465,
    512, 513, 514, 515, 526, 530, 531, 532, 540, 548, 554, 556, 563, 587, 601, 636, 989, 990, 993,
    995, 1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668,
    6669, 6679, 6697, 10080,
];

pub(crate) fn check_url(url: &Url) -> Result<()> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Error::Scheme(url.scheme().into()));
    }
    if url.host_str().unwrap_or("").is_empty() {
        return Err(Error::Address("it has no host"));
    }
    if url.port().is_some_and(|port| BAD_PORTS.contains(&port)) {
        return Err(Error::Address("the port belongs to another service"));
    }
    if url.as_str().len() > 1024 * 1024 {
        return Err(Error::Address("it is too long"));
    }
    Ok(())
}

/// Stops requests from another thread. One token can serve all requests of a page.
/// Requests look at it many times a second, so they stop soon but not at once.
#[derive(Clone, Debug, Default)]
pub struct Cancel {
    stopped: Arc<AtomicBool>,
    /// The server has to start its answer until then, unless the limit was lifted.
    limit: Option<(Instant, Arc<AtomicBool>)>,
}

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stops all running requests with this token, and refuses new ones.
    pub fn cancel(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    /// The same token for a request that gives up when there is no answer in this time.
    pub(crate) fn within(&self, time: Duration) -> Self {
        Self {
            stopped: self.stopped.clone(),
            limit: Some((Instant::now() + time, Arc::default())),
        }
    }

    /// The same token without a limit.
    pub(crate) fn without_limit(&self) -> Self {
        Self {
            stopped: self.stopped.clone(),
            limit: None,
        }
    }

    /// The server answers, so the rest may take longer.
    pub(crate) fn lift_limit(&self) {
        if let Some((_, lifted)) = &self.limit {
            lifted.store(true, Ordering::Relaxed);
        }
    }

    pub(crate) fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if let Some((end, lifted)) = &self.limit
            && !lifted.load(Ordering::Relaxed)
            && Instant::now() >= *end
        {
            return Err(Error::Timeout);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn refuses_injected_headers() {
        let check = |name: &str, value: &str| {
            let mut request = Request::page(url("https://a.test/"));
            request.headers = vec![(name.into(), value.into())];
            request.check().is_ok()
        };
        assert!(check("X-Test", "a\tb ü"));
        for (name, value) in [
            ("X", "a\r\nCookie: x"),
            ("X", "a\nb"),
            ("X", "a\0"),
            // Cut to one byte, this would become a line break.
            ("X", "a\u{10a}b"),
            ("X: y", ""),
            ("", "x"),
            ("cookie", "a=b"),
            ("Host", "b.test"),
            ("Content-Length", "1"),
        ] {
            assert!(!check(name, value), "{name:?} {value:?}");
        }
        for method in ["", "GET /x", "GET\r\n", "TRACE"] {
            let mut request = Request::page(url("https://a.test/"));
            request.method = method.into();
            assert!(request.check().is_err());
        }
    }

    #[test]
    fn refuses_addresses() {
        for text in [
            "file:///C:/x",
            "data:,x",
            "http://a.test:25/",
            "ftp://a.test/",
        ] {
            assert!(check_url(&url(text)).is_err(), "{text}");
        }
        let top = url("https://a.test/");
        let request = Request::resource(Kind::Script, url("http://a.test/x"), &top);
        assert_eq!(request.check_mixed(), Err(Error::MixedContent));
    }

    #[test]
    fn trims_referrer() {
        let from = url("https://u:p@a.test/secret?q#f");
        let referer = |to| Request::link(url(to), &from).referer();
        assert_eq!(
            referer("https://a.test/x").as_deref(),
            Some("https://a.test/secret?q")
        );
        assert_eq!(
            referer("https://b.test/").as_deref(),
            Some("https://a.test/")
        );
        assert_eq!(referer("http://a.test/"), None);
    }

    #[test]
    fn forgets_secrets_between_origins() {
        let mut request = Request::page(url("https://a.test/#f"));
        request.headers = vec![("Authorization".into(), "x".into())];
        request.go_to(url("https://a.test/2"));
        assert_eq!(request.headers.len(), 1);
        request.go_to(url("https://b.a.test/"));
        assert_eq!(request.headers.len(), 0);
        assert_eq!(request.url.fragment(), Some("f"));
    }
}
