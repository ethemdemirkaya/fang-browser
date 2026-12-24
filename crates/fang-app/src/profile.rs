//! The database of the profile. It works on a thread of its own, so that a slow disk or a large
//! history never holds up the interface.

use crate::app::{App, Event, SendEvent};
use fang_store::{Clear, Cookie, Error, Key, LastSession, Result, Store, Value, keys, now};
use std::collections::HashMap;
use std::path::Path;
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
}

impl Settings {
    fn read(store: &Store) -> Result<Self> {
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
        })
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
            &keys::LAST_TAB_CLOSES,
            old.last_tab_closes,
            self.last_tab_closes,
        )?;
        put(store, &keys::ZOOM, old.zoom.into(), self.zoom.into())
    }
}

/// A profile as it is at the start.
pub struct Profile {
    pub store: Store,
    pub settings: Settings,
    /// Zoom in percent by host, for sites that have their own.
    pub zooms: HashMap<String, u32>,
    pub last: LastSession,
    pub cookies: Vec<Cookie>,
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
        Ok(profile)
    }

    /// The file opens but its content is damaged.
    fn reopen(dir: &Path) -> Result<Self> {
        let store = Store::open(dir)?.store.reset()?.store;
        let mut profile = Self::read(store)?;
        profile.trouble = Some(Trouble::MovedAside);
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
        let zooms = zooms(store.sites()?);
        let last = store.begin_session()?;
        let crashes_again = last.crashed && store.setting(&keys::RECOVERING)?;
        store.set_setting(&keys::RECOVERING, &last.crashed)?;
        if last.crashed && settings.clear_on_exit {
            // The crash was an exit too.
            erased(clear_on_exit(&mut store))?;
        }
        Ok(Self {
            cookies: store.cookies()?,
            settings,
            zooms,
            last,
            crashes_again,
            trouble: None,
            store,
        })
    }
}

/// Zoom in percent by host, from the settings of all sites.
pub fn zooms(sites: Vec<(String, String, String)>) -> HashMap<String, u32> {
    let zooms = sites.into_iter().filter(|(_, name, _)| name == "zoom");
    zooms
        .filter_map(|(site, _, value)| Some((site, value.parse().ok()?)))
        .collect()
}

type Job = Box<dyn FnOnce(&mut Store) -> Result<()> + Send>;

pub struct Worker {
    jobs: Option<Sender<Job>>,
    thread: Option<JoinHandle<()>>,
    send: SendEvent,
}

impl Worker {
    pub fn new(mut store: Store, send: SendEvent) -> Self {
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
        }
    }

    /// Does something with the database later. Errors are shown to the person.
    pub fn run(&self, job: impl FnOnce(&mut Store) -> Result<()> + Send + 'static) {
        if let Some(jobs) = &self.jobs {
            // Fails only if the thread gave up, which was reported then.
            let _ = jobs.send(Box::new(job));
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

    /// Finishes all work and closes the database.
    pub fn finish(&mut self) {
        self.jobs = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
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
