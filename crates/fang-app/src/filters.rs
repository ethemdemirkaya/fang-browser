//! Filter lists: which ones the person wants, downloading them, and own rules.
//!
//! The texts stay on the disk, so that switching one list on does not load all others again.
//! Nothing about the person goes along with a download, not even cookies.

use crate::compile::{MAX_LISTS, compile};
use crate::loader::{Loader, replace_file};
use fang_net::{CacheMode, Request, Url};
use fang_shields::{LISTS, List, check_download, is_rule, update_interval};
use fang_store::{Result, Store, Time, keys};
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_LIST: u64 = 16 << 20;
const MAX_OWN_LISTS: usize = 20;
const MAX_OWN_RULES: usize = 1000;
const MAX_LINE: usize = 2000;
/// A list that suddenly has less than half of its text is probably broken. After this time it
/// is believed.
const DOUBT: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// What the person chose.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filters {
    /// Known lists that are on or off, unlike the default.
    chosen: BTreeMap<String, bool>,
    /// Addresses of other lists.
    pub lists: Vec<String>,
    pub rules: Vec<String>,
}

/// How the last download of a list went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// In use since this time.
    Loaded(Time),
    Failed(String),
}

static STATUS: LazyLock<Mutex<HashMap<String, Status>>> = LazyLock::new(Mutex::default);

fn locale() -> String {
    static LOCALE: LazyLock<String> =
        LazyLock::new(|| sys_locale::get_locale().unwrap_or_default());
    LOCALE.clone()
}

fn lines(text: &str, max: usize) -> Vec<String> {
    let lines = text.lines().map(str::trim);
    let lines = lines.filter(|line| !line.is_empty() && line.len() <= MAX_LINE);
    lines.take(max).map(str::to_owned).collect()
}

impl Filters {
    pub fn read(store: &Store) -> Result<Self> {
        let chosen = store.setting(&keys::LISTS)?;
        let chosen = chosen.lines().filter_map(|line| {
            let (sign, name) = line.split_at_checked(1)?;
            matches!(sign, "+" | "-").then(|| (name.to_owned(), sign == "+"))
        });
        Ok(Self {
            chosen: chosen.collect(),
            lists: lines(&store.setting(&keys::OWN_LISTS)?, MAX_OWN_LISTS),
            rules: lines(&store.setting(&keys::OWN_RULES)?, MAX_OWN_RULES),
        })
    }

    pub fn write(&self, store: &mut Store) -> Result<()> {
        let chosen = self.chosen.iter();
        let chosen: Vec<_> = chosen
            .map(|(name, on)| format!("{}{name}", if *on { '+' } else { '-' }))
            .collect();
        store.set_setting(&keys::LISTS, &chosen.join("\n"))?;
        store.set_setting(&keys::OWN_LISTS, &self.lists.join("\n"))?;
        store.set_setting(&keys::OWN_RULES, &self.rules.join("\n"))
    }

    pub fn is_on(&self, list: &List) -> bool {
        let chosen = self.chosen.get(list.name).copied();
        chosen.unwrap_or_else(|| list.is_default(&locale()))
    }

    /// Turns a known list on or off.
    pub fn toggle(&mut self, list: &List) {
        let on = !self.is_on(list);
        self.chosen.remove(list.name);
        if on != self.is_on(list) {
            self.chosen.insert(list.name.to_owned(), on);
        }
    }

    /// Adds the address of a list. Returns `false` if it cannot be one.
    pub fn add_list(&mut self, address: &str) -> bool {
        let address = address.trim();
        let Some(url) = Url::parse(address).ok().filter(is_list_address) else {
            return false;
        };
        let known = LISTS.iter().any(|list| list.url == url.as_str());
        let url = url.to_string();
        let ok = !known
            && url.len() <= MAX_LINE
            && self.lists.len() < MAX_OWN_LISTS
            && !self.lists.contains(&url);
        if ok {
            self.lists.push(url);
        }
        ok
    }

    /// Adds a rule in the form of Adblock Plus. Returns `false` if it is not one.
    pub fn add_rule(&mut self, rule: &str) -> bool {
        let rule = rule.trim().to_owned();
        let ok = rule.len() <= MAX_LINE
            && self.rules.len() < MAX_OWN_RULES
            && !self.rules.contains(&rule)
            && is_rule(&rule);
        if ok {
            self.rules.push(rule);
        }
        ok
    }

    /// The addresses of all lists that are on.
    fn sources(&self) -> Vec<String> {
        let known = LISTS.iter().filter(|list| self.is_on(list));
        let known = known.map(|list| list.url.to_owned());
        known.chain(self.lists.iter().cloned()).collect()
    }
}

/// Lists come over a secure connection, because whoever can change one can block any site.
/// Only a server on this computer does not need it.
fn is_list_address(url: &Url) -> bool {
    url.scheme() == "https" || (url.scheme() == "http" && url.host_str() == Some("127.0.0.1"))
}

/// How the last download of the list at this address went. Nothing before the first one.
pub fn status(url: &str) -> Option<Status> {
    let all = STATUS.lock().unwrap_or_else(PoisonError::into_inner);
    all.get(url).cloned()
}

fn set_status(url: &str, status: Status) {
    let mut all = STATUS.lock().unwrap_or_else(PoisonError::into_inner);
    all.insert(url.to_owned(), status);
}

/// FNV-1a. Only for names of files, and stays the same in all versions.
fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// A list on the disk.
struct Saved {
    path: PathBuf,
    changed: SystemTime,
    size: u64,
}

impl Saved {
    fn find(path: PathBuf) -> Option<Self> {
        let data = fs::metadata(&path).ok().filter(fs::Metadata::is_file)?;
        Some(Self {
            changed: data.modified().ok()?,
            size: data.len(),
            path,
        })
    }

    fn age(&self) -> Duration {
        // A clock that was wrong must not stop the updates for years.
        self.changed.elapsed().unwrap_or(Duration::MAX)
    }

    fn time(&self) -> Time {
        let since = self.changed.duration_since(UNIX_EPOCH);
        since.map_or(0, |since| since.as_millis() as Time)
    }

    /// The authors say in the first lines how often they want to be asked.
    fn is_old(&self) -> bool {
        let mut start = Vec::new();
        let file = File::open(&self.path);
        let read = file.and_then(|file| file.take(2048).read_to_end(&mut start));
        read.is_err() || self.age() >= update_interval(&String::from_utf8_lossy(&start))
    }
}

fn download(loader: &Loader, address: &str) -> std::result::Result<String, String> {
    let url = Url::parse(address).map_err(|error| error.to_string())?;
    // Tests only talk to this computer.
    if !is_list_address(&url) || (cfg!(test) && url.host_str() != Some("127.0.0.1")) {
        return Err("not a secure address".into());
    }
    let request = Request {
        credentials: false,
        cache: CacheMode::Off,
        max_body: Some(MAX_LIST),
        ..Request::page(url)
    };
    let response = loader.send(&request).map_err(|error| error.to_string())?;
    if !is_list_address(&response.url) {
        return Err("it leads to an address that is not secure".into());
    }
    if response.status != 200 {
        return Err(format!("status {}", response.status));
    }
    let text = String::from_utf8(response.body).map_err(|error| error.to_string())?;
    check_download(&text).map_err(|error| error.to_string())?;
    Ok(text)
}

/// Loads the lists that are old and uses the new rules. Blocks for a long time. A list that
/// cannot be loaded stays as it was, and the next call tries again. `fresh`: all lists are
/// loaded again. `keep`: lists and rules go to the folder of the profile.
pub fn update(loader: &Loader, filters: &Filters, fresh: bool, keep: bool) {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    // Without a profile, everything is only in memory.
    let mut texts: HashMap<String, String> = HashMap::new();
    let folder = loader.folder().filter(|_| keep);
    let folder = folder.map(|folder| folder.join("filters"));
    let file = |url: &str| Some(folder.as_ref()?.join(format!("{:016x}.txt", hash(url))));
    let sources = filters.sources();
    let mut state = String::new();
    let mut files = Vec::new();
    let mut size = 0;
    for url in &sources {
        let path = file(url);
        let saved = path.clone().and_then(Saved::find);
        let old = saved.as_ref().is_none_or(|saved| fresh || saved.is_old());
        let failed = if old {
            let limit = saved.as_ref().filter(|saved| saved.age() < DOUBT);
            let limit = limit.map_or(0, |saved| saved.size / 2);
            let result = download(loader, url).and_then(|text| {
                if (text.len() as u64) < limit {
                    return Err("most of the list is missing".into());
                }
                match &path {
                    Some(path) => {
                        replace_file(path, text.as_bytes()).map_err(|error| error.to_string())?
                    }
                    None => _ = texts.insert(url.clone(), text),
                }
                Ok(())
            });
            result.err()
        } else {
            None
        };
        let saved = path.and_then(Saved::find);
        let known = texts.get(url).map(|text| text.len() as u64);
        let length = saved.as_ref().map(|saved| saved.size).or(known);
        match (failed, &saved) {
            (Some(why), _) => set_status(url, Status::Failed(why)),
            (None, Some(saved)) => set_status(url, Status::Loaded(saved.time())),
            (None, None) => set_status(url, Status::Loaded(fang_store::now())),
        }
        let Some(length) = length else { continue };
        if size + length > MAX_LISTS as u64 {
            let why = "all lists together are too large".to_owned();
            set_status(url, Status::Failed(why));
            continue;
        }
        size += length;
        let time = saved.as_ref().map_or(0, Saved::time);
        state += &format!("{url} {length} {time}\n");
        files.push((url.clone(), saved.map(|saved| saved.path)));
    }
    // Without any list, for example without a network, the old rules are better than none.
    if files.is_empty() && !sources.is_empty() && loader.has_rules() {
        return loader.close_idle();
    }
    state += &filters.rules.join("\n");
    state += concat!("\n", env!("CARGO_PKG_VERSION"));
    let state = format!("{:016x}", hash(&state));
    let note = folder.as_ref().map(|folder| folder.join("state"));
    let same = note.as_ref().and_then(|note| fs::read_to_string(note).ok()) == Some(state.clone());
    if !same || !loader.has_rules() {
        let own = format!("! own rules\n{}\n", filters.rules.join("\n"));
        let lists = files.into_iter().filter_map(|(url, path)| match path {
            Some(path) => fs::read_to_string(path).ok(),
            None => texts.remove(&url),
        });
        match compile(lists.chain([own])) {
            Ok(rules) => {
                if loader.use_rules(rules, keep)
                    && let Some(note) = &note
                {
                    let _ = replace_file(note, state.as_bytes());
                }
            }
            Err(error) => eprintln!("filter lists: {error}"),
        }
    }
    if let Some(folder) = &folder {
        remove_others(folder, &sources);
    }
    loader.close_idle();
}

/// Deletes the texts of lists that nobody wants any more.
fn remove_others(folder: &Path, sources: &[String]) {
    let wanted: Vec<_> = sources.iter().map(|url| hash(url)).collect();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_str().and_then(|name| name.strip_suffix(".txt"));
        let number = name.and_then(|name| u64::from_str_radix(name, 16).ok());
        if number.is_some_and(|number| !wanted.contains(&number)) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests;
