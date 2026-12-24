//! Looks at every request before it is made: blocks ads and trackers, and removes what
//! would tell a site more than it needs to know.
//!
//! This crate never uses the network. The program downloads the filter lists and gives
//! their text to [`Shields::update`].

mod clean;
mod lists;
mod log;
mod rules;

pub use clean::{debounce, is_local, strip_tracking, trim_referrer, upgrade};
pub use lists::{LISTS, List, ListError, check_download, is_rule, update_interval};
pub use log::{Entry, Log};
pub use rules::{Cookies, Https, Settings, SiteRules};

use adblock::engine::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request as AdRequest;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock, Weak};
use url::Url;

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
    /// The page that this is counted for. Without one, nothing is counted.
    pub log: Option<&'a Log>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Block,
    /// Load this address instead. It was checked already.
    Replace(Url),
    /// Load this address instead, but nobody knows if a server is there. If it does not work,
    /// call [`Shields::upgrade_failed`].
    Guess(Url),
    /// The page has no secure connection, and the person wants to be asked first.
    Insecure,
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

/// The shields of one profile.
#[derive(Default)]
pub struct Shields {
    engine: RwLock<Option<Arc<Engine>>>,
    rules: RwLock<Rules>,
    /// Blocked requests on all pages.
    total: AtomicU64,
    /// By number.
    logs: Mutex<HashMap<u64, Weak<Log>>>,
    next: AtomicU64,
}

#[derive(Default)]
struct Rules {
    settings: Settings,
    /// By registrable domain, like cookies, so that all subdomains are meant.
    sites: BTreeMap<String, SiteRules>,
    /// Hosts that do not work with https.
    http: HashSet<String>,
    /// Hosts that the person wants to visit without https.
    accepted: HashSet<String>,
}

impl Rules {
    fn on(&self, url: &Url) -> Settings {
        let own = self.sites.get(site(url));
        own.copied().unwrap_or_default().with(&self.settings)
    }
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

    /// The rules that count on the page `url`.
    pub fn rules_on(&self, url: &Url) -> Settings {
        read(&self.rules).on(url)
    }

    /// What the person chose for the site of `url`.
    pub fn site_rules(&self, url: &Url) -> SiteRules {
        let own = read(&self.rules).sites.get(site(url)).copied();
        own.unwrap_or_default()
    }

    /// Changes the rules of a site, which has to be a name from [`site`].
    pub fn set_site_rules(&self, site: &str, rules: SiteRules) {
        let mut all = write(&self.rules);
        if rules.is_empty() {
            all.sites.remove(site);
        } else {
            all.sites.insert(site.to_owned(), rules);
        }
    }

    /// All sites with their own rules, by name.
    pub fn sites(&self) -> Vec<(String, SiteRules)> {
        let rules = read(&self.rules);
        let sites = rules.sites.iter();
        sites.map(|(site, own)| (site.clone(), *own)).collect()
    }

    /// Replaces the rules of all sites with those from the profile.
    pub fn restore_sites(&self, sites: impl IntoIterator<Item = (String, SiteRules)>) {
        let mut sites: BTreeMap<_, _> = sites.into_iter().collect();
        sites.retain(|_, rules| !rules.is_empty());
        write(&self.rules).sites = sites;
    }

    /// Whether cookies and files of any site have to be deleted when it is closed.
    pub fn forgets(&self) -> bool {
        let rules = read(&self.rules);
        let mut sites = rules.sites.values();
        rules.settings.forget || sites.any(|own| own.forget == Some(true))
    }

    /// Whether this registrable domain has to be forgotten when it is closed.
    pub fn forgets_site(&self, site: &str) -> bool {
        let rules = read(&self.rules);
        let own = rules.sites.get(site).copied();
        own.unwrap_or_default().with(&rules.settings).forget
    }

    /// The page of this log could not be opened over https. Returns whether to load it again,
    /// which then uses http. In strict mode only the person can decide that, see
    /// [`Self::accept_http`].
    pub fn upgrade_failed(&self, log: &Log) -> bool {
        let Some(url) = log.trying() else {
            return false;
        };
        let mut rules = write(&self.rules);
        let host = host(&url);
        let new = rules.on(&url).https != Https::Strict
            && !rules.http.contains(host)
            && rules.http.len() < MAX_HTTP_HOSTS;
        if new {
            rules.http.insert(host.to_owned());
        }
        new
    }

    /// The person wants to visit this host without a secure connection, until the program
    /// ends.
    pub fn accept_http(&self, url: &Url) {
        let mut rules = write(&self.rules);
        if rules.accepted.len() < MAX_HTTP_HOSTS {
            rules.accepted.insert(host(url).into());
        }
    }

    /// Forgets which hosts were visited without a secure connection.
    pub fn forget_http(&self) {
        let mut rules = write(&self.rules);
        rules.http = HashSet::new();
        rules.accepted = HashSet::new();
    }

    /// The main question: what to do with this request?
    pub fn decide(&self, request: &Request) -> Decision {
        if !matches!(request.url.scheme(), "http" | "https" | "ws" | "wss") {
            return Decision::Allow;
        }
        let is_page = request.kind == Kind::Document;
        let top = if is_page { request.url } else { request.top };
        let rules = read(&self.rules);
        let mut on = rules.on(top);

        let mut url = request.url.clone();
        let safe = request.method.eq_ignore_ascii_case("GET");
        if let Some(log) = request.log.filter(|_| is_page) {
            log.asked(safe);
        }
        if safe
            && is_page
            && on.debounce
            && let Some(target) = debounce(&url)
        {
            on = rules.on(&target);
            url = target;
        }
        let from_outside = request.source.is_none_or(|from| site(from) != site(&url));
        if safe
            && from_outside
            && on.strip_tracking
            && matches!(request.kind, Kind::Document | Kind::Frame)
        {
            url = strip_tracking(&url).unwrap_or(url);
        }
        let (mut guess, mut tried) = (false, false);
        let is_plain = matches!(url.scheme(), "http" | "ws");
        if is_plain && on.https != Https::Off && (is_page || top.scheme() == "https") {
            let strict = is_page && on.https == Https::Strict && !is_local(&url);
            let plain =
                rules.accepted.contains(host(&url)) || (!strict && rules.http.contains(host(&url)));
            let secure = upgrade(&url).filter(|_| !plain);
            let looped = is_page
                && secure.is_some()
                && request.log.is_some_and(|log| !log.follow(Some(&url)));
            if strict && !plain && (looped || secure.is_none()) {
                if let Some(log) = request.log {
                    log.follow(Some(&url));
                }
                return Decision::Insecure;
            }
            if let Some(secure) = secure.filter(|_| !looped) {
                url = secure;
                tried = is_page;
                // A form gets all the time it needs, because it cannot be sent again after a
                // timeout.
                guess = is_page && safe;
            }
        }
        if is_page
            && !tried
            && let Some(log) = request.log
        {
            log.follow(None);
        }
        drop(rules);

        let block = || {
            if let Some(log) = request.log {
                self.total.fetch_add(1, Ordering::Relaxed);
                log.blocked(request.kind, &url);
            }
            Decision::Block
        };
        if on.no_scripts && request.kind == Kind::Script {
            return block();
        }
        let top = if is_page { &url } else { request.top };
        let shorter = match self.check_lists(request, &url, top, on.blocking) {
            Verdict::Block => return block(),
            Verdict::Allow(shorter) => shorter,
        };
        let url = shorter.unwrap_or(url);
        if guess {
            Decision::Guess(url)
        } else if url == *request.url {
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
        let on = self.rules_on(page).blocking != Blocking::Off;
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
        self.total.load(Ordering::Relaxed)
    }

    fn logs(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Weak<Log>>> {
        self.logs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts to count for a page that is being loaded. The counting ends when nobody has the
    /// log any more.
    pub fn start_page(&self) -> Arc<Log> {
        let log = Arc::new(Log::new(self.next.fetch_add(1, Ordering::Relaxed) + 1));
        let mut logs = self.logs();
        logs.retain(|_, log| log.strong_count() > 0);
        logs.insert(log.id(), Arc::downgrade(&log));
        log
    }

    /// The log with this number, if its page is still open.
    pub fn log(&self, id: u64) -> Option<Arc<Log>> {
        self.logs().get(&id)?.upgrade()
    }

    /// The page of this log is loaded again from its first address.
    pub fn restart_page(&self, log: &Log) {
        log.restart();
    }

    /// The host of `url` wanted to set cookies, but the rules did not allow it.
    pub fn cookies_refused(&self, log: &Log, url: &Url) {
        log.cookies_refused(host(url));
    }

    /// Replaces all rules with these list texts. If one of them is not a filter list, for
    /// example an error page, the old rules stay.
    pub fn load(&self, texts: impl IntoIterator<Item = String>) -> Result<(), ListError> {
        *write(&self.engine) = Some(Arc::new(engine(texts)?));
        Ok(())
    }

    /// Uses rules that [`compile`] made. That is fast and needs much less memory than reading
    /// the lists. Data of another version may be refused.
    pub fn restore(&self, mut data: Vec<u8>) -> Result<(), ListError> {
        // The data may come from a process that was taken over, or from a changed file. The
        // engine only checks its structure if it seems to be from another version.
        if let Some(version) = data.get_mut(DATA_VERSION) {
            version.fill(0);
        }
        let mut engine = Engine::default();
        engine
            .deserialize(&data)
            .map_err(|_| ListError::DamagedData)?;
        *write(&self.engine) = Some(Arc::new(engine));
        Ok(())
    }

    /// Whether there are rules for ads and trackers.
    pub fn has_rules(&self) -> bool {
        read(&self.engine).is_some()
    }

    fn engine(&self) -> Option<Arc<Engine>> {
        read(&self.engine).clone()
    }
}

/// Where the engine keeps the version of its crate in saved data.
const DATA_VERSION: std::ops::Range<usize> = 16..32;

/// Turns lists into the form of the engine. Needs much memory for a short time.
pub fn compile(texts: impl IntoIterator<Item = String>) -> Result<Vec<u8>, ListError> {
    Ok(engine(texts)?.serialize())
}

fn engine(texts: impl IntoIterator<Item = String>) -> Result<Engine, ListError> {
    let mut set = FilterSet::new(false);
    for text in texts {
        lists::check(&text)?;
        set.add_filter_list(text, ParseOptions::default());
    }
    Ok(Engine::new_with_filter_set(set))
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

/// The host without the dot that may end it, because `a.test.` is the same host.
fn host(url: &Url) -> &str {
    let host = url.host_str().unwrap_or("");
    host.strip_suffix('.').unwrap_or(host)
}

/// The registrable domain, or the host if there is none. Rules of sites are stored by it.
pub fn site(url: &Url) -> &str {
    match url.host() {
        Some(url::Host::Domain(_)) => psl::domain_str(host(url)).unwrap_or(host(url)),
        _ => host(url),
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
