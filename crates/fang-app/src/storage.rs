//! What scripts of sites keep with `localStorage` and `sessionStorage`. A page only gets what
//! belongs to its own origin, and only this side decides which one that is.

use fang_net::{Url, registrable};
use fang_sandbox::web::{Change, MAX_AREA, Pairs};
use fang_store::{AreaLimits, Areas, Time};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

/// All origins of a site together, and all that were open in a tab.
const MAX_SITE: usize = 4 * MAX_AREA;
const LIMITS: AreaLimits = AreaLimits {
    origin: MAX_AREA,
    site: MAX_SITE,
};

/// The domain that a site is known by, as in [`fang_net::CookieJar::domains`].
pub fn domain(url: &Url) -> &str {
    let host = url.host_str().unwrap_or("");
    registrable(host).unwrap_or(host)
}

fn origin(url: &Url) -> String {
    url.origin().ascii_serialization()
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

type Values = BTreeMap<Vec<u8>, Vec<u8>>;

/// `sessionStorage` of all sites in one tab. It is only in memory.
#[derive(Default)]
pub struct TabArea(Mutex<BTreeMap<String, (String, Values)>>);

impl TabArea {
    /// For a copy of the tab.
    pub fn copy(&self) -> Self {
        Self(Mutex::new(lock(&self.0).clone()))
    }

    fn read(&self, page: &Url) -> Pairs {
        let areas = lock(&self.0);
        let own = areas.get(&origin(page)).into_iter();
        own.flat_map(|(_, values)| values.clone()).collect()
    }

    /// Too much is not kept.
    fn change(&self, page: &Url, changes: Vec<Change>) {
        let size = |values: &Values| -> usize {
            let sizes = values.iter().map(|(name, value)| name.len() + value.len());
            sizes.sum()
        };
        let mut areas = lock(&self.0);
        let origin = origin(page);
        let own = areas.get(&origin).map(|(_, values)| values.clone());
        let mut own = own.unwrap_or_default();
        for change in changes {
            match change {
                Change::Clear => own.clear(),
                Change::Set(name, value) => drop(own.insert(name, value)),
                Change::Remove(name) => drop(own.remove(&name)),
            }
        }
        let others = areas.iter().filter(|(other, _)| **other != origin);
        let others: usize = others.map(|(_, (_, values))| size(values)).sum();
        let new = size(&own);
        if own.is_empty() {
            areas.remove(&origin);
        } else if new <= MAX_AREA && others + new <= MAX_SITE {
            areas.insert(origin, (domain(page).to_owned(), own));
        }
    }
}

#[derive(Default)]
pub struct Storage {
    /// The folder of the profile. Without it everything stays in memory.
    dir: Option<PathBuf>,
    /// Opened when it is needed for the first time.
    areas: Mutex<Option<Areas>>,
    /// All tabs that have loaded something.
    tabs: Mutex<Vec<Weak<TabArea>>>,
}

impl Storage {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self {
            dir,
            ..Self::default()
        }
    }

    /// Uses the database. `create`: also if nothing was ever kept.
    fn with<T>(
        &self,
        create: bool,
        run: impl FnOnce(&mut Areas) -> fang_store::Result<T>,
    ) -> Option<T> {
        let mut areas = lock(&self.areas);
        if areas.is_none() {
            let exists = self.dir.as_deref().is_some_and(Areas::exist);
            if !create && !exists {
                return None;
            }
            let opened = match &self.dir {
                Some(dir) => Areas::open(dir).or_else(|_| Areas::private()),
                None => Areas::private(),
            };
            *areas = opened.ok();
        }
        run(areas.as_mut()?).ok()
    }

    pub fn watch(&self, tab: &Arc<TabArea>) {
        let mut tabs = lock(&self.tabs);
        tabs.retain(|other| other.strong_count() > 0 && !other.ptr_eq(&Arc::downgrade(tab)));
        tabs.push(Arc::downgrade(tab));
    }

    /// Everything that the origin of a page keeps, for this tab or for always. `answer` is
    /// called before others can change it.
    pub fn read<T>(&self, page: &Url, tab: Option<&TabArea>, answer: impl FnOnce(Pairs) -> T) -> T {
        if let Some(tab) = tab {
            return answer(tab.read(page));
        }
        let mut answer = Some(answer);
        let mut run = |pairs| answer.take().map(|answer| answer(pairs));
        let found = self.with(false, |areas| {
            let pairs = areas.read(domain(page), &origin(page));
            Ok(run(pairs.unwrap_or_default()))
        });
        let answered = found.flatten();
        answered.unwrap_or_else(|| run(Pairs::new()).expect("it was not answered yet"))
    }

    /// Changes it. `then` is called if it was changed for always, before others can do that.
    pub fn change(
        &self,
        page: &Url,
        tab: Option<&TabArea>,
        changes: Vec<Change>,
        then: impl FnOnce(Vec<Change>),
    ) {
        if let Some(tab) = tab {
            return tab.change(page, changes);
        }
        self.with(true, |areas| {
            let steps = changes.iter().map(|change| match change {
                Change::Clear => (None, None),
                Change::Set(name, value) => (Some(&name[..]), Some(&value[..])),
                Change::Remove(name) => (Some(&name[..]), None),
            });
            if areas.change((domain(page), &origin(page)), steps, LIMITS)? {
                then(changes);
            }
            Ok(())
        });
    }

    fn for_tabs(&self, run: impl Fn(&mut BTreeMap<String, (String, Values)>)) {
        for tab in lock(&self.tabs).iter().filter_map(Weak::upgrade) {
            run(&mut lock(&tab.0));
        }
    }

    /// Whether a site keeps something.
    pub fn has(&self, site: &str) -> bool {
        let in_tabs = lock(&self.tabs)
            .iter()
            .filter_map(Weak::upgrade)
            .any(|tab| {
                let areas = lock(&tab.0);
                areas.values().any(|(own, _)| own == site)
            });
        in_tabs || self.with(false, |areas| areas.has(site)) == Some(true)
    }

    /// The domains of all sites that keep something.
    pub fn sites(&self) -> Vec<String> {
        let sites = self.with(false, |areas| areas.sites());
        let mut sites = sites.unwrap_or_default();
        for tab in lock(&self.tabs).iter().filter_map(Weak::upgrade) {
            sites.extend(lock(&tab.0).values().map(|(site, _)| site.clone()));
        }
        sites
    }

    pub fn forget_site(&self, site: &str) {
        self.for_tabs(|areas| areas.retain(|_, (own, _)| own != site));
        self.with(false, |areas| areas.forget_site(site));
    }

    /// Deletes what was written since this time. Tabs do not know when that was.
    pub fn forget(&self, since: Time) {
        self.for_tabs(BTreeMap::clear);
        self.with(false, |areas| areas.forget(since));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test::TempDir;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    fn set(name: &str, value: &str) -> Change {
        Change::Set(name.into(), value.into())
    }

    fn read(storage: &Storage, page: &str, tab: Option<&TabArea>) -> String {
        storage.read(&url(page), tab, |pairs| {
            let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
            let pairs = pairs.iter();
            let pairs = pairs.map(|(name, value)| format!("{}={}", text(name), text(value)));
            pairs.collect::<Vec<_>>().join()
        })
    }

    trait Join {
        fn join(&self) -> String;
    }

    impl Join for Vec<String> {
        fn join(&self) -> String {
            self.as_slice().join(",")
        }
    }

    #[test]
    fn every_origin_has_its_own_values() {
        let dir = TempDir::new();
        let storage = Storage::new(Some(dir.path().to_owned()));
        let (one, other) = ("https://a.test/x", "https://b.a.test/");
        assert_eq!(read(&storage, one, None), "");
        // Looking makes no file.
        assert!(!Areas::exist(dir.path()));
        let mut told = false;
        storage.change(&url(one), None, vec![set("n", "1")], |_| told = true);
        assert!(told && Areas::exist(dir.path()));
        assert_eq!(read(&storage, "https://a.test/y#z", None), "n=1");
        for page in [other, "http://a.test/", "https://a.test:8443/"] {
            assert_eq!(read(&storage, page, None), "", "{page}");
        }
        assert!(storage.has("a.test") && !storage.has("b.test"));
        drop(storage);
        let storage = Storage::new(Some(dir.path().to_owned()));
        assert_eq!(read(&storage, one, None), "n=1");
        assert_eq!(storage.sites(), ["a.test"]);
        storage.forget_site("a.test");
        assert_eq!(read(&storage, one, None), "");
    }

    #[test]
    fn a_tab_keeps_its_values_in_memory() {
        let storage = Storage::default();
        let (tab, other) = (Arc::new(TabArea::default()), Arc::new(TabArea::default()));
        storage.watch(&tab);
        storage.watch(&tab);
        assert_eq!(lock(&storage.tabs).len(), 1);
        let page = "https://a.test/";
        let nobody = |_: Vec<Change>| panic!("only this tab has them");
        let changes = vec![set("n", "1"), set("m", "2"), Change::Remove("n".into())];
        storage.change(&url(page), Some(&tab), changes, nobody);
        assert_eq!(read(&storage, page, Some(&tab)), "m=2");
        assert_eq!(read(&storage, page, Some(&other)), "");
        assert_eq!(read(&storage, page, Some(&tab.copy())), "m=2");
        assert_eq!(read(&storage, "https://b.test/", Some(&tab)), "");
        assert_eq!(read(&storage, page, None), "");
        // A page that was taken over sends more than an honest one may keep.
        let large = "x".repeat(MAX_AREA);
        storage.change(&url(page), Some(&tab), vec![set("l", &large)], nobody);
        assert_eq!(read(&storage, page, Some(&tab)), "m=2");
        for number in 0..5 {
            let page = url(&format!("https://{number}.test/"));
            let changes = vec![set("", &large)];
            storage.change(&page, Some(&tab), changes, nobody);
        }
        let all: usize = (lock(&tab.0).values())
            .flat_map(|(_, values)| values.values().map(Vec::len))
            .sum();
        assert!(all <= MAX_SITE);
        assert!(storage.has("a.test"));
        storage.forget(Time::MIN);
        assert!(!storage.has("a.test") && storage.sites().is_empty());
    }
}
