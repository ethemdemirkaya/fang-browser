//! What scripts of sites keep in `localStorage`. It has a file of its own, because sites can
//! write a lot, and nothing of that may slow down or damage the profile.

use crate::{Error, PRAGMAS, Result, Time, now, remove_if_there, side_file};
use rusqlite::config::DbConfig;
use rusqlite::{Connection, OptionalExtension, params};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const FILE: &str = "storage.db";
/// The version of the table. A file of any other version is started again.
const VERSION: i32 = 1;

/// Names and values. They are text of scripts, but not always valid UTF-8.
pub type Pairs = Vec<(Vec<u8>, Vec<u8>)>;

/// The most that is kept, in bytes of names and values.
#[derive(Clone, Copy, Debug)]
pub struct AreaLimits {
    pub origin: usize,
    /// All origins of a site together, so that a site cannot fill the disk with subdomains.
    pub site: usize,
}

/// One change. Without a name everything goes, and without a value the name goes.
pub type AreaChange<'a> = (Option<&'a [u8]>, Option<&'a [u8]>);

pub struct Areas {
    db: Connection,
    in_file: bool,
}

impl Areas {
    /// Whether a site has ever kept something in this profile.
    pub fn exist(dir: &Path) -> bool {
        dir.join(FILE).exists()
    }

    /// Opens the file of a profile. A damaged one is deleted, because sites can only expect
    /// that it stays for some time.
    pub fn open(dir: &Path) -> Result<Self> {
        let path = dir.join(FILE);
        match Self::open_file(&path) {
            Err(error) if error.is_corrupt() => {
                for file in [
                    side_file(&path, "-wal"),
                    side_file(&path, "-shm"),
                    path.clone(),
                ] {
                    remove_if_there(&file)?;
                }
                Self::open_file(&path)
            }
            result => result,
        }
    }

    fn open_file(path: &PathBuf) -> Result<Self> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(2))?;
        let version: i32 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version == 0 {
            db.execute_batch("PRAGMA auto_vacuum = INCREMENTAL")?;
        } else if version != VERSION {
            return Err(crate::corrupt());
        }
        db.execute_batch(PRAGMAS)?;
        Self::prepare(db, true)
    }

    /// For private windows: nothing goes to the disk.
    pub fn private() -> Result<Self> {
        let db = Connection::open_in_memory()?;
        db.execute_batch("PRAGMA temp_store = MEMORY; PRAGMA journal_mode = MEMORY;")?;
        Self::prepare(db, false)
    }

    fn prepare(db: Connection, in_file: bool) -> Result<Self> {
        db.execute_batch("PRAGMA secure_delete = ON; PRAGMA cell_size_check = ON;")?;
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
        db.execute_batch(&format!(
            "BEGIN IMMEDIATE;
             CREATE TABLE IF NOT EXISTS items (
                 site TEXT NOT NULL,
                 origin TEXT NOT NULL,
                 name BLOB NOT NULL,
                 value BLOB NOT NULL,
                 changed INTEGER NOT NULL,
                 UNIQUE (site, origin, name)
             ) STRICT;
             PRAGMA user_version = {VERSION};
             COMMIT;"
        ))?;
        Ok(Self { db, in_file })
    }

    /// Everything that an origin keeps on the pages of a site.
    pub fn read(&self, site: &str, origin: &str) -> Result<Pairs> {
        let text = "SELECT name, value FROM items WHERE site = ?1 AND origin = ?2";
        let mut find = self.db.prepare(text)?;
        let rows = find.query_map([site, origin], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Changes what an origin keeps. Returns `false`, and changes nothing, if it is too much.
    pub fn change<'a>(
        &mut self,
        (site, origin): (&str, &str),
        changes: impl IntoIterator<Item = AreaChange<'a>>,
        limits: AreaLimits,
    ) -> Result<bool> {
        let change = self.db.transaction()?;
        for step in changes {
            match step {
                (None, _) => {
                    let text = "DELETE FROM items WHERE site = ?1 AND origin = ?2";
                    change.prepare(text)?.execute([site, origin])?;
                }
                (Some(name), None) => {
                    let text = "DELETE FROM items WHERE site = ?1 AND origin = ?2 AND name = ?3";
                    let mut delete = change.prepare(text)?;
                    delete.execute(params![site, origin, name])?;
                }
                (Some(name), Some(value)) => {
                    let text = "INSERT INTO items (site, origin, name, value, changed)
                         VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (site, origin, name)
                         DO UPDATE SET value = excluded.value, changed = excluded.changed";
                    let mut add = change.prepare(text)?;
                    add.execute(params![site, origin, name, value, now()])?;
                }
            }
        }
        let text = "SELECT coalesce(sum(length(name) + length(value)), 0),
             coalesce(sum(CASE origin WHEN ?2 THEN length(name) + length(value) ELSE 0 END), 0)
             FROM items WHERE site = ?1";
        let (all, own): (i64, i64) = change
            .prepare(text)?
            .query_row([site, origin], |row| Ok((row.get(0)?, row.get(1)?)))?;
        if all > limits.site as i64 || own > limits.origin as i64 {
            return Ok(false);
        }
        change.commit()?;
        Ok(true)
    }

    /// The sites that keep something.
    pub fn sites(&self) -> Result<Vec<String>> {
        let mut find = self.db.prepare("SELECT DISTINCT site FROM items")?;
        let rows = find.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn has(&self, site: &str) -> Result<bool> {
        let text = "SELECT 1 FROM items WHERE site = ?1 LIMIT 1";
        let found = self.db.query_row(text, [site], |_| Ok(())).optional()?;
        Ok(found.is_some())
    }

    /// Deletes everything on the pages of a site, also from the disk.
    pub fn forget_site(&self, site: &str) -> Result<()> {
        if self
            .db
            .execute("DELETE FROM items WHERE site = ?1", [site])?
            == 0
        {
            return Ok(());
        }
        self.erase()
    }

    /// Deletes everything that was written since this time.
    pub fn forget(&self, since: Time) -> Result<()> {
        self.db
            .execute("DELETE FROM items WHERE changed >= ?1", [since])?;
        self.erase()
    }

    /// Without this, deleted values would stay in the file next to the database.
    fn erase(&self) -> Result<()> {
        let mut shrink = self.db.prepare("PRAGMA incremental_vacuum")?;
        let mut steps = shrink.query([])?;
        while steps.next()?.is_some() {}
        drop(steps);
        if !self.in_file {
            return Ok(());
        }
        let text = "PRAGMA wal_checkpoint(TRUNCATE)";
        match self.db.query_row(text, [], |row| row.get(0))? {
            true => Err(Error::NotYetErased),
            false => Ok(()),
        }
    }
}
