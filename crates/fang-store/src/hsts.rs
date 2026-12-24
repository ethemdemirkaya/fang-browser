use crate::{Result, Store, Time};
use rusqlite::Transaction;
use std::ops::Range;

/// A host that only wants secure connections. Times are in seconds since 1970.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecureHost {
    pub host: String,
    pub subdomains: bool,
    pub expires: i64,
    pub created: i64,
}

/// The list tells which sites were visited, so it goes with the history and the cookies.
pub fn delete_range(change: &Transaction, range: &Range<Time>) -> Result<()> {
    change.execute(
        "DELETE FROM secure_hosts WHERE created >= ?1 / 1000 AND created < ?2 / 1000 + 1",
        (range.start, range.end),
    )?;
    Ok(())
}

impl Store {
    pub fn secure_hosts(&self) -> Result<Vec<SecureHost>> {
        let mut query = self.db.prepare(
            "SELECT host, subdomains, expires, created FROM secure_hosts ORDER BY expires, host",
        )?;
        let rows = query.query_map([], |row| {
            Ok(SecureHost {
                host: row.get(0)?,
                subdomains: row.get(1)?,
                expires: row.get(2)?,
                created: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Makes the stored hosts the same as these.
    pub fn save_secure_hosts(&mut self, mut hosts: Vec<SecureHost>) -> Result<()> {
        let order =
            |a: &SecureHost, b: &SecureHost| (a.expires, &a.host).cmp(&(b.expires, &b.host));
        hosts.sort_by(order);
        // Most of the time nothing is new, and then the disk can rest.
        if hosts == self.secure_hosts()? {
            return Ok(());
        }
        let change = self.db.transaction()?;
        change.execute("DELETE FROM secure_hosts", [])?;
        let mut insert = change.prepare(
            "INSERT OR REPLACE INTO secure_hosts (host, subdomains, expires, created)
             VALUES (?1, ?2, ?3, ?4)",
        )?;
        for host in hosts {
            insert.execute((host.host, host.subdomains, host.expires, host.created))?;
        }
        drop(insert);
        Ok(change.commit()?)
    }
}
