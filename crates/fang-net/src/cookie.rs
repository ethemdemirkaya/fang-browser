//! Cookies, as RFC 6265bis describes them.
//!
//! Cookies of third parties are kept apart for every top-level site, so an advertiser
//! that is present on two sites cannot connect the visits.

use crate::date;
use crate::request::{Kind, Request};
use crate::site::{Site, registrable};
use std::cmp::Reverse;
use std::sync::{Mutex, MutexGuard, PoisonError};
use url::{Host, Url};

const MAX_SIZE: usize = 4096;
const MAX_ATTRIBUTE: usize = 1024;
const MAX_PER_DOMAIN: usize = 150;
const MAX_COOKIES: usize = 3000;
const MAX_AGE: u64 = 400 * 24 * 60 * 60;
/// Servers refuse longer headers anyway.
const MAX_HEADER: usize = 32 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SameSite {
    /// Sent everywhere, as far as the policy allows it.
    None,
    /// Sent to other sites only when a person follows a link. The default.
    Lax,
    Strict,
}

/// One cookie. All fields are plain values, so a store can write them to disk.
/// Each `char` of the name and value stands for one byte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    /// Not sent to subdomains.
    pub host_only: bool,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: SameSite,
    /// Seconds since 1970. Without it the cookie ends with the session.
    pub expires: Option<u64>,
    pub created: u64,
    pub last_used: u64,
    /// The top-level site if this was set by a third party, see [`Site::as_str`].
    pub partition: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CookiePolicy {
    /// Third parties get separate cookies for every top-level site.
    #[default]
    PartitionThirdParty,
    BlockThirdParty,
    BlockAll,
}

/// Who asks, and in which situation.
pub(crate) struct Context<'a> {
    url: &'a Url,
    /// The top-level site, if `url` is not part of it.
    partition: Option<Site>,
    /// Another site caused the request, so only `SameSite=None` cookies take part ...
    cross_site: bool,
    /// ... unless this is a page that a person opens.
    navigation: bool,
    safe: bool,
    http: bool,
    /// Replaces the policy of the jar.
    policy: Option<CookiePolicy>,
}

impl<'a> Context<'a> {
    /// `cross_site` is set after a redirect through another site.
    pub fn of(request: &'a Request, cross_site: bool, policy: Option<CookiePolicy>) -> Self {
        let site = Site::of(&request.url);
        let top = request.top_site();
        let initiator = request.initiator.as_ref().map(Site::of);
        Self {
            url: &request.url,
            cross_site: cross_site || site != top || initiator.is_some_and(|from| from != site),
            partition: (site != top).then_some(top),
            navigation: request.kind == Kind::Document,
            safe: request.is_safe(),
            http: true,
            policy,
        }
    }

    fn script(url: &'a Url, top: &Url) -> Self {
        let top = Site::of(top);
        let foreign = Site::of(url) != top;
        Self {
            url,
            cross_site: foreign,
            partition: foreign.then_some(top),
            navigation: false,
            safe: true,
            http: false,
            policy: None,
        }
    }

    fn allows(&self, cookie: &Cookie) -> bool {
        match cookie.same_site {
            SameSite::None => true,
            SameSite::Lax => !self.cross_site || (self.navigation && self.safe),
            SameSite::Strict => !self.cross_site,
        }
    }
}

/// The cookies of one profile, in memory.
#[derive(Default)]
pub struct CookieJar(Mutex<State>);

#[derive(Default)]
struct State {
    cookies: Vec<Cookie>,
    policy: CookiePolicy,
    changes: u64,
}

fn domain(url: &Url) -> &str {
    let host = url.host_str().unwrap_or("");
    registrable(host).unwrap_or(host)
}

/// Whether a cookie was set by a site or by a third party on its pages.
fn belongs_to(cookie: &Cookie, domain: &str) -> bool {
    match &cookie.partition {
        None => domain_matches(&cookie.domain, domain),
        Some(site) => site
            .split_once("://")
            .is_some_and(|(_, host)| host == domain),
    }
}

impl CookieJar {
    pub fn new(policy: CookiePolicy) -> Self {
        let jar = Self::default();
        jar.set_policy(policy);
        jar
    }

    pub fn set_policy(&self, policy: CookiePolicy) {
        self.state().policy = policy;
    }

    /// Grows with every change, so the store knows when to save.
    pub fn changes(&self) -> u64 {
        self.state().changes
    }

    /// A copy of all cookies. Those without `expires` must not be saved for longer than
    /// the session.
    pub fn export(&self) -> Vec<Cookie> {
        let mut state = self.state();
        state.drop_expired(date::now());
        state.cookies.clone()
    }

    /// Adds cookies from a store. Damaged ones are left out.
    pub fn import(&self, cookies: impl IntoIterator<Item = Cookie>) {
        let mut state = self.state();
        for cookie in cookies {
            if is_clean(&cookie) {
                state.insert(cookie, date::now());
            }
        }
    }

    pub fn clear(&self) {
        self.state().retain(|_| false);
    }

    /// Forgets a site: its own cookies, and those of third parties on its pages.
    pub fn clear_site(&self, url: &Url) {
        let domain = domain(url);
        self.state().retain(|cookie| !belongs_to(cookie, domain));
    }

    /// How many cookies [`Self::clear_site`] would delete.
    pub fn count_site(&self, url: &Url) -> usize {
        let domain = domain(url);
        let mut state = self.state();
        state.drop_expired(date::now());
        let cookies = state.cookies.iter();
        cookies.filter(|cookie| belongs_to(cookie, domain)).count()
    }

    /// `document.cookie` of the document `url` in a tab that shows `top`.
    pub fn read_script(&self, url: &Url, top: &Url) -> String {
        let text = self.header(&Context::script(url, top), date::now());
        let bytes: Vec<u8> = text.unwrap_or_default().chars().map(|c| c as u8).collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// An assignment to `document.cookie`.
    pub fn write_script(&self, url: &Url, top: &Url, text: &str) {
        let line: String = text.bytes().map(char::from).collect();
        self.store(&Context::script(url, top), &line, date::now());
    }

    /// The `Cookie` header for a request.
    pub(crate) fn header(&self, context: &Context, now: u64) -> Option<String> {
        let mut state = self.state();
        if !state.allows(context) {
            return None;
        }
        let host = context.url.host_str()?;
        let is_name = matches!(context.url.host(), Some(Host::Domain(_)));
        let partition = context.partition.as_ref().map(Site::as_str);
        let mut found: Vec<_> = state
            .cookies
            .iter_mut()
            .filter(|cookie| {
                let domain = cookie.domain == host
                    || (!cookie.host_only && is_name && domain_matches(host, &cookie.domain));
                domain
                    && cookie.partition.as_deref() == partition
                    && path_matches(context.url.path(), &cookie.path)
                    && (!cookie.secure || context.url.scheme() == "https")
                    && (!cookie.http_only || context.http)
                    && cookie.expires.is_none_or(|end| end > now)
                    && context.allows(cookie)
            })
            .collect();
        // Longer paths first, then older cookies.
        found.sort_by_key(|cookie| (Reverse(cookie.path.len()), cookie.created));
        let mut header = String::new();
        for cookie in found {
            if header.len() + cookie.name.len() + cookie.value.len() > MAX_HEADER {
                break;
            }
            cookie.last_used = now;
            if !header.is_empty() {
                header += "; ";
            }
            if !cookie.name.is_empty() {
                header += &cookie.name;
                header += "=";
            }
            header += &cookie.value;
        }
        (!header.is_empty()).then_some(header)
    }

    /// Handles one `Set-Cookie` line. Returns `false` if the policy does not allow it.
    pub(crate) fn store(&self, context: &Context, line: &str, now: u64) -> bool {
        let mut state = self.state();
        if !state.allows(context) {
            return false;
        }
        if let Some(cookie) = parse(context, line, now) {
            state.put(cookie, context.http, now);
        }
        true
    }

    /// The domains of all sites that have something here, also through third parties.
    pub fn domains(&self) -> std::collections::BTreeSet<String> {
        let state = self.state();
        let cookies = state.cookies.iter().map(|cookie| match &cookie.partition {
            Some(site) => site.split_once("://").map_or("", |(_, host)| host),
            None => registrable(&cookie.domain).unwrap_or(&cookie.domain),
        });
        cookies.map(str::to_owned).collect()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn allows(&self, context: &Context) -> bool {
        match context.policy.unwrap_or(self.policy) {
            CookiePolicy::PartitionThirdParty => true,
            CookiePolicy::BlockThirdParty => context.partition.is_none(),
            CookiePolicy::BlockAll => false,
        }
    }

    fn put(&mut self, mut cookie: Cookie, http: bool, now: u64) {
        // A plain http page must not replace or shadow a cookie of the secure site.
        if !cookie.secure
            && self.cookies.iter().any(|old| {
                old.secure
                    && old.name == cookie.name
                    && old.partition == cookie.partition
                    && (domain_matches(&old.domain, &cookie.domain)
                        || domain_matches(&cookie.domain, &old.domain))
                    && path_matches(&cookie.path, &old.path)
                    && old.expires.is_none_or(|end| end > now)
            })
        {
            return;
        }
        if let Some(old) = self.cookies.iter().find(|old| is_same(old, &cookie)) {
            if old.http_only && !http {
                return;
            }
            cookie.created = old.created;
        }
        self.insert(cookie, now);
    }

    fn insert(&mut self, cookie: Cookie, now: u64) {
        self.changes += 1;
        self.cookies.retain(|old| !is_same(old, &cookie));
        if cookie.expires.is_some_and(|end| end <= now) {
            return;
        }
        let domain = cookie.domain.clone();
        self.cookies.push(cookie);
        // One site must not push out the cookies of all others.
        let family = registrable(&domain).unwrap_or(&domain);
        let here = |cookie: &Cookie| domain_matches(&cookie.domain, family);
        if self.cookies.iter().filter(|cookie| here(cookie)).count() > MAX_PER_DOMAIN {
            self.drop_expired(now);
            while self.cookies.iter().filter(|cookie| here(cookie)).count() > MAX_PER_DOMAIN {
                self.drop_oldest(here);
            }
        }
        if self.cookies.len() > MAX_COOKIES {
            self.drop_expired(now);
            while self.cookies.len() > MAX_COOKIES {
                self.drop_oldest(|_| true);
            }
        }
    }

    fn drop_oldest(&mut self, which: impl Fn(&Cookie) -> bool) {
        // The newest cookie is last. It stays, or nothing new could ever be stored.
        let last = self.cookies.len().saturating_sub(1);
        let oldest = self.cookies[..last]
            .iter()
            .enumerate()
            .filter(|(_, cookie)| which(cookie))
            .min_by_key(|(_, cookie)| (cookie.secure, cookie.last_used))
            .map_or(last, |(at, _)| at);
        self.cookies.remove(oldest);
    }

    fn drop_expired(&mut self, now: u64) {
        self.retain(|cookie| cookie.expires.is_none_or(|end| end > now));
    }

    fn retain(&mut self, keep: impl Fn(&Cookie) -> bool) {
        let before = self.cookies.len();
        self.cookies.retain(keep);
        self.changes += u64::from(self.cookies.len() != before);
    }
}

fn is_same(a: &Cookie, b: &Cookie) -> bool {
    a.name == b.name
        && a.domain == b.domain
        && a.host_only == b.host_only
        && a.path == b.path
        && a.partition == b.partition
}

/// Both must be names, not IP addresses.
fn domain_matches(host: &str, domain: &str) -> bool {
    host.strip_suffix(domain)
        .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}

fn path_matches(path: &str, cookie: &str) -> bool {
    path.strip_prefix(cookie)
        .is_some_and(|rest| rest.is_empty() || cookie.ends_with('/') || rest.starts_with('/'))
}

fn has_bad_bytes(text: &str) -> bool {
    text.chars()
        .any(|c| (c < ' ' && c != '\t') || c == '\x7f' || c > '\u{ff}')
}

fn is_clean(cookie: &Cookie) -> bool {
    let texts = [&cookie.name, &cookie.value, &cookie.path, &cookie.domain];
    !texts
        .iter()
        .any(|text| has_bad_bytes(text) || text.contains(';'))
        && cookie.name.len() + cookie.value.len() <= 2 * MAX_SIZE
        && !cookie.domain.is_empty()
        && cookie.path.starts_with('/')
}

fn parse(context: &Context, line: &str, now: u64) -> Option<Cookie> {
    if has_bad_bytes(line) {
        return None;
    }
    let mut parts = line.split(';');
    let pair = parts.next()?;
    let (name, value) = pair.split_once('=').unwrap_or(("", pair));
    let (name, value) = (name.trim(), value.trim());
    // Counted in bytes on the wire, where every char is one byte.
    let size = name.chars().count() + value.chars().count();
    if size == 0 || size > MAX_SIZE {
        return None;
    }

    let mut domain = None;
    let mut path = None;
    let mut expires = None;
    let mut max_age = None;
    let (mut secure, mut http_only) = (false, false);
    let mut same_site = SameSite::Lax;
    for part in parts {
        let (key, value) = part.split_once('=').unwrap_or((part, ""));
        let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
        if value.len() > MAX_ATTRIBUTE {
            continue;
        }
        match key.as_str() {
            "domain" => domain = Some(value.strip_prefix('.').unwrap_or(value)),
            "path" => path = Some(value).filter(|path| path.starts_with('/')),
            "expires" => expires = date::parse(value).or(expires),
            "max-age" => max_age = seconds(value).or(max_age),
            "secure" => secure = true,
            "httponly" => http_only = true,
            "samesite" => {
                same_site = match value.to_ascii_lowercase().as_str() {
                    "none" => SameSite::None,
                    "strict" => SameSite::Strict,
                    _ => SameSite::Lax,
                }
            }
            _ => {}
        }
    }

    let host = context.url.host_str()?;
    let (domain, host_only) = match domain.filter(|domain| !domain.is_empty()) {
        None => (host.to_owned(), true),
        Some(domain) => {
            // Brings international names into the form that addresses use.
            let domain = Host::parse(domain).ok()?.to_string();
            if domain == host {
                // Only the host itself may use a public suffix like `github.io`.
                let shared = matches!(context.url.host(), Some(Host::Domain(_)))
                    && registrable(host).is_some();
                (domain, !shared)
            } else {
                let is_name = matches!(context.url.host(), Some(Host::Domain(_)));
                if !is_name || !domain_matches(host, &domain) || registrable(&domain).is_none() {
                    return None;
                }
                (domain, false)
            }
        }
    };

    let https = context.url.scheme() == "https";
    let foreign = context.cross_site && !context.navigation;
    if (secure && !https)
        || (http_only && !context.http)
        || (same_site == SameSite::None && !secure)
        || (same_site != SameSite::None && foreign)
    {
        return None;
    }
    // The name promises how the cookie was set. A cookie without a name could fake it.
    let label = if name.is_empty() { value } else { name }.to_ascii_lowercase();
    let is_secure = label.starts_with("__secure-");
    let is_host = label.starts_with("__host-");
    if (is_secure || is_host)
        && (name.is_empty() || !secure || (is_host && (!host_only || path != Some("/"))))
    {
        return None;
    }

    let end = max_age.map(|age| now.saturating_add(age)).or(expires);
    Some(Cookie {
        name: name.into(),
        value: value.into(),
        domain,
        host_only,
        path: path.map_or_else(|| default_path(context.url.path()), Into::into),
        secure,
        http_only,
        same_site,
        // An end in the past deletes the cookie.
        expires: end.map(|end| end.min(now + MAX_AGE)),
        created: now,
        last_used: now,
        partition: context.partition.as_ref().map(|site| site.as_str().into()),
    })
}

/// Reads `Max-Age`. Negative numbers mean "already over".
fn seconds(text: &str) -> Option<u64> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if digits.len() < text.len() {
        return Some(0);
    }
    Some(digits.parse().unwrap_or(u64::MAX))
}

fn default_path(path: &str) -> String {
    match path.rfind('/') {
        None | Some(0) => "/".into(),
        Some(end) => path[..end].into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    fn page(text: &str) -> Request {
        Request::page(url(text))
    }

    fn set(jar: &CookieJar, request: &Request, line: &str) {
        jar.store(&Context::of(request, false, None), line, NOW);
    }

    fn sent(jar: &CookieJar, request: &Request) -> String {
        jar.header(&Context::of(request, false, None), NOW)
            .unwrap_or_default()
    }

    /// Sets one cookie on a page and loads another page.
    fn trip(from: &str, line: &str, to: &str) -> bool {
        let jar = CookieJar::default();
        set(&jar, &page(from), line);
        !sent(&jar, &page(to)).is_empty()
    }

    #[test]
    fn matches_domains() {
        let home = "https://a.example.co.uk/";
        assert!(trip(home, "a=b", home));
        assert!(!trip(home, "a=b", "https://x.a.example.co.uk/"));
        for domain in ["example.co.uk", ".Example.co.uk", "a.example.co.uk"] {
            let line = format!("a=b; Domain={domain}");
            assert!(trip(home, &line, "https://x.a.example.co.uk/"), "{domain}");
        }
        assert!(!trip(
            home,
            "a=b; Domain=example.co.uk",
            "https://badexample.co.uk/"
        ));
        for domain in ["co.uk", "uk", "b.example.co.uk", "ample.co.uk", "other.com"] {
            assert!(
                !trip(home, &format!("a=b; Domain={domain}"), home),
                "{domain}"
            );
        }
        // A public suffix may set cookies for itself only.
        let shared = "https://github.io/";
        assert!(trip(shared, "a=b; Domain=github.io", shared));
        assert!(!trip(
            shared,
            "a=b; Domain=github.io",
            "https://me.github.io/"
        ));
        assert!(trip(
            "http://127.0.0.1/",
            "a=b; Domain=127.0.0.1",
            "http://127.0.0.1:81/"
        ));
        assert!(!trip(
            "http://127.0.0.1/",
            "a=b; Domain=0.0.1",
            "http://127.0.0.1/"
        ));
    }

    #[test]
    fn matches_paths_and_schemes() {
        let check = |line, to| trip("https://a.test/one/two?x", line, to);
        assert!(check("a=b", "https://a.test/one/x"));
        assert!(check("a=b", "https://a.test/one"));
        assert!(!check("a=b", "https://a.test/onetwo"));
        assert!(!check("a=b", "https://a.test/"));
        assert!(check("a=b; path=/", "https://a.test/"));
        assert!(check("a=b; path=/", "http://a.test/"));
        assert!(!check("a=b; path=/; secure", "http://a.test/"));
        assert!(!trip("http://a.test/", "a=b; secure", "https://a.test/"));
    }

    #[test]
    fn respects_ages() {
        let home = "https://a.test/";
        let check = |line| trip(home, line, home);
        assert!(check("a=b; Max-Age=1"));
        assert!(!check("a=b; Max-Age=0"));
        assert!(!check(
            "a=b; Max-Age=-5; Expires=Thu, 01 Jan 2099 00:00:00 GMT"
        ));
        assert!(check(
            "a=b; Max-Age=5; Expires=Thu, 01 Jan 1970 00:00:00 GMT"
        ));
        assert!(!check("a=b; Expires=Thu, 01 Jan 1970 00:00:00 GMT"));
        assert!(check("a=b; Expires=nonsense"));
        let jar = CookieJar::default();
        set(&jar, &page(home), "a=1; Max-Age=99999999999999999999999");
        assert_eq!(jar.state().cookies[0].expires, Some(NOW + MAX_AGE));
        set(&jar, &page(home), "a=; Max-Age=0");
        assert!(jar.export().is_empty());
    }

    #[test]
    fn checks_prefixes_and_bytes() {
        let home = "https://a.test/";
        let check = |line: &str| trip(home, line, home);
        assert!(check("__Secure-a=b; Secure"));
        assert!(!check("__Secure-a=b"));
        assert!(check("__Host-a=b; Secure; Path=/"));
        assert!(!check("__Host-a=b; Secure"));
        assert!(!check("__host-a=b; Secure; Path=/; Domain=a.test"));
        assert!(!check("=__Host-a=b; Secure; Path=/"));
        assert!(!check("a=b\r\nX: y"));
        assert!(!check("a=b\0"));
        assert!(!check("; Path=/"));
        assert!(check(&format!("a={}", "x".repeat(4095))));
        assert!(!check(&format!("a={}", "x".repeat(4096))));
    }

    #[test]
    fn separates_sites() {
        let jar = CookieJar::default();
        set(&jar, &page("https://a.test/"), "strict=1; SameSite=Strict");
        set(&jar, &page("https://a.test/"), "lax=1");
        set(
            &jar,
            &page("https://a.test/"),
            "none=1; SameSite=None; Secure",
        );
        set(&jar, &page("https://a.test/"), "bad=1; SameSite=None");
        let home = url("https://a.test/");
        let other = url("https://b.test/");
        // Typed addresses and links of the same site get everything.
        assert_eq!(
            sent(&jar, &page("https://a.test/")),
            "strict=1; lax=1; none=1"
        );
        let mut link = Request::link(home.clone(), &home);
        assert_eq!(sent(&jar, &link), "strict=1; lax=1; none=1");
        link.initiator = Some(other.clone());
        assert_eq!(sent(&jar, &link), "lax=1; none=1");
        // A forged form.
        link.method = "POST".into();
        assert_eq!(sent(&jar, &link), "none=1");
        // Third parties do not see the cookies of their own site.
        let image = Request::resource(Kind::Image, home.clone(), &other);
        assert_eq!(sent(&jar, &image), "");
        // A frame of another site inside a page of this site.
        let mut image = Request::resource(Kind::Image, home.clone(), &home);
        assert_eq!(sent(&jar, &image), "strict=1; lax=1; none=1");
        image.initiator = Some(other);
        assert_eq!(sent(&jar, &image), "none=1");
    }

    #[test]
    fn partitions_third_parties() {
        let jar = CookieJar::default();
        let ad = |top| Request::resource(Kind::Image, url("https://ad.test/"), &url(top));
        let one = ad("https://a.test/");
        set(&jar, &one, "id=1; SameSite=None; Secure");
        set(&jar, &one, "lax=1");
        assert_eq!(sent(&jar, &one), "id=1");
        assert_eq!(sent(&jar, &ad("https://b.test/")), "");
        assert_eq!(sent(&jar, &page("https://ad.test/")), "");
        jar.set_policy(CookiePolicy::BlockThirdParty);
        assert_eq!(sent(&jar, &one), "");
        jar.set_policy(CookiePolicy::PartitionThirdParty);
        jar.clear_site(&url("https://www.a.test/"));
        assert_eq!(sent(&jar, &one), "");
    }

    #[test]
    fn protects_secure_and_hidden_cookies() {
        let jar = CookieJar::default();
        let (secure, plain) = (url("https://a.test/"), url("http://a.test/"));
        set(
            &jar,
            &page("https://a.test/"),
            "a=1; Secure; HttpOnly; Path=/",
        );
        set(&jar, &page("http://a.test/"), "a=2; Path=/");
        jar.write_script(&secure, &secure, "a=3; Secure; Path=/");
        jar.write_script(&secure, &secure, "b=4; HttpOnly");
        assert_eq!(sent(&jar, &page("https://a.test/")), "a=1");
        assert_eq!(jar.read_script(&secure, &secure), "");
        jar.write_script(&secure, &secure, "c=ışık");
        assert_eq!(jar.read_script(&secure, &secure), "c=ışık");
        assert_eq!(jar.read_script(&plain, &plain), "c=ışık");
    }

    #[test]
    fn stays_small() {
        let jar = CookieJar::default();
        set(&jar, &page("https://keep.test/"), "a=b");
        for i in 0..200 {
            set(
                &jar,
                &page(&format!("https://h{i}.a.test/")),
                &format!("n{i}=x"),
            );
        }
        assert_eq!(jar.state().cookies.len(), MAX_PER_DOMAIN + 1);
        assert_eq!(sent(&jar, &page("https://keep.test/")), "a=b");
        assert_eq!(sent(&jar, &page("https://h199.a.test/")), "n199=x");
        assert_eq!(sent(&jar, &page("https://h0.a.test/")), "");
        for i in 0..MAX_COOKIES + 5 {
            set(&jar, &page(&format!("https://s{i}.test/")), "a=b");
        }
        assert_eq!(jar.state().cookies.len(), MAX_COOKIES);
    }

    #[test]
    fn moves_through_a_store() {
        let jar = CookieJar::default();
        let home = url("https://a.test/");
        jar.write_script(&home, &home, "a=b; Max-Age=1000");
        let copy = CookieJar::default();
        let mut damaged = jar.export().remove(0);
        damaged.value = "x\r\nHost: b".into();
        copy.import(jar.export().into_iter().chain([damaged]));
        assert_eq!(copy.export(), jar.export());
        assert_eq!(copy.changes(), 1);
        copy.clear();
        assert!(copy.export().is_empty());
    }
}
