use crate::{Result, Store, Time, clean_url};
use rusqlite::types::{Assign, FromSql, FromSqlError, FromSqlResult, ToSql, ValueRef};
use std::path::{Path, PathBuf};

/// The numbers are stored; do not change them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadState {
    Running = 0,
    Paused = 1,
    Done = 2,
    Failed = 3,
    Canceled = 4,
    /// Fang was closed while it was running. It can be resumed like a paused one.
    Interrupted = 5,
    /// Complete, but the person has not decided yet whether to keep a dangerous file.
    Asks = 6,
}

impl ToSql for DownloadState {
    fn to_sql(&self, place: Assign<'_>) -> rusqlite::Result<()> {
        (*self as i64).to_sql(place)
    }
}

impl FromSql for DownloadState {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        Ok(match value.as_i64()? {
            0 => Self::Running,
            1 => Self::Paused,
            2 => Self::Done,
            3 => Self::Failed,
            4 => Self::Canceled,
            5 => Self::Interrupted,
            6 => Self::Asks,
            other => return Err(FromSqlError::OutOfRange(other)),
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct NewDownload<'a> {
    pub url: &'a str,
    pub path: &'a Path,
    pub total: Option<u64>,
    pub started: Time,
    /// `ETag` or `Last-Modified` of the answer, to see if the file changed before resuming.
    pub validator: &'a str,
    /// The page with the link, or nothing.
    pub source: &'a str,
    /// It was the answer to a form, so it cannot be asked for again.
    pub once: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Download {
    pub id: i64,
    pub url: String,
    pub path: PathBuf,
    pub state: DownloadState,
    pub received: u64,
    /// Size of the file, if the server said it.
    pub total: Option<u64>,
    pub started: Time,
    pub validator: String,
    pub source: String,
    pub once: bool,
}

/// SQLite numbers are signed.
fn stored(bytes: u64) -> i64 {
    i64::try_from(bytes).unwrap_or(i64::MAX)
}

impl Store {
    pub fn add_download(&mut self, new: &NewDownload) -> Result<i64> {
        self.db.execute(
            "INSERT INTO downloads (url, path, state, received, total, started, validator, source, once)
             VALUES (?1, ?2, ?3, 0, ?4, ?5, ?6, ?7, ?8)",
            (
                clean_url(new.url),
                new.path.to_string_lossy(),
                DownloadState::Running,
                new.total.map(stored),
                new.started,
                new.validator,
                clean_url(new.source),
                new.once,
            ),
        )?;
        Ok(self.db.last_insert_rowid())
    }

    /// Saves what can change. The server can say something new when a download goes on.
    pub fn update_download(&mut self, download: &Download) -> Result<()> {
        self.db.execute(
            "UPDATE downloads SET path = ?2, state = ?3, received = ?4, total = ?5, validator = ?6
             WHERE id = ?1",
            (
                download.id,
                download.path.to_string_lossy(),
                download.state,
                stored(download.received),
                download.total.map(stored),
                &download.validator,
            ),
        )?;
        Ok(())
    }

    /// The newest first.
    pub fn downloads(&self) -> Result<Vec<Download>> {
        let mut query = self.db.prepare(
            "SELECT id, url, path, state, received, total, started, validator, source, once
             FROM downloads ORDER BY started DESC, id DESC",
        )?;
        let unsigned = |value: i64| u64::try_from(value).unwrap_or(0);
        let downloads = query.query_map([], |row| {
            Ok(Download {
                id: row.get(0)?,
                url: row.get(1)?,
                path: row.get::<_, String>(2)?.into(),
                state: row.get(3)?,
                received: unsigned(row.get(4)?),
                total: row.get::<_, Option<i64>>(5)?.map(unsigned),
                started: row.get(6)?,
                validator: row.get(7)?,
                source: row.get(8)?,
                once: row.get(9)?,
            })
        })?;
        Ok(downloads.collect::<rusqlite::Result<_>>()?)
    }

    /// Takes a download off the list. The file stays.
    pub fn remove_download(&mut self, id: i64) -> Result<()> {
        self.db
            .execute("DELETE FROM downloads WHERE id = ?1", [id])?;
        self.erase()
    }
}
