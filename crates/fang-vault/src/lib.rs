//! Passwords and other secrets of a profile, encrypted.
//!
//! # Files
//! - `vault.key`: a random key of 256 bits. Windows (DPAPI) has encrypted it for the current
//!   user, so the file is worth nothing on another computer or for another user.
//! - `vault.bin`: the entries, see [`file`](mod@file). Every entry is encrypted on its own, in
//!   two parts: what the browser needs for lists (the site, the user name and times), and the
//!   secret. So a list of all entries needs no password in memory.
//!
//! Both parts are AES-256-GCM-SIV with a fresh random nonce every time. What an entry is, its
//! number and its site are authenticated with the secret: a password that was moved to another
//! site in the file cannot be read there.
//!
//! # What this does not do
//! Every program of the same user can ask Windows for the same key. Nothing here helps against
//! that, see docs/GUVENLIK.md. Somebody who can write the files can also delete entries or put
//! back an older file.
//!
//! # Memory
//! Secrets are overwritten when they are dropped, and never appear in `Debug` or in errors.
//! Nobody should keep a [`Vault`]: open it, do one thing, drop it.

mod bytes;
mod csv;
mod file;
mod generate;
mod key;
mod login;
mod secret;
mod site;
#[cfg(test)]
mod tests;

pub use csv::{CsvError, Import, export, import, parse};
pub use generate::generate;
pub use login::{Fitting, Judgement, Login, LoginSecret};
pub use secret::Secret;
pub use site::Site;

use file::{Record, Sealed};
use key::Key;
use std::path::{Path, PathBuf};
use std::{fmt, io};
use zeroize::Zeroizing;

/// Milliseconds since 1970, UTC.
pub type Time = i64;
/// The number of an entry. It is never used again after the entry was deleted.
pub type Id = u64;

/// What an entry is. The numbers are in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Password = 1,
    /// A site whose passwords must not be saved.
    Never = 2,
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    /// Windows does not give the key back: the files are from another user or computer, or an
    /// administrator has reset the password of Windows. Without the key nothing can be read.
    Locked,
    /// This is not a vault, or the file is damaged.
    Damaged,
    /// The files were written by a newer Fang. They are left alone.
    Newer,
    /// No entry with this number.
    Missing,
    /// The secret does not belong to the site that asks for it.
    NotAllowed,
    /// Longer than anything sensible.
    TooLarge,
    /// The cryptography or the random numbers failed.
    Crypto,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "vault: {error}"),
            Self::Locked => write!(f, "vault: Windows does not give the key back"),
            Self::Damaged => write!(f, "vault: the file is damaged"),
            Self::Newer => write!(f, "vault: the file is from a newer Fang"),
            Self::Missing => write!(f, "vault: no such entry"),
            Self::NotAllowed => write!(f, "vault: not for this site"),
            Self::TooLarge => write!(f, "vault: too large"),
            Self::Crypto => write!(f, "vault: encryption failed"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// No password is this long, and a page could send anything.
const MAX_SECRET: usize = 64 << 10;
const MAX_ABOUT: usize = 16 << 10;

/// An entry without its secret.
struct Entry {
    id: Id,
    kind: Kind,
    site: String,
    /// What the kind needs besides, in its own format.
    about: Zeroizing<Vec<u8>>,
}

/// The open vault of a profile.
pub struct Vault {
    dir: PathBuf,
    /// `None` until something is written for the first time.
    key: Option<Key>,
    next: Id,
    entries: Vec<(Entry, Sealed)>,
    /// Entries that could not be read. They stay in the file as they are.
    unreadable: Vec<Record>,
    changed: bool,
}

/// Opens the vault, reads something from it and closes it. A profile without a vault has an
/// empty one, and nothing is written.
pub fn read<T>(dir: &Path, read: impl FnOnce(&Vault) -> Result<T>) -> Result<T> {
    read(&Vault::open(dir)?)
}

/// Opens the vault, changes it and writes it back, all or nothing. Only the process that has the
/// profile may do this.
pub fn change<T>(dir: &Path, change: impl FnOnce(&mut Vault) -> Result<T>) -> Result<T> {
    let mut vault = Vault::open(dir)?;
    let answer = change(&mut vault)?;
    vault.save()?;
    Ok(answer)
}

/// Deletes everything, also the key: what is left of old files on the disk cannot be read any
/// more. It also works if the vault cannot be opened.
pub fn erase(dir: &Path) -> Result<()> {
    key::delete(dir)?;
    file::delete(dir)
}

impl Vault {
    fn open(dir: &Path) -> Result<Self> {
        let mut vault = Self {
            dir: dir.to_owned(),
            key: key::load(dir)?,
            next: 1,
            entries: Vec::new(),
            unreadable: Vec::new(),
            changed: false,
        };
        let Some(content) = file::load(dir)? else {
            return Ok(vault);
        };
        vault.next = content.next.max(1);
        if content.records.is_empty() {
            return Ok(vault);
        }
        let key = vault.key.as_ref().ok_or(Error::Locked)?;
        for record in content.records {
            match open_entry(key, &record) {
                Some(entry) => vault.entries.push((entry, record.secret)),
                None => vault.unreadable.push(record),
            }
        }
        // All of them means that this key belongs to another file.
        if vault.entries.is_empty() {
            return Err(Error::Locked);
        }
        Ok(vault)
    }

    /// How many entries are damaged, or from a newer Fang.
    pub fn unreadable(&self) -> usize {
        self.unreadable.len()
    }

    fn of(&self, kind: Kind) -> impl Iterator<Item = &Entry> {
        let entries = self.entries.iter().map(|(entry, _)| entry);
        entries.filter(move |entry| entry.kind == kind)
    }

    fn find(&self, kind: Kind, id: Id) -> Result<&(Entry, Sealed)> {
        let mut entries = self.entries.iter();
        let found = entries.find(|(entry, _)| entry.id == id && entry.kind == kind);
        found.ok_or(Error::Missing)
    }

    fn secret(&self, kind: Kind, id: Id) -> Result<Zeroizing<Vec<u8>>> {
        let (entry, sealed) = self.find(kind, id)?;
        let key = self.key.as_ref().ok_or(Error::Locked)?;
        key.open(sealed, &entry.bound()).ok_or(Error::Damaged)
    }

    /// Adds an entry, or replaces the one with this number.
    fn put(
        &mut self,
        id: Option<Id>,
        kind: Kind,
        site: &str,
        about: Zeroizing<Vec<u8>>,
        secret: &[u8],
    ) -> Result<Id> {
        if site.len() + about.len() > MAX_ABOUT || secret.len() > MAX_SECRET {
            return Err(Error::TooLarge);
        }
        let place = match id {
            Some(id) => {
                let mut entries = self.entries.iter();
                let place = entries.position(|(entry, _)| entry.id == id && entry.kind == kind);
                Some(place.ok_or(Error::Missing)?)
            }
            None => None,
        };
        let entry = Entry {
            id: id.unwrap_or(self.next),
            kind,
            site: site.to_owned(),
            about,
        };
        let sealed = self.key()?.seal(secret, &entry.bound())?;
        let id = entry.id;
        match place {
            Some(place) => self.entries[place] = (entry, sealed),
            None => {
                self.entries.push((entry, sealed));
                self.next += 1;
            }
        }
        self.changed = true;
        Ok(id)
    }

    /// Changes what is known about an entry, but not its site or its secret.
    fn set_about(&mut self, kind: Kind, id: Id, about: Zeroizing<Vec<u8>>) -> Result<()> {
        let mut entries = self.entries.iter_mut();
        let found = entries.find(|(entry, _)| entry.id == id && entry.kind == kind);
        found.ok_or(Error::Missing)?.0.about = about;
        self.changed = true;
        Ok(())
    }

    /// Deletes an entry of any kind. Its number can be gone already.
    pub fn remove(&mut self, id: Id) {
        let before = self.entries.len();
        self.entries.retain(|(entry, _)| entry.id != id);
        self.changed |= self.entries.len() != before;
    }

    fn key(&mut self) -> Result<&Key> {
        if self.key.is_none() {
            self.key = Some(key::create(&self.dir)?);
        }
        self.key.as_ref().ok_or(Error::Crypto)
    }

    fn save(&mut self) -> Result<()> {
        if !self.changed {
            return Ok(());
        }
        let key = self.key.as_ref().ok_or(Error::Crypto)?;
        let mut records = Vec::with_capacity(self.entries.len() + self.unreadable.len());
        for (entry, secret) in &self.entries {
            records.push(Record {
                id: entry.id,
                kind: entry.kind as u8,
                about: key.seal(
                    &entry.plain_about(),
                    &about_bound(entry.id, entry.kind as u8),
                )?,
                secret: secret.clone(),
            });
        }
        records.extend(self.unreadable.iter().cloned());
        file::store(&self.dir, self.next, &records)?;
        self.changed = false;
        Ok(())
    }
}

/// What the first part of an entry is bound to.
fn about_bound(id: Id, kind: u8) -> Vec<u8> {
    let mut bound = b"fang entry 1\0about\0".to_vec();
    bound.push(kind);
    bound.extend(id.to_le_bytes());
    bound
}

impl Entry {
    /// What the secret is bound to. The site has any length, so it is the last one.
    fn bound(&self) -> Vec<u8> {
        let mut bound = b"fang entry 1\0secret\0".to_vec();
        bound.push(self.kind as u8);
        bound.extend(self.id.to_le_bytes());
        bound.extend(self.site.as_bytes());
        bound
    }

    fn plain_about(&self) -> Zeroizing<Vec<u8>> {
        bytes::join(&[self.site.as_bytes(), &self.about])
    }
}

/// `None` if it is damaged, moved, encrypted with another key or of an unknown kind.
fn open_entry(key: &Key, record: &Record) -> Option<Entry> {
    let kind = match record.kind {
        1 => Kind::Password,
        2 => Kind::Never,
        _ => return None,
    };
    let plain = key.open(&record.about, &about_bound(record.id, record.kind))?;
    let mut reader = bytes::Reader(&plain);
    let site = reader.text()?.to_owned();
    let about = Zeroizing::new(reader.bytes()?.to_vec());
    Some(Entry {
        id: record.id,
        kind,
        site,
        about,
    })
}
