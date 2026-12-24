//! An HTTP cache in memory or on disk with a strict size limit.
//!
//! Every top-level site has its own part. Otherwise a page could measure what a person
//! visited before by how fast a file loads.

use crate::date;
use crate::disk::Disk;
use crate::http::{self, Headers, Parts};
use crate::request::Request;
use crate::site::Site;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// One file may use this part of the cache.
const SHARE: usize = 4;
/// A guess for the bookkeeping of one entry.
const OVERHEAD: usize = 256;
/// Without a rule from the server, trust a file for at most this long.
const MAX_GUESS: u64 = 24 * 60 * 60;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CacheMode {
    #[default]
    Default,
    /// Ask the server, and keep the answer. For the reload button.
    Reload,
    /// Neither read nor write.
    Off,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Key {
    pub top: Site,
    pub url: String,
    /// Answers for a request with cookies can be personal.
    pub credentials: bool,
}

#[derive(Debug)]
pub(crate) struct Entry {
    pub key: Key,
    /// The request headers that the answer depends on, with the values they had.
    pub vary: Vec<(String, Option<String>)>,
    pub headers: Headers,
    pub body: Box<[u8]>,
    pub fresh_until: u64,
}

impl Entry {
    pub fn parts(&self) -> Parts {
        Parts {
            status: 200,
            headers: self.headers.clone(),
            body: self.body.to_vec(),
        }
    }

    pub fn is_fresh(&self, now: u64) -> bool {
        now < self.fresh_until
    }

    /// Headers that ask the server whether this is still current.
    pub fn conditions(&self) -> Headers {
        let mut conditions = Headers::new();
        for (from, to) in [
            ("etag", "If-None-Match"),
            ("last-modified", "If-Modified-Since"),
        ] {
            if let Some(value) = http::header(&self.headers, from) {
                conditions.push((to.into(), value.into()));
            }
        }
        conditions
    }

    fn size(&self) -> usize {
        let headers = self.headers.iter();
        let headers: usize = headers.map(|(a, b)| a.len() + b.len() + 48).sum();
        self.body.len() + headers + self.key.url.len() + OVERHEAD
    }
}

pub(crate) struct Cache {
    limit: usize,
    state: Mutex<State>,
    /// Used instead of `state` if there is one.
    disk: Option<Disk>,
}

#[derive(Default)]
struct State {
    /// Least recently used first.
    entries: Vec<Arc<Entry>>,
    size: usize,
}

impl Cache {
    pub fn new(limit: usize, dir: Option<PathBuf>) -> Self {
        Self {
            limit,
            state: Mutex::default(),
            disk: dir.map(|dir| Disk::new(dir, limit as u64)),
        }
    }

    /// `headers` are the ones that would be sent.
    pub fn find(&self, request: &Request, headers: &Headers) -> Option<Arc<Entry>> {
        if request.cache != CacheMode::Default || !is_plain_get(request) {
            return None;
        }
        let key = key(request);
        let entry = match &self.disk {
            Some(disk) => Arc::new(disk.get(&key)?),
            None => self.state().find(&key)?,
        };
        let same = entry
            .vary
            .iter()
            .all(|(name, value)| http::header(headers, name) == value.as_deref());
        (same && entry.body.len() as u64 <= request.limit()).then_some(entry)
    }

    /// Looks at every answer from the network, and keeps it if that is allowed.
    pub fn store(&self, request: &Request, sent: &Headers, parts: &Parts, now: u64) {
        if request.cache == CacheMode::Off {
            return;
        }
        if !request.is_safe() {
            // The server was changed, so what we know about this address is old.
            if parts.status < 400 {
                self.forget(request);
            }
            return;
        }
        // Not worth a copy, or never useful again.
        if !is_plain_get(request) || parts.status != 200 {
            return;
        }
        let key = key(request);
        let vary = vary(&parts.headers, sent);
        let fresh_until = fresh_until(&parts.headers, now);
        let (Some(vary), Some(fresh_until)) = (vary, fresh_until) else {
            return self.remove(&key);
        };
        let known = |name| http::header(&parts.headers, name).is_some();
        if fresh_until <= now && !known("etag") && !known("last-modified") {
            return self.remove(&key);
        }
        if parts.body.len() > self.limit / SHARE {
            return self.remove(&key);
        }
        let entry = Entry {
            key,
            vary,
            headers: storable(&parts.headers),
            body: parts.body.as_slice().into(),
            fresh_until,
        };
        self.insert(entry);
    }

    /// The server answered 304: the old body is right, but the headers can be new.
    pub fn renew(&self, old: &Entry, headers: &Headers, now: u64) -> Parts {
        let mut parts = old.parts();
        let new = storable(headers);
        // Descriptions of the body belong to the stored body.
        let new = new.into_iter().filter(|(name, _)| {
            !name
                .get(..8)
                .is_some_and(|start| start.eq_ignore_ascii_case("content-"))
        });
        let new: Headers = new.collect();
        parts
            .headers
            .retain(|(name, _)| http::header(&new, name).is_none());
        parts.headers.extend(new);
        if let Some(fresh_until) = fresh_until(&parts.headers, now) {
            let entry = Entry {
                key: Key {
                    top: old.key.top.clone(),
                    url: old.key.url.clone(),
                    credentials: old.key.credentials,
                },
                vary: old.vary.clone(),
                headers: parts.headers.clone(),
                body: old.body.clone(),
                fresh_until,
            };
            self.insert(entry);
        } else {
            self.remove(&old.key);
        }
        parts
    }

    pub fn clear(&self) {
        *self.state() = State::default();
        if let Some(disk) = &self.disk {
            disk.clear();
        }
    }

    pub fn clear_site(&self, site: &Site) {
        self.state().retain(|entry| entry.key.top != *site);
        if let Some(disk) = &self.disk {
            disk.clear_site(site);
        }
    }

    pub fn size(&self) -> usize {
        match &self.disk {
            Some(disk) => disk.size() as usize,
            None => self.state().size,
        }
    }

    /// Replaces the old answer.
    fn insert(&self, entry: Entry) {
        if let Some(disk) = &self.disk {
            return disk.put(&entry);
        }
        let mut state = self.state();
        state.retain(|old| old.key != entry.key);
        state.insert(entry, self.limit);
    }

    fn remove(&self, key: &Key) {
        match &self.disk {
            Some(disk) => disk.remove(key),
            None => self.state().retain(|entry| entry.key != *key),
        }
    }

    /// Forgets the address of a request for the site that it belongs to.
    fn forget(&self, request: &Request) {
        for credentials in [false, true] {
            self.remove(&Key {
                credentials,
                ..key(request)
            });
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn insert(&mut self, entry: Entry, limit: usize) {
        let size = entry.size();
        if size > limit {
            return;
        }
        // Make room first, so the limit holds at every moment.
        while self.size + size > limit && !self.entries.is_empty() {
            self.size -= self.entries.remove(0).size();
        }
        self.size += size;
        self.entries.push(Arc::new(entry));
    }

    /// The entry is also marked as used.
    fn find(&mut self, key: &Key) -> Option<Arc<Entry>> {
        let at = self.entries.iter().position(|entry| entry.key == *key)?;
        let entry = self.entries.remove(at);
        self.entries.push(entry.clone());
        Some(entry)
    }

    fn retain(&mut self, keep: impl Fn(&Entry) -> bool) {
        self.entries.retain(|entry| keep(entry));
        self.size = self.entries.iter().map(|entry| entry.size()).sum();
    }
}

fn key(request: &Request) -> Key {
    Key {
        top: request.top_site(),
        url: address(&request.url),
        credentials: request.credentials,
    }
}

fn address(url: &url::Url) -> String {
    let text = url.as_str();
    text.split('#').next().unwrap_or(text).into()
}

/// Callers that send their own conditions or ranges handle the answer themselves.
fn is_plain_get(request: &Request) -> bool {
    request.method == "GET"
        && !request.headers.iter().any(|(name, _)| {
            let name = name.to_ascii_lowercase();
            name.starts_with("if-")
                || matches!(
                    name.as_str(),
                    "range" | "authorization" | "cache-control" | "pragma"
                )
        })
}

/// Nothing means that the answer cannot be reused safely.
fn vary(headers: &Headers, sent: &Headers) -> Option<Vec<(String, Option<String>)>> {
    http::words(headers, "vary")
        .map(|name| {
            let name = name.to_ascii_lowercase();
            // Cookies change all the time, and `*` can mean anything.
            if matches!(name.as_str(), "*" | "cookie" | "authorization") {
                return None;
            }
            let value = http::header(sent, &name).map(Into::into);
            Some((name, value))
        })
        .collect()
}

/// When the server must be asked again. Nothing means that it must not be stored.
fn fresh_until(headers: &Headers, now: u64) -> Option<u64> {
    let mut max_age: Option<u64> = None;
    let mut ask = false;
    let mut ruled = false;
    for word in http::words(headers, "cache-control") {
        ruled = true;
        let (name, value) = word.split_once('=').unwrap_or((word, ""));
        match name.trim().to_ascii_lowercase().as_str() {
            "no-store" => return None,
            "no-cache" => ask = true,
            "max-age" => {
                // Doubt means a shorter life.
                let age = value.trim().trim_matches('"').parse().unwrap_or(0);
                max_age = Some(max_age.map_or(age, |other| other.min(age)));
            }
            _ => {}
        }
    }
    if !ruled && http::words(headers, "pragma").any(|word| word.eq_ignore_ascii_case("no-cache")) {
        ask = true;
    }
    if ask {
        return Some(now);
    }
    let date = http::header(headers, "date").and_then(date::parse);
    let life = if let Some(age) = max_age {
        age
    } else if let Some(expires) = http::header(headers, "expires") {
        // Broken dates, often `0` or `-1`, mean that it is already old.
        let end = date::parse(expires).unwrap_or(0);
        end.saturating_sub(date.unwrap_or(now))
    } else {
        let modified = http::header(headers, "last-modified").and_then(date::parse);
        modified.map_or(0, |time| (now.saturating_sub(time) / 10).min(MAX_GUESS))
    };
    let age = http::header(headers, "age").and_then(|age| age.trim().parse().ok());
    Some(now.saturating_add(life.saturating_sub(age.unwrap_or(0))))
}

/// Without the headers that were only for the first answer.
fn storable(headers: &Headers) -> Headers {
    headers
        .iter()
        .filter(|(name, _)| {
            !matches!(
                name.to_ascii_lowercase().as_str(),
                "set-cookie" | "connection" | "keep-alive" | "transfer-encoding" | "age"
            )
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use url::Url;

    const NOW: u64 = 784_111_777; // Sun, 06 Nov 1994 08:49:37 GMT

    fn headers(text: &str) -> Headers {
        text.lines()
            .filter_map(|line| line.split_once(": "))
            .map(|(a, b)| (a.into(), b.into()))
            .collect()
    }

    fn page(url: &str) -> Request {
        Request::page(Url::parse(url).unwrap())
    }

    fn store(cache: &Cache, url: &str, text: &str, size: usize) {
        let parts = Parts {
            status: 200,
            headers: headers(text),
            body: vec![1; size],
        };
        cache.store(&page(url), &headers("Accept: x"), &parts, NOW);
    }

    #[test]
    fn computes_freshness() {
        let life = |text| fresh_until(&headers(text), NOW).map(|end| end - NOW);
        assert_eq!(life("Cache-Control: public, Max-Age=60"), Some(60));
        assert_eq!(life("Cache-Control: max-age=60\nAge: 50"), Some(10));
        assert_eq!(life("Cache-Control: max-age=60\nAge: 90"), Some(0));
        assert_eq!(life("Cache-Control: max-age=60, max-age=x"), Some(0));
        assert_eq!(
            life("Cache-Control: max-age=60\nCache-Control: no-cache"),
            Some(0)
        );
        assert_eq!(life("Cache-Control: max-age=60, NO-STORE"), None);
        assert_eq!(life("Expires: Sun, 06 Nov 1994 08:50:37 GMT"), Some(60));
        assert_eq!(life("Expires: 0"), Some(0));
        assert_eq!(
            life("Last-Modified: Sun, 06 Nov 1994 08:32:57 GMT"),
            Some(100)
        );
        assert_eq!(life(""), Some(0));
    }

    #[test]
    fn stores_only_what_can_be_reused() {
        let kept = |text| {
            let cache = Cache::new(1 << 20, None);
            store(&cache, "https://a.test/", text, 9);
            cache.size() > 0
        };
        assert!(kept("Cache-Control: max-age=9"));
        assert!(kept("Cache-Control: no-cache\nETag: x"));
        assert!(!kept("Cache-Control: no-cache"));
        assert!(!kept("Cache-Control: no-store\nETag: x"));
        assert!(!kept(""));
        assert!(!kept("Cache-Control: max-age=9\nVary: *"));
        assert!(!kept("Cache-Control: max-age=9\nVary: Accept, Cookie"));
    }

    #[test]
    fn compares_varying_headers() {
        let cache = Cache::new(1 << 20, None);
        let url = "https://a.test/";
        store(
            &cache,
            url,
            "Cache-Control: max-age=9\nVary: Accept, X-A",
            9,
        );
        let find = |text| cache.find(&page(url), &headers(text)).is_some();
        assert!(find("Accept: x"));
        assert!(!find("Accept: y"));
        assert!(!find("Accept: x\nX-A: 1"));
    }

    #[test]
    fn never_grows_over_the_limit() {
        let cache = Cache::new(100_000, None);
        let rule = "Cache-Control: max-age=9";
        store(&cache, "https://a.test/large", rule, 25_001);
        assert_eq!(cache.size(), 0);
        for i in 0..50 {
            store(&cache, &format!("https://a.test/{i}"), rule, 20_000);
            assert!(cache.size() <= 100_000);
            cache.find(&page("https://a.test/0"), &Headers::new());
        }
        let has = |path: &str| {
            let url = format!("https://a.test/{path}");
            cache.find(&page(&url), &Headers::new()).is_some()
        };
        // Used again and again, so it stayed.
        assert!(has("0") && has("49") && !has("30"));
        let mut post = page("https://a.test/49#x");
        post.method = "POST".into();
        let parts = Parts {
            status: 200,
            headers: Headers::new(),
            body: Vec::new(),
        };
        cache.store(&post, &Headers::new(), &parts, NOW);
        assert!(!has("49"));
        cache.clear();
        assert_eq!(cache.size(), 0);
    }
}
