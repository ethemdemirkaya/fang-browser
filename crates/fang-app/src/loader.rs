//! Connects the network client with the shields.

use fang_net::{
    CacheMode, Cancel, Certificate, Client, Config, Cookie, Error, Guard, Kind, Partial, Request,
    Response, SameSite, Site, Url, Verdict,
};
use fang_shields::{Decision, LISTS, Shields};
use fang_store::Time;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;
use std::{fs, io};

/// The authors of the lists ask people not to download them more often.
const LIST_AGE: Duration = Duration::from_secs(4 * 24 * 60 * 60);

/// Large files need a while on a slow line.
const UPLOAD_TIME: Duration = Duration::from_secs(10 * 60);

/// Files of visited sites on disk, in bytes.
const CACHE: usize = 256 << 20;

const MAX_ICON: u64 = 1 << 20;
const MAX_PHRASES: u64 = 64 << 10;

/// Shared by all tabs.
static SHARED: LazyLock<Loader> = LazyLock::new(|| {
    let start = std::mem::take(&mut *START.lock().unwrap_or_else(PoisonError::into_inner));
    let mut config = Config::default();
    if let Some(folder) = &start.folder {
        config.cache = CACHE;
        config.cache_dir = Some(folder.join("cache"));
    }
    let loader = Loader {
        rules: start.folder.map(|folder| folder.join("filters.dat")),
        ..Loader::with(config)
    };
    if let Some(data) = loader.rules.as_ref().and_then(|file| fs::read(file).ok()) {
        // Rules of another version are refused and downloaded again.
        let _ = loader.shields.restore(&data);
    }
    let cookies = start.cookies.into_iter().filter_map(from_saved);
    loader.client.cookies().import(cookies);
    loader
});

/// Has to be filled before the first use of the shared loader.
static START: Mutex<Start> = Mutex::new(Start {
    folder: None,
    cookies: Vec::new(),
});

#[derive(Default)]
pub struct Start {
    /// The folder of the profile. Without it, nothing is read from the disk or written to it.
    pub folder: Option<PathBuf>,
    pub cookies: Vec<fang_store::Cookie>,
}

impl Start {
    pub fn set(self) {
        *START.lock().unwrap_or_else(PoisonError::into_inner) = self;
    }
}

pub struct Loader {
    client: Client,
    shields: Arc<Shields>,
    /// Where the filter rules are kept.
    rules: Option<PathBuf>,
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
        });
        match decision {
            Decision::Allow => Verdict::Allow,
            Decision::Block => Verdict::Block,
            Decision::Replace(url) => Verdict::Replace(url),
        }
    }
}

impl Loader {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::with(Config::default())
    }

    fn with(config: Config) -> Self {
        let shields = Arc::new(Shields::default());
        let client = Client::new(Config {
            guard: Some(Arc::new(ShieldGuard(shields.clone()))),
            ..config
        });
        Self {
            client,
            shields,
            rules: None,
        }
    }

    pub fn shared() -> &'static Self {
        &SHARED
    }

    pub fn set_shields(&self, settings: fang_shields::Settings) {
        self.shields.set_settings(settings);
    }

    /// Ads and trackers that were blocked since the start.
    pub fn blocked(&self) -> u64 {
        self.shields.blocked()
    }

    /// Loads a page. `from` is the page with the link, if there was one, and `post` is what a
    /// form sends. `watch` sees the page while it arrives, and must be quick.
    pub fn page(
        &self,
        url: &Url,
        from: Option<&Url>,
        post: Option<(&str, Vec<u8>)>,
        cache: CacheMode,
        cancel: &Cancel,
        watch: &mut dyn FnMut(Partial),
    ) -> Result<Response, Error> {
        let mut request = match from {
            Some(from) => Request::link(url.clone(), from),
            None => Request::page(url.clone()),
        };
        request.cache = cache;
        request.cancel = cancel.clone();
        let sends = post.is_some();
        if let Some((kind, body)) = post {
            request.method = "POST".into();
            request.headers.push(("Content-Type".into(), kind.into()));
            request.timeout = request.timeout.max(UPLOAD_TIME);
            request.body = body;
        }
        self.shields.start_page(url);
        let result = self.client.send_watched(&request, watch);
        match result {
            // The shields tried https first, but some old servers only speak http.
            Err(error) if url.scheme() == "http" && allows_http(&error, sends) => {
                self.shields.allow_http(url);
                self.client.send_watched(&request, watch)
            }
            result => result,
        }
    }

    /// Loads something that the page `top` needs.
    pub fn resource(
        &self,
        kind: Kind,
        url: Url,
        top: &Url,
        cancel: &Cancel,
        cache: CacheMode,
    ) -> Result<Response, Error> {
        self.client.send(&Request {
            cache,
            cancel: cancel.clone(),
            ..Request::resource(kind, url, top)
        })
    }

    /// Loads the icon of the page `top`. If another site has it, that one learns no more than
    /// from any other picture on the page, and gets no cookies.
    pub fn icon(
        &self,
        url: Url,
        top: &Url,
        cancel: &Cancel,
        cache: CacheMode,
    ) -> Result<Response, Error> {
        self.client.send(&Request {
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

    /// Downloads the filter lists again if they are old. If that fails, the old ones stay
    /// and the next start tries again.
    pub fn update_lists(&self) {
        let saved = self.rules.as_ref().and_then(|file| {
            let changed = fs::metadata(file).ok()?.modified().ok()?;
            changed.elapsed().ok()
        });
        let fresh = saved.is_some_and(|age| age < LIST_AGE);
        if fresh && self.shields.save().is_some() {
            return;
        }
        let turkish = sys_locale::get_locale().is_some_and(|locale| locale.starts_with("tr"));
        let lists: Vec<_> = LISTS
            .iter()
            .filter(|list| list.default || (turkish && list.name == "AdGuard Turkish"))
            .copied()
            .collect();
        let updated = self.shields.update(&lists, |list| {
            let url = Url::parse(list.url).map_err(|error| error.to_string())?;
            let request = Request {
                credentials: false,
                cache: CacheMode::Off,
                ..Request::page(url)
            };
            let response = self
                .client
                .send(&request)
                .map_err(|error| error.to_string())?;
            if response.status != 200 {
                return Err(format!("status {}", response.status));
            }
            String::from_utf8(response.body).map_err(|error| error.to_string())
        });
        if updated.is_ok()
            && let Some(file) = &self.rules
            && let Some(data) = self.shields.save()
        {
            let _ = replace_file(file, &data);
        }
        self.client.close_idle();
    }

    pub fn certificate(&self, url: &Url) -> Option<Certificate> {
        self.client.certificate(url)
    }

    /// How many cookies [`Self::forget_cookies`] would delete.
    pub fn count_cookies(&self, url: &Url) -> usize {
        self.client.cookies().count_site(url)
    }

    /// Deletes the cookies of a site, and those of others on its pages.
    pub fn forget_cookies(&self, url: &Url) {
        self.client.cookies().clear_site(url);
    }

    /// The cookies that outlive the session.
    pub fn cookies(&self) -> Vec<fang_store::Cookie> {
        let all = self.client.cookies().export().into_iter();
        all.filter_map(to_saved).collect()
    }

    /// Forgets cookies that were created since this time, and all files.
    pub fn forget(&self, since: Time) {
        let jar = self.client.cookies();
        let mut old = jar.export();
        old.retain(|cookie| (cookie.created as Time) < since / 1000);
        jar.clear();
        jar.import(old);
        self.client.clear_cache();
    }
}

/// Whether a failed attempt over https can be repeated over http. `sends`: it was a form, which
/// must not arrive twice, so nothing of it may have been sent.
fn allows_http(error: &Error, sends: bool) -> bool {
    match error {
        Error::Connect(_) | Error::Certificate(_) | Error::Tls(_) => true,
        Error::Timeout | Error::Io(_) => !sends,
        _ => false,
    }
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
fn replace_file(file: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let new = file.with_extension("new");
    fs::write(&new, data)?;
    fs::rename(new, file)
}

#[cfg(test)]
impl Loader {
    pub fn with_rules(rules: &str) -> Self {
        let loader = Self::new();
        loader.shields.load([rules.to_owned()]).unwrap();
        loader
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
}
