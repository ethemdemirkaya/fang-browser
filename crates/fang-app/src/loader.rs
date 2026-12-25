//! Connects the network client with the shields.

use crate::network::SystemProxy;
use crate::page;
use crate::storage::{Storage, TabArea, domain};
use fang_net::{
    CacheMode, Cancel, Certificate, Client, Config, Cookie, CookiePolicy, Error, Guard, Kind,
    Network, Partial, ProxyProblem, Receiver, Request, Response, SameSite, SecureHost, Site, Url,
    Verdict,
};
use fang_sandbox::web::{Change, Pairs};
use fang_shields::{Cookies, Decision, Log, Shields, SiteRules};
use fang_store::Time;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;
use std::{fs, io};

/// Large files need a while on a slow line.
const UPLOAD_TIME: Duration = Duration::from_secs(10 * 60);

/// Files of visited sites on disk, in bytes.
const CACHE: usize = 256 << 20;

const MAX_ICON: u64 = 1 << 20;
const MAX_PHRASES: u64 = 64 << 10;
/// Hosts without https on the way to one page.
const MAX_RETRIES: usize = 5;

/// Shared by all tabs.
static SHARED: LazyLock<Loader> = LazyLock::new(|| {
    let start = std::mem::take(&mut *START.lock().unwrap_or_else(PoisonError::into_inner));
    Loader::start(start)
});

/// Has to be filled before the first use of the shared loader.
static START: Mutex<Start> = Mutex::new(Start {
    folder: None,
    private: false,
    storage: false,
    cookies: Vec::new(),
    secure_hosts: Vec::new(),
});

#[derive(Default)]
pub struct Start {
    /// The folder of the profile. Without it, nothing is read from the disk or written to it.
    pub folder: Option<PathBuf>,
    /// Only the filter rules are used from the folder, and nothing about sites goes there.
    pub private: bool,
    /// What scripts of sites keep stays in the folder.
    pub storage: bool,
    pub cookies: Vec<fang_store::Cookie>,
    pub secure_hosts: Vec<fang_store::SecureHost>,
}

impl Start {
    pub fn set(self) {
        *START.lock().unwrap_or_else(PoisonError::into_inner) = self;
    }
}

pub struct Loader {
    client: Client,
    shields: Arc<Shields>,
    /// The folder of the profile, for the filter rules.
    folder: Option<PathBuf>,
    storage: Storage,
}

/// A page to load.
pub struct Visit<'a> {
    pub url: &'a Url,
    /// The page with the link, if there was one.
    pub from: Option<&'a Url>,
    /// What a form sends, with its type.
    pub post: Option<(&'a str, Vec<u8>)>,
    pub cache: CacheMode,
    pub cancel: &'a Cancel,
    /// Notes what is blocked.
    pub log: &'a Log,
}

/// A file to save.
pub struct Fetch<'a> {
    pub url: &'a Url,
    /// The page with the link.
    pub source: Option<&'a Url>,
    /// It is shown on that page, so it may be in the cache.
    pub picture: bool,
    /// Only the rest from this byte on, if the file still has this validator.
    pub range: Option<(u64, &'a str)>,
    pub cancel: &'a Cancel,
    /// Belongs to this file alone.
    pub log: &'a Log,
}

/// Remembers whether an answer has started.
struct Noted<'a> {
    receiver: &'a mut dyn Receiver,
    answered: bool,
}

impl Receiver for Noted<'_> {
    fn takes(&mut self, answer: Partial) -> bool {
        self.answered = true;
        self.receiver.takes(answer)
    }

    fn piece(&mut self, piece: &[u8]) -> io::Result<()> {
        self.receiver.piece(piece)
    }

    fn show(&mut self, answer: Partial) {
        self.answered = true;
        self.receiver.show(answer);
    }
}

struct ShieldGuard(Arc<Shields>);

impl Guard for ShieldGuard {
    fn check(&self, request: &Request) -> Verdict {
        let kind = match request.kind {
            Kind::Document => fang_shields::Kind::Document,
            Kind::Frame => fang_shields::Kind::Frame,
            Kind::Style => fang_shields::Kind::Style,
            Kind::Script => fang_shields::Kind::Script,
            Kind::Image => fang_shields::Kind::Image,
            Kind::Font => fang_shields::Kind::Font,
            Kind::Media => fang_shields::Kind::Media,
            Kind::Fetch => fang_shields::Kind::Fetch,
            Kind::Other => fang_shields::Kind::Other,
        };
        let decision = self.0.decide(&fang_shields::Request {
            url: &request.url,
            top: request.top.as_ref().unwrap_or(&request.url),
            source: request.initiator.as_ref(),
            kind,
            method: &request.method,
            log: self.0.log(request.page).as_deref(),
        });
        match decision {
            Decision::Allow => Verdict::Allow,
            Decision::Block => Verdict::Block,
            Decision::Replace(url) => Verdict::Replace(url),
            Decision::Guess(url) => Verdict::Try(url),
            Decision::Insecure => Verdict::Insecure,
        }
    }

    fn cookies(&self, request: &Request) -> Option<CookiePolicy> {
        let top = match request.kind {
            Kind::Document => &request.url,
            _ => request.top.as_ref().unwrap_or(&request.url),
        };
        Some(match self.0.rules_on(top).cookies {
            Cookies::Allow => CookiePolicy::PartitionThirdParty,
            Cookies::BlockThirdParty => CookiePolicy::BlockThirdParty,
            Cookies::BlockAll => CookiePolicy::BlockAll,
        })
    }

    fn cookies_refused(&self, request: &Request) {
        if let Some(log) = self.0.log(request.page) {
            self.0.cookies_refused(&log, &request.url);
        }
    }
}

impl Loader {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::with(Config::default())
    }

    /// Everything is as it was at the end of the last time.
    fn start(start: Start) -> Self {
        let mut config = Config {
            // Until the settings of the person are known.
            network: crate::network::Choices::default().network(&SystemProxy::read()),
            ..Config::default()
        };
        // A private window keeps the small cache in memory that is the default.
        if let Some(folder) = start.folder.as_ref().filter(|_| !start.private) {
            config.cache = CACHE;
            config.cache_dir = Some(folder.join("cache"));
        }
        let loader = Loader {
            storage: Storage::new(start.folder.clone().filter(|_| start.storage)),
            folder: start.folder,
            ..Loader::with(config)
        };
        if let Some(data) = loader.rules().and_then(|file| fs::read(file).ok()) {
            // Rules of another version are refused and made again.
            let _ = loader.shields.restore(data);
        }
        let hosts = start.secure_hosts.into_iter().filter_map(secure_host);
        loader.client.hsts().import(hosts);
        let cookies = start.cookies.into_iter().filter_map(from_saved);
        loader.client.cookies().import(cookies);
        loader
    }

    fn with(config: Config) -> Self {
        let shields = Arc::new(Shields::default());
        let client = Client::new(Config {
            guard: Some(Arc::new(ShieldGuard(shields.clone()))),
            // For everything that does not ask the guard.
            cookies: CookiePolicy::BlockThirdParty,
            ..config
        });
        Self {
            client,
            shields,
            folder: None,
            storage: Storage::default(),
        }
    }

    pub fn shared() -> &'static Self {
        &SHARED
    }

    pub fn shields(&self) -> &Shields {
        &self.shields
    }

    /// Takes over the rules of sites from the settings of all sites in the profile.
    pub fn restore_sites(&self, sites: &[(String, String, String)]) {
        let sites = sites.iter().filter(|(_, name, _)| name == "shields");
        self.shields
            .restore_sites(sites.map(|(site, _, value)| (site.clone(), SiteRules::parse(value))));
    }

    pub fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    /// Where the filter rules are kept.
    fn rules(&self) -> Option<PathBuf> {
        Some(self.folder()?.join("filters.dat"))
    }

    pub fn has_rules(&self) -> bool {
        self.shields.has_rules()
    }

    /// Uses new filter rules, with `keep` also after the next start. Returns `false` if they are
    /// damaged.
    pub fn use_rules(&self, rules: Vec<u8>, keep: bool) -> bool {
        if let Some(file) = self.rules().filter(|_| keep) {
            // Without the file, the next start makes the rules again.
            let _ = replace_file(&file, &rules);
        }
        self.shields.restore(rules).is_ok()
    }

    /// Sends a request that belongs to no page.
    pub fn send(&self, request: &Request) -> Result<Response, Error> {
        self.client.send(request)
    }

    /// Changes who is asked for addresses, and the proxy.
    pub fn set_network(&self, network: Network) {
        self.client.set_network(network);
    }

    /// Sends a request of a script. It has the page and the rules in it.
    pub fn ask(&self, request: &Request, to: &mut dyn Receiver) -> Result<Response, Error> {
        self.client.send_to(request, to)
    }

    pub fn close_idle(&self) {
        self.client.close_idle();
    }

    /// Ads and trackers that were blocked since the start.
    pub fn blocked(&self) -> u64 {
        self.shields.blocked()
    }

    /// Loads a page. `receiver` sees it while it arrives, and must be quick.
    pub fn page(&self, visit: Visit, receiver: &mut dyn Receiver) -> Result<Response, Error> {
        let Visit {
            url,
            from,
            post,
            cache,
            cancel,
            log,
        } = visit;
        let mut request = match from {
            Some(from) => Request::link(url.clone(), from),
            None => Request::page(url.clone()),
        };
        request.cache = cache;
        request.cancel = cancel.clone();
        if let Some((kind, body)) = post {
            request.method = "POST".into();
            request.headers.push(("Content-Type".into(), kind.into()));
            request.timeout = request.timeout.max(UPLOAD_TIME);
            request.body = body;
        }
        request.page = log.id();
        self.send_noted(request, log, receiver)
    }

    /// Loads a file to save it. The shields treat it like a page that is opened.
    pub fn download(&self, fetch: &Fetch, receiver: &mut dyn Receiver) -> Result<Response, Error> {
        let mut request = match fetch.source {
            Some(page) if fetch.picture && page.scheme() == fetch.url.scheme() => {
                Request::resource(Kind::Image, fetch.url.clone(), page)
            }
            Some(page) => Request::link(fetch.url.clone(), page),
            None => Request::page(fetch.url.clone()),
        };
        request.cancel = fetch.cancel.clone();
        request.page = fetch.log.id();
        request.plain = true;
        if let Some((start, validator)) = fetch.range {
            request.cache = CacheMode::Off;
            let range = ("Range".into(), format!("bytes={start}-"));
            request.headers.push(range);
            request.headers.push(("If-Range".into(), validator.into()));
        }
        self.send_noted(request, fetch.log, receiver)
    }

    fn send_noted(
        &self,
        request: Request,
        log: &Log,
        receiver: &mut dyn Receiver,
    ) -> Result<Response, Error> {
        self.with_retries(request, log, |request| {
            let mut noted = Noted {
                receiver: &mut *receiver,
                answered: false,
            };
            let result = self.client.send_to(request, &mut noted);
            (result, noted.answered)
        })
    }

    /// Calls `send` until the page has come over https, or over http where that is allowed.
    /// `send` also tells whether a part of the page has arrived already.
    fn with_retries(
        &self,
        mut request: Request,
        log: &Log,
        mut send: impl FnMut(&Request) -> (Result<Response, Error>, bool),
    ) -> Result<Response, Error> {
        for _ in 0..MAX_RETRIES {
            self.shields.restart_page(log);
            let (result, answered) = send(&request);
            // The shields tried https first, but some old servers only speak http.
            let Some(plain) = log.trying().filter(|_| !answered) else {
                return result;
            };
            let sends = request.method != "GET";
            // The first server already has the form. It must not get it again, but the answer
            // to which it leads can be asked for alone.
            let only_answer = sends && log.redirected();
            let sent = sends && !log.is_safe();
            let failed = result
                .as_ref()
                .is_err_and(|error| allows_http(error, sent) && !(only_answer && sent));
            if !failed {
                return result;
            }
            if !self.shields.upgrade_failed(log) {
                return Err(Error::Insecure);
            }
            if only_answer {
                request.method = "GET".into();
                request.headers.clear();
                request.body = Vec::new();
                request.url = plain;
            }
        }
        Err(Error::Insecure)
    }

    /// Loads something that the page `top` needs.
    pub fn resource(
        &self,
        kind: Kind,
        url: Url,
        (top, page): (&Url, &Log),
        cancel: &Cancel,
        cache: CacheMode,
    ) -> Result<Response, Error> {
        self.client.send(&Request {
            page: page.id(),
            // Another site only learns that somebody wants its font.
            credentials: kind != Kind::Font || url.origin() == top.origin(),
            cache,
            cancel: cancel.clone(),
            ..Request::resource(kind, url, top)
        })
    }

    /// Loads a module for the page `top`. Other origins get no cookies, and have to allow it.
    pub fn module(
        &self,
        url: Url,
        (top, page): (&Url, &Log),
        cancel: &Cancel,
        cache: CacheMode,
    ) -> Result<Response, Error> {
        self.client.send(&Request {
            page: page.id(),
            credentials: url.origin() == top.origin(),
            cache,
            cancel: cancel.clone(),
            ..Request::resource(Kind::Script, url, top)
        })
    }

    /// `document.cookie` of a page. Cookies that only the server may see are never in it.
    pub fn script_cookies(&self, page: &Url) -> String {
        if self.shields.rules_on(page).cookies == Cookies::BlockAll {
            return String::new();
        }
        self.client.cookies().read_script(page, page)
    }

    /// A script of a page wrote this into `document.cookie`.
    pub fn set_script_cookie(&self, page: &Url, text: &str) {
        if self.shields.rules_on(page).cookies != Cookies::BlockAll {
            self.client.cookies().write_script(page, page, text);
        }
    }

    /// From now on, what is deleted here is also deleted in this tab.
    pub fn watch(&self, tab: &Arc<TabArea>) {
        self.storage.watch(tab);
    }

    /// Everything that the origin of a page keeps, for always if there is no tab. `None` if it
    /// may keep nothing. `answer` is called before other pages can change it.
    pub fn read_area<T>(
        &self,
        page: &Url,
        tab: Option<&TabArea>,
        answer: impl FnOnce(Option<Pairs>) -> T,
    ) -> T {
        if self.shields.rules_on(page).cookies == Cookies::BlockAll {
            return answer(None);
        }
        self.storage.read(page, tab, |pairs| answer(Some(pairs)))
    }

    /// Changes it. `then` is called if other pages have to know.
    pub fn change_area(
        &self,
        page: &Url,
        tab: Option<&TabArea>,
        changes: Vec<Change>,
        then: impl FnOnce(Vec<Change>),
    ) {
        if self.shields.rules_on(page).cookies != Cookies::BlockAll {
            self.storage.change(page, tab, changes, then);
        }
    }

    /// Loads the icon of the page `top`. If another site has it, that one learns no more than
    /// from any other picture on the page, and gets no cookies.
    pub fn icon(
        &self,
        url: Url,
        (top, page): (&Url, &Log),
        cancel: &Cancel,
        cache: CacheMode,
    ) -> Result<Response, Error> {
        self.client.send(&Request {
            page: page.id(),
            credentials: Site::of(&url) == Site::of(top),
            cache,
            max_body: Some(MAX_ICON),
            cancel: cancel.clone(),
            ..Request::resource(Kind::Image, url, top)
        })
    }

    /// Asks a search engine for suggestions. It learns the text in the address, but gets no
    /// cookies, and nothing of it is kept on the disk.
    pub fn phrases(&self, url: Url, cancel: &Cancel) -> Option<Vec<u8>> {
        let response = self.client.send(&Request {
            kind: Kind::Fetch,
            credentials: false,
            cache: CacheMode::Off,
            max_body: Some(MAX_PHRASES),
            timeout: Duration::from_secs(5),
            cancel: cancel.clone(),
            ..Request::page(url)
        });
        let response = response.ok().filter(|response| response.status == 200)?;
        Some(response.body)
    }

    /// Opens the connection for a page that will probably be opened next. `from` is the page
    /// with the link. Nothing is sent to the site yet.
    pub fn preconnect(&self, url: &Url, from: Option<&Url>) {
        // Tests use made-up sites, and only talk to this computer.
        if cfg!(test) && url.host_str() != Some("127.0.0.1") {
            return;
        }
        self.client.preconnect(&match from {
            Some(from) => Request::link(url.clone(), from),
            None => Request::page(url.clone()),
        });
    }

    /// A style sheet that hides the empty places of blocked ads.
    pub fn hiding_css<'a>(
        &self,
        page: &Url,
        classes: impl IntoIterator<Item = &'a str>,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> String {
        let found = self.shields.cosmetics(page);
        let named = self.shields.hide_by_name(&found, classes, ids);
        fang_shields::hiding_css(found.hide.iter().chain(&named))
    }

    pub fn certificate(&self, url: &Url) -> Option<Certificate> {
        self.client.certificate(url)
    }

    /// How many cookies [`Self::forget_cookies`] would delete.
    pub fn count_cookies(&self, url: &Url) -> usize {
        self.client.cookies().count_site(url)
    }

    /// Whether scripts keep something on the pages of a site.
    pub fn has_storage(&self, url: &Url) -> bool {
        self.storage.has(domain(url))
    }

    /// Deletes the cookies of a site and what its scripts keep, also that of others on its
    /// pages.
    pub fn forget_cookies(&self, url: &Url) {
        self.client.cookies().clear_site(url);
        self.forget_storage(domain(url));
    }

    fn forget_storage(&self, site: &str) {
        self.storage.forget_site(site);
        page::storage_cleared(self, Some(site));
    }

    /// Deletes everything that sites have stored here which are not open any more, if the
    /// person wants that. `open` and `closed` are registrable domains, and `closed` are those
    /// that may have files here but no cookies.
    pub fn forget_closed(&self, open: &BTreeSet<String>, closed: &BTreeSet<String>) {
        let mut sites = self.client.cookies().domains();
        sites.extend(closed.iter().cloned());
        sites.extend(self.storage.sites());
        let own = self.shields.sites().into_iter();
        sites.extend(own.map(|(site, _)| site));
        for site in sites.difference(open) {
            if self.shields.forgets_site(site)
                && let Ok(url) = Url::parse(&format!("https://{site}/"))
            {
                self.client.clear_site(&url);
                self.forget_storage(site);
            }
        }
    }

    /// Writes the cookies that outlive the session, and the hosts that only want secure
    /// connections.
    pub fn save(&self, store: &mut fang_store::Store) -> fang_store::Result<()> {
        if store.is_private() {
            // They are in memory already.
            return Ok(());
        }
        store.save_cookies(self.cookies())?;
        let hosts = self.client.hsts().export().into_iter();
        store.save_secure_hosts(hosts.filter_map(stored_host).collect())
    }

    /// The cookies that outlive the session.
    pub fn cookies(&self) -> Vec<fang_store::Cookie> {
        let all = self.client.cookies().export().into_iter();
        all.filter_map(to_saved).collect()
    }

    /// Forgets cookies and what scripts keep since this time, and all files.
    pub fn forget(&self, since: Time) {
        let jar = self.client.cookies();
        let mut old = jar.export();
        old.retain(|cookie| (cookie.created as Time) < since / 1000);
        jar.clear();
        jar.import(old);
        let hsts = self.client.hsts();
        let mut hosts = hsts.export();
        hosts.retain(|host| (host.created as Time) < since / 1000);
        hsts.clear();
        hsts.import(hosts);
        self.storage.forget(since);
        page::storage_cleared(self, None);
        self.shields.forget_http();
        self.client.clear_cache();
    }
}

/// Whether a failed attempt over https can be repeated over http. `sends`: it was a form, which
/// must not arrive twice, so nothing of it may have been sent.
fn allows_http(error: &Error, sends: bool) -> bool {
    match error {
        Error::Connect(_) | Error::Certificate(_) | Error::Tls(_) => true,
        // The proxy works, but could not reach the server over https.
        Error::Proxy(ProxyProblem::Refused(_)) => true,
        Error::Timeout | Error::Io(_) | Error::TooManyRedirects => !sends,
        _ => false,
    }
}

fn secure_host(host: fang_store::SecureHost) -> Option<SecureHost> {
    Some(SecureHost {
        host: host.host,
        subdomains: host.subdomains,
        expires: host.expires.try_into().ok()?,
        created: host.created.try_into().ok()?,
    })
}

fn stored_host(host: SecureHost) -> Option<fang_store::SecureHost> {
    Some(fang_store::SecureHost {
        host: host.host,
        subdomains: host.subdomains,
        expires: host.expires.try_into().ok()?,
        created: host.created.try_into().ok()?,
    })
}

/// `None` for a cookie that ends with the session.
fn to_saved(cookie: Cookie) -> Option<fang_store::Cookie> {
    Some(fang_store::Cookie {
        expires: cookie.expires?.try_into().ok()?,
        created: cookie.created.try_into().ok()?,
        name: cookie.name,
        value: cookie.value,
        domain: cookie.domain,
        host_only: cookie.host_only,
        path: cookie.path,
        secure: cookie.secure,
        http_only: cookie.http_only,
        same_site: match cookie.same_site {
            SameSite::None => fang_store::SameSite::None,
            SameSite::Lax => fang_store::SameSite::Lax,
            SameSite::Strict => fang_store::SameSite::Strict,
        },
        partition: cookie.partition,
    })
}

fn from_saved(cookie: fang_store::Cookie) -> Option<Cookie> {
    let created = cookie.created.try_into().ok()?;
    Some(Cookie {
        expires: Some(cookie.expires.try_into().ok()?),
        created,
        last_used: created,
        name: cookie.name,
        value: cookie.value,
        domain: cookie.domain,
        host_only: cookie.host_only,
        path: cookie.path,
        secure: cookie.secure,
        http_only: cookie.http_only,
        same_site: match cookie.same_site {
            fang_store::SameSite::None => SameSite::None,
            fang_store::SameSite::Lax => SameSite::Lax,
            fang_store::SameSite::Strict => SameSite::Strict,
        },
        partition: cookie.partition,
    })
}

/// A crash in the middle leaves the old file.
pub fn replace_file(file: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let new = file.with_extension("new");
    fs::write(&new, data)?;
    fs::rename(new, file)
}

/// Keeps every answer in memory and is not interested in its parts.
#[cfg(test)]
struct Nobody;

#[cfg(test)]
impl Receiver for Nobody {
    fn takes(&mut self, _: Partial) -> bool {
        false
    }

    fn piece(&mut self, _: &[u8]) -> io::Result<()> {
        Ok(())
    }

    fn show(&mut self, _: Partial) {}
}

#[cfg(test)]
impl Loader {
    pub fn with_rules(rules: &str) -> Self {
        let loader = Self::new();
        loader.shields.load([rules.to_owned()]).unwrap();
        loader
    }

    pub fn in_folder(folder: &Path) -> Self {
        Self {
            folder: Some(folder.to_owned()),
            ..Self::new()
        }
    }

    pub fn add_cookie(&self, name: &str) {
        self.add_cookie_for("a.test", name);
    }

    pub fn add_cookie_for(&self, domain: &str, name: &str) {
        let now = fang_store::now() as u64 / 1000;
        self.client.cookies().import([Cookie {
            name: name.into(),
            value: "1".into(),
            domain: domain.into(),
            host_only: false,
            path: "/".into(),
            secure: true,
            http_only: true,
            same_site: SameSite::Strict,
            expires: Some(now + 1000),
            created: now,
            last_used: now,
            partition: None,
        }]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(name: &str, created: u64, expires: Option<u64>) -> Cookie {
        Cookie {
            name: name.into(),
            value: "1".into(),
            domain: "a.test".into(),
            host_only: false,
            path: "/x".into(),
            secure: true,
            http_only: true,
            same_site: SameSite::Strict,
            expires,
            created,
            last_used: created,
            partition: Some("https://b.test".into()),
        }
    }

    #[test]
    fn saves_only_lasting_cookies() {
        let far = Some(10_000_000_000);
        let loader = Loader::new();
        let all = [cookie("a", 10, far), cookie("session", 10, None)];
        loader.client.cookies().import(all);
        let saved = loader.cookies();
        assert_eq!(saved.len(), 1);
        let back: Vec<_> = saved.into_iter().filter_map(from_saved).collect();
        assert_eq!(back, [cookie("a", 10, far)]);
    }

    #[test]
    fn forgets_new_cookies() {
        let loader = Loader::new();
        let all = [cookie("old", 10, None), cookie("new", 20, None)];
        loader.client.cookies().import(all);
        loader.forget(20_500);
        assert_eq!(loader.client.cookies().export(), [cookie("old", 10, None)]);
    }

    #[test]
    fn a_private_window_takes_only_the_rules_from_the_folder() {
        use crate::test::{TempDir, serve_all, traces};
        let since = std::time::SystemTime::now() - Duration::from_secs(2);
        let dir = TempDir::new();
        let blocks = |loader: &Loader| {
            let url = Url::parse("https://ad.test/x").unwrap();
            let top = Url::parse("https://a.test/").unwrap();
            let request = Request::resource(Kind::Image, url, &top);
            ShieldGuard(loader.shields.clone()).check(&request) == Verdict::Block
        };
        let rules = |text: &str| fang_shields::compile([text.to_owned()]).unwrap();
        Loader::in_folder(dir.path()).use_rules(rules("||ad.test^"), true);
        let start = |private| {
            Loader::start(Start {
                folder: Some(dir.path().to_owned()),
                private,
                ..Start::default()
            })
        };
        let hits = Arc::new(Mutex::new(0));
        let count = hits.clone();
        let site = serve_all(move |_| {
            *count.lock().unwrap() += 1;
            let head = "200 OK\r\nContent-Type: text/plain\r\nSet-Cookie: kurabiye-84=deger-84; \
                        Max-Age=9999";
            (head.into(), "govde-84".into())
        });
        let loads = Arc::new(Mutex::new(0));
        let count = loads.clone();
        let files = crate::test::serve(move |_| {
            *count.lock().unwrap() += 1;
            "!<title>baslik-84</title>".into()
        });
        for private in [true, false] {
            let loader = start(private);
            assert!(blocks(&loader));
            open(&loader, &format!("{site}/adres-84")).unwrap();
            assert_eq!(loader.cookies().len(), 1);
            let page = Url::parse(&format!("{files}/dosya-84")).unwrap();
            for _ in 0..2 {
                let log = loader.shields.start_page();
                let visit = Visit {
                    url: &page,
                    from: None,
                    post: None,
                    cache: CacheMode::Default,
                    cancel: &Cancel::default(),
                    log: &log,
                };
                loader.page(visit, &mut Nobody).unwrap();
            }
            // The other window writes the file to its cache, this one keeps it in memory.
            let found = traces(&[dir.path()], since, &["-84"]);
            assert_eq!(found.is_empty(), private, "{found:?}");
        }
        assert_eq!(*hits.lock().unwrap(), 2);
        assert_eq!(*loads.lock().unwrap(), 2, "each has its own files");
        // Without `keep`, a private window has rules of its own.
        let loader = start(true);
        assert!(loader.use_rules(rules("||other.test^"), false));
        assert!(!blocks(&loader) && blocks(&start(true)));
    }

    fn open(loader: &Loader, address: &str) -> Result<Response, Error> {
        let (url, log) = (Url::parse(address).unwrap(), loader.shields.start_page());
        let cancel = Cancel::default();
        let visit = Visit {
            url: &url,
            from: None,
            post: None,
            cache: CacheMode::Off,
            cancel: &cancel,
            log: &log,
        };
        loader.page(visit, &mut Nobody)
    }

    /// Names that never exist, so nothing but this computer is asked.
    #[test]
    fn tells_why_a_page_does_not_come() {
        let loader = Loader::new();
        let result = open(&loader, "http://nobody.invalid/");
        assert!(matches!(result, Err(Error::Dns(_))), "{result:?}");
        let mut settings = loader.shields.settings();
        settings.https = fang_shields::Https::Strict;
        loader.shields.set_settings(settings);
        let result = open(&loader, "http://240.0.0.1/");
        assert!(matches!(result, Err(Error::Insecure)), "{result:?}");
    }

    #[test]
    fn counts_and_blocks_for_a_page() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let paths = seen.clone();
        let site = crate::test::serve(move |path| {
            paths.lock().unwrap().push(path.to_owned());
            "text".into()
        });
        let loader = Loader::with_rules("/banner/*$image\n||fonts.test^$font\n");
        let top = Url::parse(&site).unwrap();
        let (log, other) = (loader.shields.start_page(), loader.shields.start_page());
        let load = |path: &str| {
            let url = top.join(path).unwrap();
            let cancel = Cancel::default();
            loader.resource(Kind::Image, url, (&top, &log), &cancel, CacheMode::Off)
        };
        let mut settings = loader.shields.settings();
        settings.blocking = fang_shields::Blocking::Aggressive;
        loader.shields.set_settings(settings);
        assert!(load("/banner/1").is_err());
        assert!(load("/banner/1").is_err());
        assert!(load("/picture").is_ok());
        let font = |url: &str| {
            let (url, cancel) = (Url::parse(url).unwrap(), Cancel::default());
            loader.resource(Kind::Font, url, (&top, &log), &cancel, CacheMode::Off)
        };
        let blocked = font("https://fonts.test/a.woff2");
        assert!(matches!(blocked, Err(Error::Blocked)), "{blocked:?}");
        assert_eq!((log.count(), other.count()), (3, 0));
        let off = SiteRules {
            off: true,
            ..SiteRules::default()
        };
        loader.shields.set_site_rules("127.0.0.1", off);
        assert!(load("/banner/1").is_ok());
        assert_eq!(*seen.lock().unwrap(), ["/picture", "/banner/1"]);
    }

    /// Sends a form as the client would, but to nobody. Every item of `plan` is one request
    /// after the other: a redirect to an address with a method, or the last result. Gives what
    /// was asked, and the result.
    fn send_form(
        loader: &Loader,
        log: &Log,
        plan: Vec<Result<(&'static str, &'static str), Error>>,
    ) -> (Vec<String>, Result<Response, Error>) {
        let guard = ShieldGuard(loader.shields.clone());
        let mut asked = Vec::new();
        let mut plan = plan.into_iter();
        let mut request = Request::page(Url::parse("http://old.test/buy").unwrap());
        request.method = "POST".into();
        request.body = b"n=1".to_vec();
        request.page = log.id();
        let result = loader.with_retries(request, log, |request| {
            let mut request = request.clone();
            loop {
                match guard.check(&request) {
                    Verdict::Allow => {}
                    Verdict::Replace(url) | Verdict::Try(url) => request.url = url,
                    Verdict::Insecure => return (Err(Error::Insecure), false),
                    Verdict::Block => return (Err(Error::Blocked), false),
                }
                let body = request.body.len();
                asked.push(format!("{} {} {body}", request.method, request.url));
                match plan.next().expect("one request too many") {
                    Ok((_, "")) => {
                        let response = Response {
                            url: request.url,
                            method: request.method,
                            status: 200,
                            headers: Vec::new(),
                            body: Vec::new(),
                            shape: Default::default(),
                        };
                        return (Ok(response), true);
                    }
                    Ok((method, to)) => {
                        request.url = Url::parse(to).unwrap();
                        request.method = method.into();
                        if method == "GET" {
                            request.body.clear();
                        }
                    }
                    Err(error) => return (Err(error), false),
                }
            }
        });
        (asked, result)
    }

    const DONE: Result<(&str, &str), Error> = Ok(("GET", ""));

    #[test]
    fn a_form_is_never_sent_twice() {
        let secure = "POST https://old.test/buy 3";
        let plain = "POST http://old.test/buy 3";
        let refused = || Err(Error::Connect("refused".into()));
        // Nobody got it, so it may go over http.
        for error in [Error::Connect("refused".into()), Error::Tls("no".into())] {
            let loader = Loader::new();
            let log = loader.shields.start_page();
            let (asked, result) = send_form(&loader, &log, vec![Err(error), DONE]);
            assert_eq!(asked, [secure, plain]);
            assert!(result.is_ok());
        }
        // Somebody may have got it.
        for error in [Error::Timeout, Error::Io("broken".into())] {
            let loader = Loader::new();
            let log = loader.shields.start_page();
            let (asked, result) = send_form(&loader, &log, vec![Err(error.clone())]);
            assert_eq!(asked, [secure]);
            assert_eq!(result.unwrap_err(), error);
        }
        // The server has it and leads to an answer on an old server. Only that is asked again.
        let loader = Loader::new();
        let log = loader.shields.start_page();
        let plan = vec![Ok(("GET", "http://done.test/")), refused(), DONE];
        let (asked, result) = send_form(&loader, &log, plan);
        let answer = ["GET https://done.test/ 0", "GET http://done.test/ 0"];
        assert_eq!(asked, [secure, answer[0], answer[1]]);
        assert_eq!(result.unwrap().method, "GET");
        assert!(log.redirected());
        // The server has it and wants it to be sent elsewhere.
        let loader = Loader::new();
        let log = loader.shields.start_page();
        let plan = vec![Ok(("POST", "http://done.test/")), refused()];
        let (asked, result) = send_form(&loader, &log, plan);
        assert_eq!(asked, [secure, "POST https://done.test/ 3"]);
        assert!(matches!(result, Err(Error::Connect(_))));
    }

    #[test]
    fn a_strict_site_gets_no_form_over_http() {
        let loader = Loader::new();
        let mut settings = loader.shields.settings();
        settings.https = fang_shields::Https::Strict;
        loader.shields.set_settings(settings);
        let refused = || Err(Error::Connect("refused".into()));
        let log = loader.shields.start_page();
        let (asked, result) = send_form(&loader, &log, vec![refused()]);
        assert_eq!(asked, ["POST https://old.test/buy 3"]);
        assert_eq!(result.unwrap_err(), Error::Insecure);
        // The page can offer to send it, because nobody has it yet.
        let plain = log.trying().unwrap();
        assert_eq!(plain.as_str(), "http://old.test/buy");
        assert!(!log.redirected());
        loader.shields.accept_http(&plain);
        let log = loader.shields.start_page();
        let (asked, result) = send_form(&loader, &log, vec![DONE]);
        assert_eq!(asked, ["POST http://old.test/buy 3"]);
        assert!(result.is_ok());

        let log = loader.shields.start_page();
        let plan = vec![Ok(("GET", "http://done.test/")), refused()];
        let (_, result) = send_form(&loader, &log, plan);
        assert_eq!(result.unwrap_err(), Error::Insecure);
        assert!(log.redirected(), "this form must not be offered again");
    }
}
