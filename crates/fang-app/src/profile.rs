//! The database of the profile. It works on a thread of its own, so that a slow disk or a large
//! history never holds up the interface.

use crate::app::{App, Event, SendEvent};
use crate::filters::Filters;
use crate::instance::{Kind, lock};
use fang_shields::{Blocking, Cookies, Https};
use fang_store::{
    Clear, Cookie, Engines, Error, Key, LastSession, Result, SecureHost, Store, Value, keys, now,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;

/// What the person should know about the profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// The file was damaged and set aside; a new one was started.
    MovedAside,
    /// A newer Fang wrote the profile. It is left alone, and nothing is saved.
    Newer,
    /// Another Fang uses the profile and does not answer. Nothing is saved.
    InUse,
    /// The profile cannot be opened. Nothing is saved.
    Unavailable(String),
    /// Something was not saved.
    Failed(String),
    /// Deleted, but traces are still on the disk.
    NotErased,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarMode {
    Always,
    NewTab,
    Never,
}

/// Background of the new tab page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backdrop {
    /// Another drawing for every new tab.
    Rotate,
    Plain,
    One(usize),
}

impl Backdrop {
    fn parse(text: &str) -> Self {
        match text.parse() {
            Ok(number) if number < crate::backdrop::COUNT => Self::One(number),
            _ if text == "plain" => Self::Plain,
            _ => Self::Rotate,
        }
    }

    fn name(self) -> String {
        match self {
            Self::Rotate => "rotate".into(),
            Self::Plain => "plain".into(),
            Self::One(number) => number.to_string(),
        }
    }
}

/// The settings that the interface needs all the time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub restore: bool,
    pub clear_on_exit: bool,
    pub history_days: i64,
    pub bar: BarMode,
    pub warn_close: bool,
    pub last_tab_closes: bool,
    /// In percent.
    pub zoom: u32,
    pub backdrop: Backdrop,
    pub clock: bool,
    pub sites: bool,
    pub numbers: bool,
    pub blocking: Blocking,
    pub https: Https,
    pub cookies: Cookies,
    pub no_scripts: bool,
    pub hide_fingerprint: bool,
    pub forget: bool,
    pub only_ads: bool,
    pub strip_tracking: bool,
    pub debounce: bool,
    // Where the suggestions in the address bar come from.
    pub suggest_history: bool,
    pub suggest_bookmarks: bool,
    pub suggest_tabs: bool,
    pub suggest_sites: bool,
    /// Sends what is typed to the search engine.
    pub suggest_search: bool,
    /// The same in private windows.
    pub suggest_private: bool,
    /// When hidden tabs go to sleep. 0 is never.
    pub sleep_minutes: i64,
    /// More RAM than this many MB lets hidden tabs sleep earlier. 0 is no limit.
    pub ram_limit: i64,
    /// Asks where every download goes.
    pub ask_place: bool,
    /// Asks whether new passwords should be saved.
    pub offer_passwords: bool,
}

impl Settings {
    pub fn read(store: &Store) -> Result<Self> {
        Ok(Self {
            restore: store.setting(&keys::RESTORE_SESSION)?,
            clear_on_exit: store.setting(&keys::CLEAR_ON_EXIT)?,
            history_days: store.setting(&keys::HISTORY_DAYS)?,
            bar: match store.setting(&keys::BOOKMARK_BAR)?.as_str() {
                "always" => BarMode::Always,
                "never" => BarMode::Never,
                _ => BarMode::NewTab,
            },
            warn_close: store.setting(&keys::WARN_CLOSE)?,
            last_tab_closes: store.setting(&keys::LAST_TAB_CLOSES)?,
            zoom: store.setting(&keys::ZOOM)?.clamp(25, 500) as u32,
            backdrop: Backdrop::parse(&store.setting(&keys::START_PICTURE)?),
            clock: store.setting(&keys::START_CLOCK)?,
            sites: store.setting(&keys::START_SITES)?,
            numbers: store.setting(&keys::START_NUMBERS)?,
            blocking: Blocking::from_name(&store.setting(&keys::BLOCKING)?).unwrap_or_default(),
            https: match Https::from_name(&store.setting(&keys::HTTPS)?) {
                Some(https) => https,
                None if store.setting(&keys::UPGRADE_HTTPS)? => Https::Standard,
                None => Https::Off,
            },
            cookies: Cookies::from_name(&store.setting(&keys::COOKIES)?).unwrap_or_default(),
            no_scripts: store.setting(&keys::NO_SCRIPTS)?,
            hide_fingerprint: store.setting(&keys::HIDE_FINGERPRINT)?,
            forget: store.setting(&keys::FORGET)?,
            only_ads: store.setting(&keys::ONLY_ADS)?,
            strip_tracking: store.setting(&keys::STRIP_TRACKING)?,
            debounce: store.setting(&keys::DEBOUNCE)?,
            suggest_history: store.setting(&keys::SUGGEST_HISTORY)?,
            suggest_bookmarks: store.setting(&keys::SUGGEST_BOOKMARKS)?,
            suggest_tabs: store.setting(&keys::SUGGEST_TABS)?,
            suggest_sites: store.setting(&keys::SUGGEST_SITES)?,
            suggest_search: store.setting(&keys::SEARCH_SUGGESTIONS)?,
            suggest_private: store.setting(&keys::PRIVATE_SUGGESTIONS)?,
            sleep_minutes: store.setting(&keys::SLEEP_MINUTES)?.clamp(0, 24 * 60),
            ram_limit: store.setting(&keys::RAM_LIMIT_MB)?.clamp(0, 1 << 20),
            ask_place: store.setting(&keys::DOWNLOAD_ASK)?,
            offer_passwords: store.setting(&keys::OFFER_PASSWORDS)?,
        })
    }

    pub fn shields(self) -> fang_shields::Settings {
        fang_shields::Settings {
            blocking: self.blocking,
            https: self.https,
            cookies: self.cookies,
            no_scripts: self.no_scripts,
            hide_fingerprint: self.hide_fingerprint,
            forget: self.forget,
            only_ads: self.only_ads,
            strip_tracking: self.strip_tracking,
            debounce: self.debounce,
        }
    }

    /// Writes what is different from `old`, so that untouched settings keep their default.
    pub fn write(self, old: Self, store: &mut Store) -> Result<()> {
        fn put<T: Value + PartialEq>(
            store: &mut Store,
            key: &Key<T>,
            old: T,
            new: T,
        ) -> Result<()> {
            if old == new {
                return Ok(());
            }
            store.set_setting(key, &new)
        }
        let bar = |bar| match bar {
            BarMode::Always => "always".to_owned(),
            BarMode::NewTab => "new_tab".to_owned(),
            BarMode::Never => "never".to_owned(),
        };
        put(store, &keys::RESTORE_SESSION, old.restore, self.restore)?;
        put(
            store,
            &keys::CLEAR_ON_EXIT,
            old.clear_on_exit,
            self.clear_on_exit,
        )?;
        put(
            store,
            &keys::HISTORY_DAYS,
            old.history_days,
            self.history_days,
        )?;
        put(store, &keys::BOOKMARK_BAR, bar(old.bar), bar(self.bar))?;
        put(store, &keys::WARN_CLOSE, old.warn_close, self.warn_close)?;
        put(
            store,
            &keys::OFFER_PASSWORDS,
            old.offer_passwords,
            self.offer_passwords,
        )?;
        put(
            store,
            &keys::LAST_TAB_CLOSES,
            old.last_tab_closes,
            self.last_tab_closes,
        )?;
        put(store, &keys::ZOOM, old.zoom.into(), self.zoom.into())?;
        put(
            store,
            &keys::SLEEP_MINUTES,
            old.sleep_minutes,
            self.sleep_minutes,
        )?;
        put(store, &keys::RAM_LIMIT_MB, old.ram_limit, self.ram_limit)?;
        put(
            store,
            &keys::START_PICTURE,
            old.backdrop.name(),
            self.backdrop.name(),
        )?;
        let names = [
            (&keys::BLOCKING, old.blocking.name(), self.blocking.name()),
            (&keys::HTTPS, old.https.name(), self.https.name()),
            (&keys::COOKIES, old.cookies.name(), self.cookies.name()),
        ];
        for (key, old, new) in names {
            put(store, key, old.to_owned(), new.to_owned())?;
        }
        let switches = [
            (&keys::START_CLOCK, old.clock, self.clock),
            (&keys::START_SITES, old.sites, self.sites),
            (&keys::START_NUMBERS, old.numbers, self.numbers),
            (&keys::NO_SCRIPTS, old.no_scripts, self.no_scripts),
            (
                &keys::HIDE_FINGERPRINT,
                old.hide_fingerprint,
                self.hide_fingerprint,
            ),
            (&keys::FORGET, old.forget, self.forget),
            (&keys::ONLY_ADS, old.only_ads, self.only_ads),
            (
                &keys::STRIP_TRACKING,
                old.strip_tracking,
                self.strip_tracking,
            ),
            (&keys::DEBOUNCE, old.debounce, self.debounce),
            (
                &keys::SUGGEST_HISTORY,
                old.suggest_history,
                self.suggest_history,
            ),
            (
                &keys::SUGGEST_BOOKMARKS,
                old.suggest_bookmarks,
                self.suggest_bookmarks,
            ),
            (&keys::SUGGEST_TABS, old.suggest_tabs, self.suggest_tabs),
            (&keys::SUGGEST_SITES, old.suggest_sites, self.suggest_sites),
            (&keys::DOWNLOAD_ASK, old.ask_place, self.ask_place),
            (
                &keys::SEARCH_SUGGESTIONS,
                old.suggest_search,
                self.suggest_search,
            ),
            (
                &keys::PRIVATE_SUGGESTIONS,
                old.suggest_private,
                self.suggest_private,
            ),
        ];
        for (key, old, new) in switches {
            put(store, key, old, new)?;
        }
        Ok(())
    }
}

/// A profile as it is at the start.
pub struct Profile {
    pub store: Store,
    /// For a private window: `store` is in memory only, and bookmarks and settings go to the
    /// database in `dir`.
    pub private: bool,
    /// The folder of the profile, if it can be used.
    pub dir: Option<PathBuf>,
    pub settings: Settings,
    pub engines: Engines,
    /// Zoom in percent by host, for sites that have their own.
    pub zooms: HashMap<String, u32>,
    /// The settings of all sites.
    pub sites: Vec<(String, String, String)>,
    pub filters: Filters,
    /// Hosts whose tabs never sleep.
    pub awake: Vec<String>,
    pub last: LastSession,
    pub cookies: Vec<Cookie>,
    pub secure_hosts: Vec<SecureHost>,
    /// Requests that were blocked in all earlier sessions.
    pub blocked: i64,
    pub downloads: Vec<fang_store::Download>,
    /// Where they go. Empty for the folder of Windows.
    pub folder: String,
    /// The tabs of the last time crashed Fang twice in a row.
    pub crashes_again: bool,
    pub trouble: Option<Trouble>,
}

impl Profile {
    /// Opens the profile in `dir`. If that is not possible, everything works but is forgotten
    /// at the end, and `trouble` says so.
    pub fn open(dir: &Path) -> Result<Self> {
        Self::open_saved(dir).or_else(|error| {
            Self::temporary(match error {
                Error::NewerVersion(_) => Trouble::Newer,
                error => Trouble::Unavailable(error.to_string()),
            })
        })
    }

    fn open_saved(dir: &Path) -> Result<Self> {
        let opened = Store::open(dir)?;
        let moved = opened.moved_aside.is_some();
        let mut profile = match Self::read(opened.store) {
            Err(error) if error.is_corrupt() => return Self::reopen(dir),
            other => other?,
        };
        profile.trouble = moved.then_some(Trouble::MovedAside);
        profile.dir = Some(dir.to_owned());
        Ok(profile)
    }

    /// The file opens but its content is damaged.
    fn reopen(dir: &Path) -> Result<Self> {
        let store = Store::open(dir)?.store.reset()?.store;
        let mut profile = Self::read(store)?;
        profile.trouble = Some(Trouble::MovedAside);
        profile.dir = Some(dir.to_owned());
        Ok(profile)
    }

    /// What a private window starts with: the settings, search engines and rules per site of the
    /// profile in `dir`, and nothing else. All of it is in memory.
    pub fn private(dir: Option<&Path>) -> Result<Self> {
        let mut store = Store::private()?;
        let taken = dir.map(|dir| {
            let (profile, moved) = visit(dir)?;
            store.adopt(&profile)?;
            Ok(moved)
        });
        let trouble = match taken {
            Some(Ok(moved)) => moved.then_some(Trouble::MovedAside),
            Some(Err(Error::NewerVersion(_))) => Some(Trouble::Newer),
            Some(Err(error)) => Some(Trouble::Unavailable(error.to_string())),
            None => Some(Trouble::Unavailable("%LOCALAPPDATA%".into())),
        };
        let mut profile = Self::read(store)?;
        profile.private = true;
        profile.engines.in_private = true;
        if matches!(trouble, None | Some(Trouble::MovedAside)) {
            profile.dir = dir.map(Path::to_owned);
        }
        profile.trouble = trouble;
        Ok(profile)
    }

    /// A profile that exists in memory only.
    pub fn temporary(trouble: Trouble) -> Result<Self> {
        let mut profile = Self::read(Store::private()?)?;
        profile.trouble = Some(trouble);
        Ok(profile)
    }

    fn read(mut store: Store) -> Result<Self> {
        let settings = Settings::read(&store)?;
        let last = store.begin_session()?;
        let crashes_again = last.crashed && store.setting(&keys::RECOVERING)?;
        store.set_setting(&keys::RECOVERING, &last.crashed)?;
        if last.crashed && settings.clear_on_exit {
            // The crash was an exit too.
            erased(clear_on_exit(&mut store))?;
        }
        let sites = store.sites()?;
        Ok(Self {
            cookies: store.cookies()?,
            secure_hosts: store.secure_hosts()?,
            filters: Filters::read(&store)?,
            blocked: store.setting(&keys::BLOCKED)?,
            downloads: store.downloads()?,
            folder: store.setting(&keys::DOWNLOAD_FOLDER)?,
            engines: store.search_engines()?,
            settings,
            awake: awake(&sites),
            zooms: zooms(&sites),
            sites,
            last,
            crashes_again,
            trouble: None,
            private: false,
            dir: None,
            store,
        })
    }
}

/// Opens the database for a private window, and says whether a damaged one was replaced.
fn visit(dir: &Path) -> Result<(Store, bool)> {
    let error = match Store::visit(dir) {
        Ok(store) => return Ok((store, false)),
        Err(error) => error,
    };
    // Nobody has used this profile yet, or not since an update of Fang. The process that has
    // the profile takes care of that, so for a moment this one has to be it.
    if matches!(error, Error::NewerVersion(_)) {
        return Err(error);
    }
    let Some(_lock) = lock(dir, Kind::Normal)? else {
        return Err(error);
    };
    let moved = Store::open(dir)?.moved_aside.is_some();
    Ok((Store::visit(dir)?, moved))
}

/// Zoom in percent by host, from the settings of all sites.
pub fn zooms(sites: &[(String, String, String)]) -> HashMap<String, u32> {
    let zooms = sites.iter().filter(|(_, name, _)| name == "zoom");
    zooms
        .filter_map(|(site, _, value)| Some((site.clone(), value.parse().ok()?)))
        .collect()
}

/// Hosts whose tabs never sleep, from the settings of all sites.
pub fn awake(sites: &[(String, String, String)]) -> Vec<String> {
    let awake = sites.iter().filter(|(_, name, _)| name == "awake");
    awake.map(|(site, ..)| site.clone()).collect()
}

type Job = Box<dyn FnOnce(&mut Store) -> Result<()> + Send>;

pub struct Worker {
    jobs: Option<Sender<Job>>,
    thread: Option<JoinHandle<()>>,
    send: SendEvent,
    /// Where a private window keeps what the person wants to keep.
    kept: Option<PathBuf>,
}

impl Worker {
    /// `kept` is the folder of the profile for a private window, whose `store` is only in memory.
    pub fn new(mut store: Store, kept: Option<PathBuf>, send: SendEvent) -> Self {
        let (jobs, waiting) = channel::<Job>();
        let report = send.clone();
        let thread = std::thread::spawn(move || {
            for job in waiting {
                if let Err(error) = job(&mut store) {
                    let (next, trouble) = recover(store, error);
                    report(Event::Trouble(trouble));
                    match next {
                        Some(next) => store = next,
                        None => return,
                    }
                }
            }
        });
        Self {
            jobs: Some(jobs),
            thread: Some(thread),
            send,
            kept,
        }
    }

    /// Does something with the database later. Errors are shown to the person.
    pub fn run(&self, job: impl FnOnce(&mut Store) -> Result<()> + Send + 'static) {
        if let Some(jobs) = &self.jobs {
            // Fails only if the thread gave up, which was reported then.
            let _ = jobs.send(Box::new(job));
        }
    }

    /// Changes a setting, in a private window both for itself and for later.
    pub fn run_setting(&self, job: impl Fn(&mut Store) -> Result<()> + Send + 'static) {
        match self.kept.clone() {
            Some(dir) => self.run(move |store| {
                job(store)?;
                visited(&dir, job)
            }),
            None => self.run(job),
        }
    }

    /// Asks the database something and gives the answer to the interface.
    pub fn ask<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Store) -> Result<T> + Send + 'static,
        then: impl FnOnce(&mut App, T) + Send + 'static,
    ) {
        let send = self.send.clone();
        self.run(move |store| {
            let answer = work(store)?;
            send(Event::Answer(Box::new(move |app| then(app, answer))));
            Ok(())
        });
    }

    /// Like [`Self::ask`], but with the database of the profile, also from a private window. Only
    /// for bookmarks and settings: everything else must be forgotten.
    pub fn ask_kept<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Store) -> Result<T> + Send + 'static,
        then: impl FnOnce(&mut App, T) + Send + 'static,
    ) {
        match self.kept.clone() {
            Some(dir) => self.ask(move |_| visited(&dir, work), then),
            None => self.ask(work, then),
        }
    }

    /// Finishes all work and closes the database.
    pub fn finish(&mut self) {
        self.jobs = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The files must be closed when the program or a test goes on.
impl Drop for Worker {
    fn drop(&mut self) {
        self.finish();
    }
}

/// The file is only open for a moment, so the process that has the profile can do with it what
/// it wants.
fn visited<T>(dir: &Path, job: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
    let result = Store::visit(dir).and_then(|mut store| job(&mut store));
    // It is not the store of this window that is damaged, so nothing here can repair it.
    result.map_err(|error| match error.is_corrupt() {
        true => Error::Invalid("the profile is damaged"),
        false => error,
    })
}

fn recover(store: Store, error: Error) -> (Option<Store>, Trouble) {
    match error {
        Error::NotYetErased => (Some(store), Trouble::NotErased),
        error if error.is_corrupt() => match store.reset() {
            Ok(opened) => (Some(opened.store), Trouble::MovedAside),
            Err(error) => (
                Store::private().ok(),
                Trouble::Unavailable(error.to_string()),
            ),
        },
        error => (Some(store), Trouble::Failed(error.to_string())),
    }
}

/// Whether deleted data is really gone from the disk. It is gone from the lists either way.
pub fn erased(result: Result<()>) -> Result<bool> {
    match result {
        Ok(()) => Ok(true),
        Err(Error::NotYetErased) => Ok(false),
        Err(error) => Err(error),
    }
}

/// What to delete when "clear on exit" is on.
pub fn clear_on_exit(store: &mut Store) -> Result<()> {
    let what = Clear {
        history: true,
        downloads: true,
        sites: true,
        cookies: true,
    };
    store.clear(what, 0..now().saturating_add(1))
}
