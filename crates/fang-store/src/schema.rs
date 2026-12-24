use crate::{Error, Result, corrupt};
use rusqlite::Connection;

/// One step per version. Never change a step that was released; add a new one.
///
/// `address` and `search` hold folded text (see `fold.rs`), so that searching needs no work on
/// the stored side.
const MIGRATIONS: &[&str] = &["
    CREATE TABLE pages (
        id INTEGER PRIMARY KEY,
        url TEXT NOT NULL UNIQUE,
        title TEXT NOT NULL,
        address TEXT NOT NULL,
        search TEXT NOT NULL,
        visits INTEGER NOT NULL,
        typed INTEGER NOT NULL,
        last_visit INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE visits (
        id INTEGER PRIMARY KEY,
        page INTEGER NOT NULL REFERENCES pages ON DELETE CASCADE,
        time INTEGER NOT NULL,
        typed INTEGER NOT NULL
    ) STRICT;
    CREATE INDEX visits_time ON visits (time);
    CREATE INDEX visits_page ON visits (page);

    CREATE TABLE bookmarks (
        id INTEGER PRIMARY KEY,
        parent INTEGER REFERENCES bookmarks ON DELETE CASCADE,
        position INTEGER NOT NULL,
        title TEXT NOT NULL,
        url TEXT,
        address TEXT NOT NULL,
        search TEXT NOT NULL,
        added INTEGER NOT NULL
    ) STRICT;
    CREATE INDEX bookmarks_parent ON bookmarks (parent, position);
    CREATE INDEX bookmarks_url ON bookmarks (url);
    INSERT INTO bookmarks VALUES (1, NULL, 0, '', NULL, '', '', 0), (2, NULL, 1, '', NULL, '', '', 0);

    CREATE TABLE settings (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    ) STRICT, WITHOUT ROWID;
    CREATE TABLE engines (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL,
        keyword TEXT NOT NULL UNIQUE,
        url TEXT NOT NULL
    ) STRICT;

    CREATE TABLE windows (
        id INTEGER PRIMARY KEY,
        active INTEGER NOT NULL,
        x INTEGER NOT NULL,
        y INTEGER NOT NULL,
        width INTEGER NOT NULL,
        height INTEGER NOT NULL,
        maximized INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE tabs (
        window INTEGER NOT NULL REFERENCES windows ON DELETE CASCADE,
        position INTEGER NOT NULL,
        url TEXT NOT NULL,
        title TEXT NOT NULL,
        scroll REAL NOT NULL,
        pinned INTEGER NOT NULL,
        PRIMARY KEY (window, position)
    ) STRICT, WITHOUT ROWID;

    CREATE TABLE downloads (
        id INTEGER PRIMARY KEY,
        url TEXT NOT NULL,
        path TEXT NOT NULL,
        state INTEGER NOT NULL,
        received INTEGER NOT NULL,
        total INTEGER,
        started INTEGER NOT NULL,
        validator TEXT NOT NULL
    ) STRICT;

    CREATE TABLE sites (
        site TEXT NOT NULL,
        name TEXT NOT NULL,
        value TEXT NOT NULL,
        changed INTEGER NOT NULL,
        PRIMARY KEY (site, name)
    ) STRICT, WITHOUT ROWID;
", "
    CREATE TABLE cookies (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL,
        value TEXT NOT NULL,
        domain TEXT NOT NULL,
        host_only INTEGER NOT NULL,
        path TEXT NOT NULL,
        secure INTEGER NOT NULL,
        http_only INTEGER NOT NULL,
        same_site INTEGER NOT NULL,
        expires INTEGER NOT NULL,
        created INTEGER NOT NULL,
        partition TEXT
    ) STRICT;
", "
    CREATE TABLE icons (
        site TEXT PRIMARY KEY,
        image BLOB NOT NULL,
        changed INTEGER NOT NULL
    ) STRICT;
", "
    CREATE TABLE secure_hosts (
        host TEXT PRIMARY KEY,
        subdomains INTEGER NOT NULL,
        expires INTEGER NOT NULL,
        created INTEGER NOT NULL
    ) STRICT, WITHOUT ROWID;
", "
    ALTER TABLE downloads ADD COLUMN source TEXT NOT NULL DEFAULT '';
    ALTER TABLE downloads ADD COLUMN once INTEGER NOT NULL DEFAULT 0;
"];

/// The version of the file, or an error if it is newer than this program.
pub fn check_version(db: &Connection) -> Result<usize> {
    let version: i32 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    match usize::try_from(version) {
        Ok(done) if done > MIGRATIONS.len() => Err(Error::NewerVersion(version)),
        Ok(done) => Ok(done),
        Err(_) => Err(corrupt()),
    }
}

pub fn is_current(version: usize) -> bool {
    version == MIGRATIONS.len()
}

pub fn migrate(db: &mut Connection) -> Result<()> {
    // Taking the write lock first keeps two starting processes from both doing the work.
    let change = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let done = check_version(&change)?;
    for step in &MIGRATIONS[done..] {
        change.execute_batch(step)?;
    }
    change.pragma_update(None, "user_version", MIGRATIONS.len() as i32)?;
    // Both or nothing: a crash in the middle leaves the old version in place.
    change.commit()?;
    Ok(())
}
