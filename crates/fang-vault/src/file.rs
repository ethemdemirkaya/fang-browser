//! The file `vault.bin`.
//!
//! `FANGVLT` and the version in one byte, the next free number in 8 bytes, how many entries
//! follow in 4 bytes, and then for every entry its number in 8 bytes, its kind in one byte, and
//! its two encrypted parts, each with its length in front. An encrypted part is the nonce, the
//! text and the tag. Numbers are little endian.
//!
//! The file is always written as a whole next to the old one, which it then replaces. A crash
//! leaves either the old or the new one.

use crate::bytes::Reader;
use crate::{Error, Id, Result};
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::Path;

const FILE: &str = "vault.bin";
const MAGIC: &[u8; 7] = b"FANGVLT";
const VERSION: u8 = 1;
/// More than a hundred thousand passwords.
const MAX_FILE: u64 = 64 << 20;

/// An encrypted part.
#[derive(Clone)]
pub struct Sealed(pub Vec<u8>);

#[derive(Clone)]
pub struct Record {
    pub id: Id,
    pub kind: u8,
    pub about: Sealed,
    pub secret: Sealed,
}

pub struct Content {
    pub next: Id,
    pub records: Vec<Record>,
}

/// `None` if there is no file yet.
pub fn load(dir: &Path) -> Result<Option<Content>> {
    let Some(bytes) = load_bytes(&dir.join(FILE), MAX_FILE)? else {
        return Ok(None);
    };
    let rest = bytes.strip_prefix(MAGIC).ok_or(Error::Damaged)?;
    match rest.first() {
        Some(&VERSION) => {}
        Some(version) if *version > VERSION => return Err(Error::Newer),
        _ => return Err(Error::Damaged),
    }
    read(&mut Reader(&rest[1..]))
        .ok_or(Error::Damaged)
        .map(Some)
}

fn read(reader: &mut Reader) -> Option<Content> {
    let next = reader.long()?;
    let count = reader.number()?;
    // Nothing is reserved for the number of entries, because the file can lie.
    let mut records = Vec::new();
    for _ in 0..count {
        records.push(Record {
            id: reader.long()?,
            kind: reader.take(1)?[0],
            about: Sealed(reader.bytes()?.to_vec()),
            secret: Sealed(reader.bytes()?.to_vec()),
        });
    }
    reader.0.is_empty().then_some(Content { next, records })
}

pub fn store(dir: &Path, next: Id, records: &[Record]) -> Result<()> {
    let mut bytes = MAGIC.to_vec();
    bytes.push(VERSION);
    bytes.extend(next.to_le_bytes());
    bytes.extend((records.len() as u32).to_le_bytes());
    for record in records {
        bytes.extend(record.id.to_le_bytes());
        bytes.push(record.kind);
        for part in [&record.about, &record.secret] {
            bytes.extend((part.0.len() as u32).to_le_bytes());
            bytes.extend(&part.0);
        }
    }
    if bytes.len() as u64 > MAX_FILE {
        return Err(Error::TooLarge);
    }
    replace(&dir.join(FILE), &bytes)
}

pub fn delete(dir: &Path) -> Result<()> {
    delete_file(&dir.join(FILE))
}

pub fn load_bytes(path: &Path, limit: u64) -> Result<Option<Vec<u8>>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(Error::TooLarge);
    }
    Ok(Some(bytes))
}

/// Writes a file in one step. The bytes are encrypted already.
pub fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    let new = path.with_extension("new");
    let mut file = File::create(&new)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    // A virus scanner or a private window can look at the old file for a moment.
    let mut tries = 0;
    while let Err(error) = fs::rename(&new, path) {
        tries += 1;
        if tries > 20 || error.kind() != ErrorKind::PermissionDenied {
            let _ = fs::remove_file(&new);
            return Err(error.into());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Ok(())
}

pub fn delete_file(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}
