//! Keeps the HTTP cache in files, so it survives a restart and needs no memory.
//!
//! Each site that a person visits has its own folder. The names of folders and files are
//! hashes, so an entry is found without a list of all entries.

use crate::cache::{Entry, Key};
use crate::http::Headers;
use crate::site::Site;
use aws_lc_rs::digest::{SHA256, SHA256_OUTPUT_LEN, digest};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

/// Changes with the format. Files with another start are ignored.
const START: &[u8; 8] = b"FangC\0\0\x01";
const EXTENSION: &str = "cache";
/// Larger files are not worth the space.
const MAX_FILE: u64 = 16 << 20;
/// The time of last use does not need to be exact, and writing it costs time.
const TOUCH: Duration = Duration::from_secs(60 * 60);

pub(crate) struct Disk {
    dir: PathBuf,
    limit: u64,
    /// Bytes in all files. Unknown until the first file is written.
    used: Mutex<Option<u64>>,
}

struct Found {
    path: PathBuf,
    size: u64,
    used: SystemTime,
}

impl Disk {
    pub fn new(dir: PathBuf, limit: u64) -> Self {
        Self {
            dir,
            limit,
            used: Mutex::new(None),
        }
    }

    /// Damaged files count as missing.
    pub fn get(&self, key: &Key) -> Option<Entry> {
        let mut file = File::options()
            .read(true)
            .write(true)
            .open(self.path(key))
            .ok()?;
        let data = file.metadata().ok()?;
        if data.len() > self.max_file() {
            return None;
        }
        let mut bytes = Vec::with_capacity(data.len() as usize);
        file.read_to_end(&mut bytes).ok()?;
        let entry = decode(&bytes).filter(|entry| entry.key == *key)?;
        let now = SystemTime::now();
        let old = data.modified().ok()?;
        if now.duration_since(old).is_ok_and(|age| age > TOUCH) {
            let _ = file.set_modified(now);
        }
        Some(entry)
    }

    /// Without space or permission nothing is kept, which is no problem for the caller.
    pub fn put(&self, entry: &Entry) {
        let bytes = encode(entry);
        if bytes.len() as u64 > self.max_file() {
            return self.remove(&entry.key);
        }
        let path = self.path(&entry.key);
        let mut used = self.used();
        let total = used.unwrap_or_else(|| self.files().iter().map(|file| file.size).sum());
        let old = size(&path);
        let mut total = total.saturating_sub(old);
        if write(&path, &bytes).is_ok() {
            total += bytes.len() as u64;
        } else {
            total += size(&path);
        }
        if total > self.limit {
            total = self.make_room();
        }
        *used = Some(total);
    }

    pub fn remove(&self, key: &Key) {
        self.delete(&self.path(key));
    }

    pub fn clear_site(&self, site: &Site) {
        for file in entries(&self.folder(site)) {
            self.delete(&file.path);
        }
    }

    pub fn clear(&self) {
        for file in self.files() {
            self.delete(&file.path);
        }
    }

    pub fn size(&self) -> u64 {
        self.files().iter().map(|file| file.size).sum()
    }

    fn max_file(&self) -> u64 {
        MAX_FILE.min(self.limit / 4)
    }

    fn used(&self) -> std::sync::MutexGuard<'_, Option<u64>> {
        self.used.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn folder(&self, site: &Site) -> PathBuf {
        self.dir.join(name(site.as_str()))
    }

    fn path(&self, key: &Key) -> PathBuf {
        let kind = if key.credentials { "c" } else { "n" };
        let name = name(&format!("{kind}{}", key.url));
        self.folder(&key.top).join(name).with_extension(EXTENSION)
    }

    fn delete(&self, path: &Path) {
        let mut used = self.used();
        let size = size(path);
        if fs::remove_file(path).is_ok()
            && let Some(used) = &mut *used
        {
            *used = used.saturating_sub(size);
        }
        // Only works when the folder is empty.
        if let Some(folder) = path.parent() {
            let _ = fs::remove_dir(folder);
        }
    }

    fn files(&self) -> Vec<Found> {
        let Ok(folders) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        folders
            .flatten()
            .filter(|folder| folder.file_type().is_ok_and(|kind| kind.is_dir()))
            .flat_map(|folder| entries(&folder.path()))
            .collect()
    }

    /// Deletes what was not used for the longest time. Returns the size of the rest.
    fn make_room(&self) -> u64 {
        let mut files = self.files();
        files.sort_by_key(|file| file.used);
        let mut total: u64 = files.iter().map(|file| file.size).sum();
        // More than needed, so that this does not happen for every new file.
        let goal = self.limit / 10 * 9;
        for file in files {
            if total <= goal {
                break;
            }
            if fs::remove_file(&file.path).is_ok() {
                total -= file.size;
                if let Some(folder) = file.path.parent() {
                    let _ = fs::remove_dir(folder);
                }
            }
        }
        total
    }
}

fn size(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |data| data.len())
}

/// Our own files in a folder, also those that a crash left unfinished.
fn entries(folder: &Path) -> Vec<Found> {
    let Ok(files) = fs::read_dir(folder) else {
        return Vec::new();
    };
    files
        .flatten()
        .filter_map(|file| {
            let path = file.path();
            let ours = matches!(path.extension()?.to_str()?, EXTENSION | "new");
            let data = file.metadata().ok().filter(|data| ours && data.is_file())?;
            Some(Found {
                path,
                size: data.len(),
                used: data.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            })
        })
        .collect()
}

fn name(text: &str) -> String {
    let hash = digest(&SHA256, text.as_bytes());
    let half = &hash.as_ref()[..SHA256_OUTPUT_LEN / 2];
    half.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Readers see the old file or the new one, never a part.
fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static NUMBER: AtomicU64 = AtomicU64::new(0);
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    let new = path.with_extension(format!("{}-{number}.new", std::process::id()));
    let result = File::create(&new)
        .and_then(|mut file| file.write_all(bytes))
        .and_then(|()| fs::rename(&new, path));
    if result.is_err() {
        let _ = fs::remove_file(&new);
    }
    result
}

/// The start, a hash of the rest, and the parts of the entry with their lengths.
fn encode(entry: &Entry) -> Vec<u8> {
    let mut out = START.to_vec();
    out.extend([0; SHA256_OUTPUT_LEN]);
    let number = |out: &mut Vec<u8>, number: u64| out.extend(number.to_le_bytes());
    let text = |out: &mut Vec<u8>, text: &str| {
        out.extend((text.len() as u64).to_le_bytes());
        out.extend(text.as_bytes());
    };
    text(&mut out, entry.key.top.as_str());
    text(&mut out, &entry.key.url);
    out.push(entry.key.credentials.into());
    number(&mut out, entry.fresh_until);
    number(&mut out, entry.vary.len() as u64);
    for (name, value) in &entry.vary {
        text(&mut out, name);
        out.push(value.is_some().into());
        text(&mut out, value.as_deref().unwrap_or(""));
    }
    number(&mut out, entry.headers.len() as u64);
    for (name, value) in &entry.headers {
        text(&mut out, name);
        text(&mut out, value);
    }
    out.extend(&entry.body);
    let body = START.len() + SHA256_OUTPUT_LEN;
    let hash = digest(&SHA256, &out[body..]);
    out[START.len()..body].copy_from_slice(hash.as_ref());
    out
}

fn decode(bytes: &[u8]) -> Option<Entry> {
    let rest = bytes.strip_prefix(START)?;
    let (hash, rest) = rest.split_at_checked(SHA256_OUTPUT_LEN)?;
    if digest(&SHA256, rest).as_ref() != hash {
        return None;
    }
    let mut rest = Rest(rest);
    let key = Key {
        top: Site::from_stored(&rest.text()?),
        url: rest.text()?,
        credentials: rest.flag()?,
    };
    let fresh_until = rest.number()?;
    let mut vary = Vec::new();
    for _ in 0..rest.number()? {
        let (name, known, value) = (rest.text()?, rest.flag()?, rest.text()?);
        vary.push((name, known.then_some(value)));
    }
    let mut headers = Headers::new();
    for _ in 0..rest.number()? {
        headers.push((rest.text()?, rest.text()?));
    }
    Some(Entry {
        key,
        vary,
        headers,
        body: rest.0.into(),
        fresh_until,
    })
}

struct Rest<'a>(&'a [u8]);

impl<'a> Rest<'a> {
    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let (start, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        Some(start)
    }

    fn number(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    fn flag(&mut self) -> Option<bool> {
        Some(self.take(1)? == [1])
    }

    fn text(&mut self) -> Option<String> {
        let length = self.number()?.try_into().ok()?;
        String::from_utf8(self.take(length)?.to_vec()).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Removed at the end of the test.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let name = format!("fang-disk-{name}-{}", std::process::id());
            let path = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&path);
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn entry(site: &str, path: &str, size: usize) -> Entry {
        Entry {
            key: Key {
                top: Site::from_stored(site),
                url: format!("https://cdn.test/{path}"),
                credentials: true,
            },
            vary: vec![("accept".into(), Some("ı".into())), ("x".into(), None)],
            headers: vec![("ETag".into(), "\"1\"".into())],
            body: vec![7; size].into(),
            fresh_until: 5,
        }
    }

    #[test]
    fn survives_a_restart() {
        let folder = Folder::new("restart");
        let old = entry("https://a.test", "x", 1000);
        Disk::new(folder.0.clone(), 1 << 20).put(&old);
        let disk = Disk::new(folder.0.clone(), 1 << 20);
        let new = disk.get(&old.key).unwrap();
        assert_eq!(
            (new.vary, new.headers, new.body, new.fresh_until),
            (old.vary, old.headers, old.body, 5)
        );
        // Another site must not notice that this file is known.
        assert!(disk.get(&entry("https://b.test", "x", 0).key).is_none());
    }

    #[test]
    fn ignores_damaged_files() {
        let folder = Folder::new("damage");
        let disk = Disk::new(folder.0.clone(), 1 << 20);
        let entry = entry("https://a.test", "x", 100);
        disk.put(&entry);
        let path = disk.path(&entry.key);
        let good = fs::read(&path).unwrap();
        for length in 0..good.len() {
            assert!(decode(&good[..length]).is_none(), "{length}");
        }
        let mut bad = good;
        *bad.last_mut().unwrap() ^= 1;
        fs::write(&path, bad).unwrap();
        assert!(disk.get(&entry.key).is_none());
        disk.put(&entry);
        assert!(disk.get(&entry.key).is_some());
    }

    #[test]
    fn keeps_the_limit_and_what_was_used_last() {
        let folder = Folder::new("limit");
        let disk = Disk::new(folder.0.clone(), 100_000);
        let start = SystemTime::now() - Duration::from_secs(9000);
        for i in 0..20 {
            let entry = entry("https://a.test", &i.to_string(), 10_000);
            disk.put(&entry);
            assert!(disk.size() <= 100_000);
            // Files written at the same moment have no clear order.
            let path = disk.path(&entry.key);
            let file = File::options().write(true).open(path).unwrap();
            file.set_modified(start + Duration::from_secs(i)).unwrap();
            // Used again and again.
            assert!(
                disk.get(&self::entry("https://a.test", "0", 0).key)
                    .is_some()
            );
        }
        assert!(disk.get(&entry("https://a.test", "19", 0).key).is_some());
        assert!(disk.get(&entry("https://a.test", "5", 0).key).is_none());
        disk.put(&entry("https://a.test", "large", 30_000));
        assert!(disk.get(&entry("https://a.test", "large", 0).key).is_none());
        assert_eq!(*disk.used(), Some(disk.size()));
    }

    #[test]
    fn clears_only_its_own_files() {
        let folder = Folder::new("clear");
        let disk = Disk::new(folder.0.clone(), 1 << 20);
        let (a, b) = (
            entry("https://a.test", "x", 9),
            entry("https://b.test", "x", 9),
        );
        disk.put(&a);
        disk.put(&b);
        disk.clear_site(&a.key.top);
        assert!(disk.get(&a.key).is_none() && disk.get(&b.key).is_some());
        let other = folder.0.join("notes.txt");
        fs::write(&other, "mine").unwrap();
        disk.clear();
        assert_eq!(disk.size(), 0);
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 1);
        assert!(other.exists());
    }
}
