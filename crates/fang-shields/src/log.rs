//! What was blocked on one page.

use crate::Kind;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Mutex, MutexGuard, PoisonError};
use url::Url;

/// A page can ask for ever more, but the list does not grow for ever.
const MAX_ENTRIES: usize = 200;
const MAX_ADDRESS: usize = 256;
const MAX_SITES: usize = 100;
/// More are not followed, see `MAX_REDIRECTS` of the network client.
const MAX_UPGRADES: usize = 25;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub kind: Kind,
    /// Shortened if it is very long.
    pub address: String,
    pub count: u32,
}

/// Belongs to one page, from the first request until the page is closed. Get it from
/// [`crate::Shields::start_page`].
#[derive(Debug, Default)]
pub struct Log {
    id: u64,
    content: Mutex<Content>,
}

#[derive(Debug, Default)]
struct Content {
    /// Only hosts are noted.
    private: bool,
    count: u32,
    entries: Vec<Entry>,
    /// Hosts that wanted to set cookies and could not.
    cookies: Vec<String>,
    /// Addresses that were asked for the page itself since the last start.
    asked: usize,
    redirected: bool,
    /// The last of them was asked without sending anything that could count twice.
    safe: bool,
    /// Pages that were tried with https since the last start, as numbers. Their addresses are
    /// not needed here, and could hold a password.
    upgrades: Vec<u64>,
    /// The http address of the page that was asked over https last.
    trying: Option<Url>,
}

impl Log {
    pub(crate) fn new(id: u64) -> Self {
        Self {
            id,
            content: Mutex::default(),
        }
    }

    fn content(&self) -> MutexGuard<'_, Content> {
        self.content.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The number that requests for this page carry.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// There is a password in the address of the page. Only hosts are noted from now on,
    /// because the files of a page often repeat its address in theirs.
    pub fn hide_addresses(&self) {
        self.content().private = true;
    }

    /// How many requests were blocked.
    pub fn count(&self) -> u32 {
        self.content().count
    }

    /// The blocked addresses in the order they came. Long lists are not complete.
    pub fn entries(&self) -> Vec<Entry> {
        self.content().entries.clone()
    }

    /// How many hosts wanted to set cookies and could not.
    pub fn cookies(&self) -> usize {
        self.content().cookies.len()
    }

    /// Grows with everything that [`Self::count`] and [`Self::cookies`] tell.
    pub fn changes(&self) -> usize {
        let content = self.content();
        content.count as usize + content.cookies.len()
    }

    /// The http address of the page that was asked over https without knowing if that works,
    /// or that was refused because it has no secure connection.
    pub fn trying(&self) -> Option<Url> {
        self.content().trying.clone()
    }

    /// Whether a server has sent the page to another address. So it has already got everything
    /// that belongs to the request.
    pub fn redirected(&self) -> bool {
        self.content().redirected
    }

    /// Whether the last request for the page can be repeated without harm. After a form, that
    /// is so when the server only leads to its answer.
    pub fn is_safe(&self) -> bool {
        self.content().safe
    }

    /// Adds what was blocked while something else was loaded for the page.
    pub fn add(&self, other: &Self) {
        for entry in other.entries() {
            if let Ok(url) = Url::parse(&entry.address) {
                (0..entry.count).for_each(|_| self.blocked(entry.kind, &url));
            }
        }
        for host in &other.content().cookies {
            self.cookies_refused(host);
        }
    }

    pub(crate) fn asked(&self, safe: bool) {
        let mut content = self.content();
        content.asked += 1;
        content.redirected |= content.asked > 1;
        content.safe = safe;
    }

    pub(crate) fn blocked(&self, kind: Kind, url: &Url) {
        let mut content = self.content();
        let has_password = url.password().is_some() || !url.username().is_empty();
        let url = shown(url, content.private || has_password);
        let mut address = url.as_str();
        if address.len() > MAX_ADDRESS {
            address = &address[..address.floor_char_boundary(MAX_ADDRESS)];
        }
        content.count = content.count.saturating_add(1);
        let mut entries = content.entries.iter_mut();
        let same = entries.find(|entry| entry.kind == kind && entry.address == address);
        if let Some(entry) = same {
            entry.count = entry.count.saturating_add(1);
        } else if content.entries.len() < MAX_ENTRIES {
            content.entries.push(Entry {
                kind,
                address: address.to_owned(),
                count: 1,
            });
        }
    }

    pub(crate) fn cookies_refused(&self, host: &str) {
        let mut content = self.content();
        if content.cookies.len() < MAX_SITES && !content.cookies.iter().any(|known| known == host) {
            content.cookies.push(host.to_owned());
        }
    }

    /// The page is asked again from the start.
    pub(crate) fn restart(&self) {
        let mut content = self.content();
        content.asked = 0;
        content.upgrades = Vec::new();
        content.trying = None;
    }

    /// Notes which page is asked next. `plain` is its http address if it is tried with https.
    /// Returns `false` if the same happened before: then the server sends the browser back to
    /// http again and again.
    pub(crate) fn follow(&self, plain: Option<&Url>) -> bool {
        let mut content = self.content();
        content.trying = plain.map(|url| shown(url, content.private));
        let Some(url) = plain else { return true };
        let mut hasher = DefaultHasher::new();
        url.as_str().hash(&mut hasher);
        let number = hasher.finish();
        if content.upgrades.contains(&number) {
            return false;
        }
        if content.upgrades.len() < MAX_UPGRADES {
            content.upgrades.push(number);
        }
        true
    }
}

/// The address, or only the start of it with the host.
fn shown(url: &Url, only_host: bool) -> Url {
    if only_host {
        url.join("/")
            .map(without_password)
            .unwrap_or_else(|_| url.clone())
    } else {
        url.clone()
    }
}

fn without_password(mut url: Url) -> Url {
    let _ = url.set_password(None);
    let _ = url.set_username("");
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_another_log() {
        let (page, file) = (Log::new(1), Log::new(2));
        let url = Url::parse("https://ads.test/x").unwrap();
        page.blocked(Kind::Image, &url);
        file.blocked(Kind::Image, &url);
        file.cookies_refused("ads.test");
        page.add(&file);
        assert_eq!((page.count(), page.cookies()), (2, 1));
        assert_eq!(page.entries()[0].count, 2);
    }

    #[test]
    fn stays_small() {
        let log = Log::new(1);
        let long = Url::parse(&format!("https://a.test/{}ü", "ı".repeat(500))).unwrap();
        log.blocked(Kind::Image, &long);
        log.blocked(Kind::Image, &long);
        log.blocked(Kind::Script, &long);
        let entries = log.entries();
        assert_eq!((entries.len(), entries[0].count), (2, 2));
        assert!(entries[0].address.len() <= MAX_ADDRESS);
        for i in 0..1000 {
            let url = Url::parse(&format!("https://a.test/{i}")).unwrap();
            log.blocked(Kind::Image, &url);
            log.cookies_refused(&format!("h{i}.test"));
            log.follow(Some(&url));
        }
        assert_eq!((log.count(), log.entries().len()), (1003, MAX_ENTRIES));
        assert_eq!(log.cookies(), MAX_SITES);
        assert_eq!(log.content().upgrades.len(), MAX_UPGRADES);
    }

    #[test]
    fn notes_no_passwords() {
        let log = Log::new(1);
        let url = |text: &str| Url::parse(text).unwrap();
        log.blocked(Kind::Image, &url("https://me:secret@a.test/x"));
        log.hide_addresses();
        log.blocked(Kind::Document, &url("http://a.test/in?p=secret"));
        log.blocked(Kind::Image, &url("https://ads.test/i?from=secret"));
        log.follow(Some(&url("http://a.test/in?p=secret")));
        assert_eq!(log.trying(), Some(url("http://a.test/")));
        // Different addresses are still told apart.
        assert!(log.follow(Some(&url("http://a.test/in?p=other"))));
        assert!(!log.follow(Some(&url("http://a.test/in?p=secret"))));
        let all = format!("{log:?}");
        assert!(!all.contains("secret") && !all.contains("other"), "{all}");
        assert_eq!(log.entries()[0].address, "https://a.test/");
        assert_eq!(log.count(), 3);
    }
}
