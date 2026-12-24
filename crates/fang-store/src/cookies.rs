use crate::{Result, Store, Time};
use rusqlite::{Row, Transaction};
use std::collections::HashSet;
use std::ops::Range;

/// A cookie that outlives the session. Times are in seconds since 1970, as in the network code.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub host_only: bool,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: SameSite,
    pub expires: i64,
    pub created: i64,
    /// The site in whose pages a third party set this.
    pub partition: Option<String>,
}

/// The numbers are stored; do not change them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SameSite {
    None = 0,
    Lax = 1,
    Strict = 2,
}

fn read(row: &Row) -> rusqlite::Result<(i64, Cookie)> {
    let cookie = Cookie {
        name: row.get(1)?,
        value: row.get(2)?,
        domain: row.get(3)?,
        host_only: row.get(4)?,
        path: row.get(5)?,
        secure: row.get(6)?,
        http_only: row.get(7)?,
        same_site: match row.get(8)? {
            0 => SameSite::None,
            1 => SameSite::Lax,
            _ => SameSite::Strict,
        },
        expires: row.get(9)?,
        created: row.get(10)?,
        partition: row.get(11)?,
    };
    Ok((row.get(0)?, cookie))
}

const ALL: &str = "SELECT id, name, value, domain, host_only, path, secure, http_only, same_site,
    expires, created, partition FROM cookies ORDER BY id";

pub fn delete_range(change: &Transaction, range: &Range<Time>) -> Result<()> {
    change.execute(
        "DELETE FROM cookies WHERE created >= ?1 / 1000 AND created < ?2 / 1000 + 1",
        (range.start, range.end),
    )?;
    Ok(())
}

impl Store {
    pub fn cookies(&self) -> Result<Vec<Cookie>> {
        let mut query = self.db.prepare(ALL)?;
        let rows = query.query_map([], |row| Ok(read(row)?.1))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Makes the stored cookies the same as these. Only the differences are written.
    ///
    /// The old value of a changed cookie can stay on the disk until [`Self::clear`] or the end
    /// of the session.
    pub fn save_cookies(&mut self, cookies: Vec<Cookie>) -> Result<()> {
        let change = self.db.transaction()?;
        let mut new: HashSet<Cookie> = cookies.into_iter().collect();
        let old: Vec<(i64, Cookie)> = change
            .prepare(ALL)?
            .query_map([], read)?
            .collect::<rusqlite::Result<_>>()?;
        for (id, cookie) in old {
            if !new.remove(&cookie) {
                change.execute("DELETE FROM cookies WHERE id = ?1", [id])?;
            }
        }
        let mut insert = change.prepare(
            "INSERT INTO cookies (name, value, domain, host_only, path, secure, http_only,
                same_site, expires, created, partition)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        )?;
        for cookie in new {
            insert.execute((
                cookie.name,
                cookie.value,
                cookie.domain,
                cookie.host_only,
                cookie.path,
                cookie.secure,
                cookie.http_only,
                cookie.same_site as i64,
                cookie.expires,
                cookie.created,
                cookie.partition,
            ))?;
        }
        drop(insert);
        Ok(change.commit()?)
    }
}
