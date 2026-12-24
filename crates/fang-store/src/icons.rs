//! Small pictures of sites, so that lists can show them without asking the network.
//!
//! An icon tells which site was visited. So there is only one while the site is in the history
//! or the bookmarks, and every delete there ends with [`prune`].

use crate::fold::fold_address;
use crate::{Result, Store, Time, clean_url};
use rusqlite::{Connection, OptionalExtension};

/// More than anybody recognises. At about 2 KB each, the table stays below 2 MB.
const MAX_ICONS: i64 = 1000;
const MAX_SIZE: usize = 16 << 10;

/// The part of an address that shares one icon: the host without `www.`, and the port.
pub fn icon_site(url: &str) -> String {
    let mut address = fold_address(url);
    address.truncate(address.find('/').unwrap_or(address.len()));
    address
}

/// Deletes icons of sites that are neither in the history nor a bookmark any more.
pub fn prune(db: &Connection) -> Result<()> {
    db.execute(
        "DELETE FROM icons WHERE site NOT IN (
            SELECT substr(address, 1, instr(address || '/', '/') - 1) FROM pages
            UNION
            SELECT substr(address, 1, instr(address || '/', '/') - 1) FROM bookmarks
            WHERE url IS NOT NULL)",
        [],
    )?;
    Ok(())
}

impl Store {
    /// Remembers the icon of a page, if the page itself is remembered. The oldest icons make
    /// room for new ones.
    pub fn set_icon(&mut self, page: &str, image: &[u8], now: Time) -> Result<()> {
        if image.is_empty() || image.len() > MAX_SIZE {
            return Ok(());
        }
        let page = clean_url(page);
        let site = icon_site(&page);
        let change = self.db.transaction()?;
        change.execute(
            "INSERT INTO icons (site, image, changed)
             SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM pages WHERE url = ?4)
                OR EXISTS (SELECT 1 FROM bookmarks WHERE url = ?4)
             ON CONFLICT (site) DO UPDATE SET image = excluded.image, changed = excluded.changed",
            (&site, image, now, &page),
        )?;
        change.execute(
            "DELETE FROM icons WHERE site IN (
                SELECT site FROM icons ORDER BY changed DESC LIMIT -1 OFFSET ?1)",
            [MAX_ICONS],
        )?;
        Ok(change.commit()?)
    }

    /// The icon for a value of [`icon_site`].
    pub fn icon(&self, site: &str) -> Result<Option<Vec<u8>>> {
        let mut query = self.db.prepare("SELECT image FROM icons WHERE site = ?1")?;
        Ok(query.query_row([site], |row| row.get(0)).optional()?)
    }
}
