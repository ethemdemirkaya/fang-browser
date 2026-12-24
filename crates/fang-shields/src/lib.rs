//! Looks at every request before it is made: blocks ads and trackers, and removes what
//! would tell a site more than it needs to know.
//!
//! This crate never uses the network. The program downloads the filter lists and gives
//! their text to [`Shields::update`].

mod clean;
mod lists;

pub use clean::{debounce, strip_tracking, trim_referrer, upgrade};
pub use lists::{LISTS, List, ListError, update_interval};

use adblock::engine::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request as AdRequest;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use url::Url;

/// Pages with a counter. The oldest are not worth the memory.
const MAX_COUNTERS: usize = 256;
const MAX_HTTP_HOSTS: usize = 1000;

/// What a request is for. The filter rules make a difference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The page in a tab.
    Document,
    Frame,
    Style,
    Script,
    Image,
    Font,
    Media,
    Fetch,
    WebSocket,
    Ping,
    Other,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::Frame => "subdocument",
            Self::Style => "stylesheet",
            Self::Script => "script",
            Self::Image => "image",
            Self::Font => "font",
            Self::Media => "media",
            Self::Fetch => "xmlhttprequest",
            Self::WebSocket => "websocket",
            Self::Ping => "ping",
            Self::Other => "other",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    pub url: &'a Url,
    /// The page in the address bar. Ignored for [`Kind::Document`].
    pub top: &'a Url,
    /// The document that asks, or nothing if a person typed the address.
    pub source: Option<&'a Url>,
    pub kind: Kind,
    pub method: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Block,
    /// Load this address instead. It was checked already.
    Replace(Url),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Blocking {
    Off,
    /// Leaves a site its own files, which breaks fewer pages.
    #[default]
    Standard,
    /// Also blocks files of the site itself.
    Aggressive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub blocking: Blocking,
    /// Try `https` first. If that fails, the program can ask the person or call
    /// [`Shields::allow_http`] and load the page again.
    pub upgrade_https: bool,
    /// Remove parameters like `utm_source` and `fbclid`.
    pub strip_tracking: bool,
    /// Skip redirect pages that only count clicks.
    pub debounce: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            blocking: Blocking::Standard,
            upgrade_https: true,
            strip_tracking: true,
            debounce: true,
        }
    }
}

/// The shields of one profile.
#[derive(Default)]
pub struct Shields {
    engine: RwLock<Option<Arc<Engine>>>,
    rules: RwLock<Rules>,
    counts: Mutex<Counts>,
}

#[derive(Default)]
struct Rules {
    settings: Settings,
    /// Sites where a person turned the shields off.
    off: BTreeSet<String>,
    /// Hosts that do not work with https.
    http: HashSet<String>,
}

#[derive(Default)]
struct Counts {
    total: u64,
    /// Blocked requests and the time of the last change, for every top-level site.
    sites: HashMap<String, (u32, u64)>,
    clock: u64,
}

impl Shields {
    pub fn new(settings: Settings) -> Self {
        let shields = Self::default();
        shields.set_settings(settings);
        shields
    }

    pub fn settings(&self) -> Settings {
        read(&self.rules).settings
    }

    pub fn set_settings(&self, settings: Settings) {
        write(&self.rules).settings = settings;
    }

    /// Turns the shields on or off for the site of `url`.
    pub fn set_enabled(&self, url: &Url, enabled: bool) {
        let site = site(url).to_owned();
        let mut rules = write(&self.rules);
        if enabled {
            rules.off.remove(&site);
        } else {
            rules.off.insert(site);
        }
    }

    pub fn is_enabled(&self, url: &Url) -> bool {
        !read(&self.rules).off.contains(site(url))
    }

    /// Sites without shields, for the settings store.
    pub fn disabled_sites(&self) -> Vec<String> {
        read(&self.rules).off.iter().cloned().collect()
    }

    pub fn restore_disabled_sites(&self, sites: impl IntoIterator<Item = String>) {
        write(&self.rules).off = sites.into_iter().collect();
    }

    /// Stops upgrading this host until the program ends.
    pub fn allow_http(&self, url: &Url) {
        let mut rules = write(&self.rules);
        if rules.http.len() < MAX_HTTP_HOSTS {
            rules.http.insert(url.host_str().unwrap_or("").into());
        }
    }

    /// The main question: what to do with this request?
    pub fn decide(&self, request: &Request) -> Decision {
        if !matches!(request.url.scheme(), "http" | "https" | "ws" | "wss") {
            return Decision::Allow;
        }
        let is_page = request.kind == Kind::Document;
        let top = if is_page { request.url } else { request.top };
        let rules = read(&self.rules);
        let settings = &rules.settings;
        if rules.off.contains(site(top)) {
            return Decision::Allow;
        }

        let mut url = request.url.clone();
        let safe = request.method.eq_ignore_ascii_case("GET");
        if safe && is_page && settings.debounce {
            url = debounce(&url).unwrap_or(url);
            if rules.off.contains(site(&url)) {
                return Decision::Replace(url);
            }
        }
        let from_outside = request.source.is_none_or(|from| site(from) != site(&url));
        if safe
            && from_outside
            && settings.strip_tracking
            && matches!(request.kind, Kind::Document | Kind::Frame)
        {
            url = strip_tracking(&url).unwrap_or(url);
        }
        let needs_https = is_page || top.scheme() == "https";
        if settings.upgrade_https
            && needs_https
            && !rules.http.contains(url.host_str().unwrap_or(""))
        {
            url = upgrade(&url).unwrap_or(url);
        }
        let blocking = settings.blocking;
        drop(rules);

        let top = if is_page { &url } else { request.top };
        match self.check_lists(request, &url, top, blocking) {
            Verdict::Block => {
                self.count(top);
                return Decision::Block;
            }
            Verdict::Allow(Some(shorter)) => url = shorter,
            Verdict::Allow(None) => {}
        }
        if url == *request.url {
            Decision::Allow
        } else {
            Decision::Replace(url)
        }
    }

    fn check_lists(&self, request: &Request, url: &Url, top: &Url, blocking: Blocking) -> Verdict {
        let Some(engine) = self.engine().filter(|_| blocking != Blocking::Off) else {
            return Verdict::Allow(None);
        };
        let source = request.source.unwrap_or(top);
        let foreign = site(source) != site(url);
        // A page is always its own site. Rules for whole pages are meant for them.
        if !foreign && blocking == Blocking::Standard && request.kind != Kind::Document {
            return Verdict::Allow(None);
        }
        let result = engine.check_network_request(&AdRequest::new_preparsed(
            url.as_str(),
            url.host_str().unwrap_or(""),
            source.host_str().unwrap_or(""),
            request.kind.name(),
            foreign,
            request.method,
        ));
        if result.should_block() {
            return Verdict::Block;
        }
        // Lists may remove parameters, but must not send people to other servers.
        let shorter = result.rewritten_url.and_then(|text| Url::parse(&text).ok());
        Verdict::Allow(shorter.filter(|new| new.origin() == url.origin()))
    }

    /// What to hide on a page.
    pub fn cosmetics(&self, page: &Url) -> Cosmetics {
        let rules = read(&self.rules);
        let on = rules.settings.blocking != Blocking::Off && !rules.off.contains(site(page));
        drop(rules);
        let Some(engine) = self.engine().filter(|_| on) else {
            return Cosmetics::default();
        };
        let found = engine.url_cosmetic_resources(page.as_str());
        let mut hide: Vec<_> = found.hide_selectors.into_iter().collect();
        hide.retain(|selector| is_plain_selector(selector));
        hide.sort_unstable();
        Cosmetics {
            hide,
            generic: !found.generichide,
            exceptions: found.exceptions,
        }
    }

    /// Selectors for classes and ids that really appear on the page. The lists have many
    /// thousand such rules, so only the matching ones are given out.
    pub fn hide_by_name<'a>(
        &self,
        cosmetics: &Cosmetics,
        classes: impl IntoIterator<Item = &'a str>,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> Vec<String> {
        let Some(engine) = self.engine().filter(|_| cosmetics.generic) else {
            return Vec::new();
        };
        let mut hide = engine.hidden_class_id_selectors(classes, ids, &cosmetics.exceptions);
        hide.retain(|selector| is_plain_selector(selector));
        hide
    }

    /// Requests blocked since the program started.
    pub fn blocked(&self) -> u64 {
        self.counts().total
    }

    /// Requests blocked on the site of `top` since [`Shields::start_page`].
    pub fn blocked_on(&self, top: &Url) -> u32 {
        self.counts().sites.get(site(top)).map_or(0, |(n, _)| *n)
    }

    /// Sets the counter of the site back, when its page is loaded again.
    pub fn start_page(&self, top: &Url) {
        self.counts().sites.remove(site(top));
    }

    fn count(&self, top: &Url) {
        let mut counts = self.counts();
        counts.total += 1;
        counts.clock += 1;
        let now = counts.clock;
        if counts.sites.len() >= MAX_COUNTERS && !counts.sites.contains_key(site(top)) {
            let oldest = counts.sites.iter().min_by_key(|(_, (_, time))| *time);
            if let Some(oldest) = oldest.map(|(site, _)| site.clone()) {
                counts.sites.remove(&oldest);
            }
        }
        let entry = counts.sites.entry(site(top).to_owned()).or_default();
        *entry = (entry.0.saturating_add(1), now);
    }

    fn counts(&self) -> std::sync::MutexGuard<'_, Counts> {
        self.counts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Replaces all rules with these list texts. If one of them is not a filter list, for
    /// example an error page, the old rules stay.
    pub fn load(&self, texts: impl IntoIterator<Item = String>) -> Result<(), ListError> {
        let mut set = FilterSet::new(false);
        for text in texts {
            lists::check(&text)?;
            set.add_filter_list(text, ParseOptions::default());
        }
        let engine = Engine::new_with_filter_set(set);
        *write(&self.engine) = Some(Arc::new(engine));
        Ok(())
    }

    /// Gets every list with `download` and then uses them. Call this from a background
    /// thread. Nothing changes if one list fails.
    pub fn update<E: std::fmt::Display>(
        &self,
        lists: &[List],
        mut download: impl FnMut(&List) -> Result<String, E>,
    ) -> Result<(), ListError> {
        let mut texts = Vec::with_capacity(lists.len());
        for list in lists {
            let failed = |why: String| ListError::Download(list.name.into(), why);
            let text = download(list).map_err(|error| failed(error.to_string()))?;
            lists::check_download(&text).map_err(|error| failed(error.to_string()))?;
            texts.push(text);
        }
        self.load(texts)
    }

    /// The rules in the form of the engine. Loading them back is fast and needs much less
    /// memory than reading the lists. Other versions of Fang may refuse the data.
    pub fn save(&self) -> Option<Vec<u8>> {
        self.engine().map(|engine| engine.serialize())
    }

    pub fn restore(&self, data: &[u8]) -> Result<(), ListError> {
        let mut engine = Engine::default();
        engine
            .deserialize(data)
            .map_err(|_| ListError::DamagedData)?;
        *write(&self.engine) = Some(Arc::new(engine));
        Ok(())
    }

    fn engine(&self) -> Option<Arc<Engine>> {
        read(&self.engine).clone()
    }
}

enum Verdict {
    Block,
    /// Perhaps with a shorter address.
    Allow(Option<Url>),
}

/// Elements to hide on one page.
#[derive(Clone, Debug, Default)]
pub struct Cosmetics {
    /// Selectors for this site.
    pub hide: Vec<String>,
    /// Whether rules for all sites apply too, see [`Shields::hide_by_name`].
    pub generic: bool,
    exceptions: HashSet<String>,
}

/// Makes a style sheet. Every selector gets its own rule, because one selector that the
/// engine does not know would make a whole list useless.
pub fn hiding_css<'a>(selectors: impl IntoIterator<Item = &'a String>) -> String {
    selectors
        .into_iter()
        .map(|selector| format!("{selector} {{ display: none !important; }}\n"))
        .collect()
}

/// Lists come from other people. A selector must not smuggle in more CSS.
fn is_plain_selector(selector: &str) -> bool {
    !selector.contains(['{', '}', '<', '\0']) && !selector.contains("/*")
}

/// The registrable domain, or the host if there is none.
fn site(url: &Url) -> &str {
    let host = url.host_str().unwrap_or("");
    match url.host() {
        Some(url::Host::Domain(name)) => psl::domain_str(name).unwrap_or(name),
        _ => host,
    }
}

fn read<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(PoisonError::into_inner)
}

fn write<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
