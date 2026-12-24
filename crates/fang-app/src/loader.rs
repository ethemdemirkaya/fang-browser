//! Connects the network client with the shields.

use fang_net::{
    CacheMode, Cancel, Client, Config, Error, Guard, Kind, Partial, Request, Response, Url, Verdict,
};
use fang_shields::{Decision, LISTS, Shields};
use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use std::{fs, io};

/// The authors of the lists ask people not to download them more often.
const LIST_AGE: Duration = Duration::from_secs(4 * 24 * 60 * 60);

/// Files of visited sites on disk, in bytes.
const CACHE: usize = 256 << 20;

/// Shared by all tabs.
static SHARED: LazyLock<Loader> = LazyLock::new(|| {
    let config = Config {
        cache: CACHE,
        cache_dir: rules_file().map(|file| file.with_file_name("cache")),
        ..Config::default()
    };
    let loader = Loader::with(config);
    if let Some(data) = rules_file().and_then(|file| fs::read(file).ok()) {
        // Rules of another version are refused and downloaded again.
        let _ = loader.shields.restore(&data);
    }
    loader
});

pub struct Loader {
    client: Client,
    shields: Arc<Shields>,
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
        Self { client, shields }
    }

    pub fn shared() -> &'static Self {
        &SHARED
    }

    /// Loads a page. `from` is the page with the link, if there was one. `watch` sees the
    /// page while it arrives, and must be quick.
    pub fn page(
        &self,
        url: &Url,
        from: Option<&Url>,
        cache: CacheMode,
        watch: &mut dyn FnMut(Partial),
    ) -> Result<Response, Error> {
        let mut request = match from {
            Some(from) => Request::link(url.clone(), from),
            None => Request::page(url.clone()),
        };
        request.cache = cache;
        self.shields.start_page(url);
        let result = self.client.send_watched(&request, watch);
        match result {
            // The shields tried https first, but some old servers only speak http.
            Err(
                Error::Connect(_)
                | Error::Certificate(_)
                | Error::Tls(_)
                | Error::Timeout
                | Error::Io(_),
            ) if url.scheme() == "http" => {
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
        let Some(file) = rules_file() else { return };
        let age = fs::metadata(&file).and_then(|data| data.modified());
        let fresh = age.is_ok_and(|time| time.elapsed().is_ok_and(|age| age < LIST_AGE));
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
            && let Some(data) = self.shields.save()
        {
            let _ = replace_file(&file, &data);
        }
        self.client.close_idle();
    }
}

fn rules_file() -> Option<std::path::PathBuf> {
    Some(fang_store::profile_dir("Default")?.join("filters.dat"))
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
}
