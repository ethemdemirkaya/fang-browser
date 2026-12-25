//! Everything a profile remembers, in one SQLite file: history, bookmarks, settings, session,
//! downloads, cookies and choices per site.
//!
//! Passwords do not belong here. Addresses are stored without a user name and password.
//!
//! # Deleting
//! Deleted rows must be gone from the disk too, which takes three steps:
//! 1. `secure_delete` makes SQLite write zeros over deleted rows, not only mark them as free.
//! 2. In WAL mode changes go to a second file, `fang.db-wal`, first. The old rows stay in the
//!    main file, and older copies stay in the WAL, until the WAL is written back. So every
//!    delete ends with a checkpoint that also cuts the WAL to zero bytes.
//! 3. [`Store::clear`] also shrinks the file and removes damaged files that were set aside.
//!
//! What the file system or an SSD keeps of overwritten blocks is outside our control; only disk
//! encryption helps against that.

mod areas;
mod bookmarks;
mod cookies;
mod downloads;
mod fold;
mod history;
mod hsts;
mod icons;
mod netscape;
mod schema;
mod search;
mod session;
mod settings;
mod sites;
mod suggest;

pub use areas::{AreaChange, AreaLimits, Areas};
pub use bookmarks::{Bookmark, Folder, OTHER, TOOLBAR};
pub use cookies::{Cookie, SameSite};
pub use downloads::{Download, DownloadState, NewDownload};
pub use fold::{fold, fold_address, words};
pub use history::Visit;
pub use hsts::SecureHost;
pub use icons::icon_site;
pub use search::{BUILT_IN_ENGINES, Engines, SearchEngine};
pub use session::{LastSession, Tab, Window};
pub use settings::{Key, Value, keys};
pub use sites::{Decision, Permission};
pub use suggest::{Suggestion, TopSite};

use rusqlite::{Connection, ErrorCode, OpenFlags, config::DbConfig};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{fmt, fs, io};
use url::Url;

/// Milliseconds since 1970, UTC.
pub type Time = i64;

pub fn now() -> Time {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_millis() as Time)
}

const FILE: &str = "fang.db";
/// For every connection to the file. 256 KB of cache instead of 2 MB: Windows caches the file
/// anyway. Temporary data stays in memory, so that history never ends up in %TEMP%.
const PRAGMAS: &str = "PRAGMA cache_size = -256;
     PRAGMA mmap_size = 0;
     PRAGMA temp_store = MEMORY;
     PRAGMA journal_mode = WAL;
     PRAGMA synchronous = NORMAL;
     PRAGMA wal_autocheckpoint = 250;";
const BROKEN: &str = "fang.db.broken-";
/// Longer titles are cut. A page can set a title of any length.
const MAX_TITLE: usize = 1000;
/// Longer addresses are not remembered; they are almost always data, not places.
const MAX_URL: usize = 8 << 10;

#[derive(Debug)]
pub enum Error {
    Sqlite(rusqlite::Error),
    Io(io::Error),
    /// The file was written by a newer Fang. It is left alone.
    NewerVersion(i32),
    /// Deleted, but another window still reads old data, so traces are still on the disk.
    /// The next delete, or closing the last window, removes them.
    NotYetErased,
    /// The call itself makes no sense; the text says why.
    Invalid(&'static str),
}

impl Error {
    /// True when the file is damaged. Call [`Store::reset`] then.
    pub fn is_corrupt(&self) -> bool {
        match self {
            Self::Sqlite(rusqlite::Error::SqliteFailure(error, _)) => matches!(
                error.code,
                ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase
            ),
            // Values of a kind that we never write.
            Self::Sqlite(error) => matches!(
                error,
                rusqlite::Error::InvalidColumnType(..)
                    | rusqlite::Error::FromSqlConversionFailure(..)
                    | rusqlite::Error::IntegralValueOutOfRange(..)
            ),
            _ => false,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Sqlite(error) => write!(f, "database: {error}"),
            Self::Io(error) => write!(f, "profile folder: {error}"),
            Self::NewerVersion(version) => {
                write!(f, "profile is from a newer Fang (version {version})")
            }
            Self::NotYetErased => write!(f, "deleted, but traces are still in use elsewhere"),
            Self::Invalid(reason) => write!(f, "{reason}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// The folder of a profile: `%LOCALAPPDATA%\Fang\<profile>`. `None` if the name is not a plain
/// folder name.
pub fn profile_dir(profile: &str) -> Option<PathBuf> {
    let plain = !profile.is_empty()
        && profile.len() <= 64
        && profile
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        && profile.trim() == profile;
    if !plain {
        return None;
    }
    let base = std::env::var_os("LOCALAPPDATA").filter(|base| !base.is_empty())?;
    Some(Path::new(&base).join("Fang").join(profile))
}

/// The database of one profile, or of the private windows.
pub struct Store {
    db: Connection,
    /// `None` for a private store.
    dir: Option<PathBuf>,
    /// Changes when another connection writes to the file.
    version: i64,
}

pub struct Opened {
    pub store: Store,
    /// Where the old file went, if it was damaged and a fresh one was started. Tell the user.
    pub moved_aside: Option<PathBuf>,
}

/// What [`Store::clear`] removes.
#[derive(Debug, Clone, Copy, Default)]
pub struct Clear {
    /// Visits with the icons of their sites, and the saved session, which also lists pages. Save
    /// the session again after this.
    pub history: bool,
    /// The list, not the files.
    pub downloads: bool,
    /// Permissions, shields, settings and zoom of sites.
    pub sites: bool,
    pub cookies: bool,
}

impl Store {
    /// Opens the database in `dir`, normally from [`profile_dir`], and creates it if needed.
    pub fn open(dir: &Path) -> Result<Opened> {
        fs::create_dir_all(dir)?;
        match Self::open_file(dir) {
            Ok(store) => Ok(Opened {
                store,
                moved_aside: None,
            }),
            Err(error) if error.is_corrupt() => Self::start_fresh(dir),
            Err(error) => Err(error),
        }
    }

    /// A store for private windows. It lives in memory only and is gone when dropped.
    ///
    /// It starts empty, see [`Self::adopt`]. Bookmarks stay in the store of the profile.
    pub fn private() -> Result<Self> {
        let db = Connection::open_in_memory()?;
        // Without this, large sorts would go to a temporary file.
        db.execute_batch("PRAGMA temp_store = MEMORY; PRAGMA journal_mode = MEMORY;")?;
        Self::prepare(db, None)
    }

    /// Opens the database of a profile that another process may be using, for a moment. A
    /// private window reads and changes bookmarks and settings with it. The file must exist and
    /// have the same version, and it is never repaired or replaced: that is up to the process
    /// that has the profile.
    pub fn visit(dir: &Path) -> Result<Self> {
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let db = Connection::open_with_flags(dir.join(FILE), flags)?;
        db.busy_timeout(Duration::from_secs(2))?;
        if !schema::is_current(schema::check_version(&db)?) {
            return Err(Error::Invalid("the profile is from an older Fang"));
        }
        db.execute_batch(PRAGMAS)?;
        Self::protected(db, Some(dir.to_owned()))
    }

    /// Takes over settings, search engines and the choices per site from the store of the
    /// profile. Nothing that tells about the session, and no history or cookies.
    pub fn adopt(&mut self, profile: &Self) -> Result<()> {
        let change = self.db.transaction()?;
        settings::copy(&profile.db, &change)?;
        search::copy(&profile.db, &change)?;
        sites::copy(&profile.db, &change)?;
        change.commit()?;
        Ok(())
    }

    /// Whether another process has changed the file since the last question.
    pub fn changed_elsewhere(&mut self) -> Result<bool> {
        let version = data_version(&self.db)?;
        Ok(std::mem::replace(&mut self.version, version) != version)
    }

    pub fn is_private(&self) -> bool {
        self.dir.is_none()
    }

    /// Sets a damaged database aside and starts a new one, for an [`Error::is_corrupt`] that
    /// comes up while the store is in use.
    pub fn reset(self) -> Result<Opened> {
        let Some(dir) = self.dir.clone() else {
            return Ok(Opened {
                store: Self::private()?,
                moved_aside: None,
            });
        };
        drop(self);
        Self::start_fresh(&dir)
    }

    fn open_file(dir: &Path) -> Result<Self> {
        let path = dir.join(FILE);
        // The last window to close removes this file, so it means that Fang or Windows crashed.
        let crashed = side_file(&path, "-wal").exists();
        let db = Connection::open(&path)?;
        db.busy_timeout(Duration::from_secs(2))?;
        // Not even the WAL of a newer version is written back.
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
        let version = schema::check_version(&db)?;
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, false)?;
        if version == 0 {
            // Has an effect on an empty file only, but would write to any other one too.
            db.execute_batch("PRAGMA auto_vacuum = INCREMENTAL")?;
        }
        db.execute_batch(PRAGMAS)?;
        if crashed {
            // Reads the whole file, so it is not done at every start.
            let state: String = db.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
            if state != "ok" {
                return Err(corrupt());
            }
        }
        Self::prepare(db, Some(dir.to_owned()))
    }

    fn prepare(db: Connection, dir: Option<PathBuf>) -> Result<Self> {
        let mut store = Self::protected(db, dir)?;
        schema::migrate(&mut store.db)?;
        Ok(store)
    }

    fn protected(db: Connection, dir: Option<PathBuf>) -> Result<Self> {
        db.execute_batch(
            "PRAGMA foreign_keys = ON; PRAGMA secure_delete = ON; PRAGMA cell_size_check = ON;",
        )?;
        // The file may be damaged on purpose: do not let its schema do anything special.
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
        let version = data_version(&db)?;
        Ok(Self { db, dir, version })
    }

    fn start_fresh(dir: &Path) -> Result<Opened> {
        // Only the latest damaged file is kept. It still holds history.
        remove_broken(dir)?;
        let path = dir.join(FILE);
        let aside = dir.join(format!("{BROKEN}{}", now()));
        fs::rename(&path, &aside)?;
        // SQLite finds the WAL by name, so the pair stays readable for a repair tool.
        rename_if_there(&side_file(&path, "-wal"), &side_file(&aside, "-wal"))?;
        remove_if_there(&side_file(&path, "-shm"))?;
        Ok(Opened {
            store: Self::open_file(dir)?,
            moved_aside: Some(aside),
        })
    }

    /// Deletes browsing data of a time range for good, and gives the free space back.
    pub fn clear(&mut self, what: Clear, range: Range<Time>) -> Result<()> {
        let change = self.db.transaction()?;
        if what.history {
            history::delete_range(&change, &range)?;
            session::delete(&change)?;
        }
        if what.downloads {
            change.execute(
                "DELETE FROM downloads WHERE started >= ?1 AND started < ?2",
                (range.start, range.end),
            )?;
        }
        if what.sites {
            change.execute(
                "DELETE FROM sites WHERE changed >= ?1 AND changed < ?2",
                (range.start, range.end),
            )?;
        }
        if what.cookies {
            cookies::delete_range(&change, &range)?;
        }
        if what.history || what.cookies {
            hsts::delete_range(&change, &range)?;
        }
        change.commit()?;
        if let Some(dir) = &self.dir {
            remove_broken(dir)?;
        }
        // A full VACUUM would need as much memory as the file is large. This one frees a page
        // per step, so it must run to its end.
        let mut shrink = self.db.prepare("PRAGMA incremental_vacuum")?;
        let mut steps = shrink.query([])?;
        while steps.next()?.is_some() {}
        drop(steps);
        drop(shrink);
        self.erase()
    }

    /// Writes the WAL back and empties it. Must follow every delete of personal data.
    fn erase(&self) -> Result<()> {
        if self.is_private() {
            return Ok(());
        }
        let busy: bool = self
            .db
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
        if busy {
            return Err(Error::NotYetErased);
        }
        Ok(())
    }
}

fn data_version(db: &Connection) -> rusqlite::Result<i64> {
    db.query_row("PRAGMA data_version", [], |row| row.get(0))
}

fn corrupt() -> Error {
    let code = rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT);
    Error::Sqlite(rusqlite::Error::SqliteFailure(code, None))
}

fn side_file(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn ignore_missing(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn rename_if_there(from: &Path, to: &Path) -> io::Result<()> {
    ignore_missing(fs::rename(from, to))
}

fn remove_if_there(path: &Path) -> io::Result<()> {
    ignore_missing(fs::remove_file(path))
}

fn remove_broken(dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(BROKEN) {
            remove_if_there(&entry.path())?;
        }
    }
    Ok(())
}

/// The address as it may be stored: without user name and password.
fn clean_url(address: &str) -> String {
    match Url::parse(address) {
        Ok(mut url) if !url.username().is_empty() || url.password().is_some() => {
            // Both only fail for addresses without a host, which have neither.
            let _ = url.set_username("");
            let _ = url.set_password(None);
            url.into()
        }
        _ => address.to_owned(),
    }
}

fn clean_title(title: &str) -> String {
    let title: String = title.trim().chars().take(MAX_TITLE).collect();
    title.replace(char::is_control, " ")
}
