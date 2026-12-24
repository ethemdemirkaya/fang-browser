use crate::fold::{WORDS, fold, fold_address, words};
use crate::icons;
use crate::{MAX_URL, Result, Store, Time, clean_title, clean_url, keys};
use rusqlite::{Connection, OptionalExtension, named_params};
use std::ops::Range;

const DAY: Time = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Visit {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub time: Time,
    /// The time that clocks here showed, in milliseconds as if it were UTC.
    pub local: Time,
}

/// The text that a page or bookmark is searched in.
pub fn search_text(title: &str, address: &str) -> String {
    format!("{} {address}", fold(title))
}

impl Store {
    /// Remembers a visit. `typed` means that the person entered the address or chose a
    /// suggestion, which counts for more in the suggestions.
    ///
    /// Only web pages are remembered; the result says if this one was.
    pub fn add_visit(&mut self, url: &str, title: &str, time: Time, typed: bool) -> Result<bool> {
        let web = url.starts_with("http://") || url.starts_with("https://");
        if !web || url.len() > MAX_URL {
            return Ok(false);
        }
        let (url, title) = (clean_url(url), clean_title(title));
        let address = fold_address(&url);
        let search = search_text(&title, &address);
        let change = self.db.transaction()?;
        let page: i64 = change.query_row(
            "INSERT INTO pages (url, title, address, search, visits, typed, last_visit)
             VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6)
             ON CONFLICT (url) DO UPDATE SET
                visits = visits + 1,
                typed = typed + excluded.typed,
                last_visit = max(last_visit, excluded.last_visit),
                search = iif(excluded.title = '', search, excluded.search),
                title = iif(excluded.title = '', title, excluded.title)
             RETURNING id",
            (&url, &title, &address, &search, typed, time),
            |row| row.get(0),
        )?;
        change.execute(
            "INSERT INTO visits (page, time, typed) VALUES (?1, ?2, ?3)",
            (page, time, typed),
        )?;
        change.commit()?;
        Ok(true)
    }

    /// Sets the title of a page that was visited, because it often arrives after the visit.
    pub fn set_title(&mut self, url: &str, title: &str) -> Result<()> {
        let (url, title) = (clean_url(url), clean_title(title));
        let search = search_text(&title, &fold_address(&url));
        self.db.execute(
            "UPDATE pages SET title = ?2, search = ?3 WHERE url = ?1 AND title <> ?2",
            (url, title, search),
        )?;
        Ok(())
    }

    /// Visits in a time range that contain all words of `search`, the newest first.
    pub fn history(
        &self,
        search: &str,
        range: Range<Time>,
        skip: u32,
        limit: u32,
    ) -> Result<Vec<Visit>> {
        let [a, b, c, d, e, f] = words(search);
        const { assert!(WORDS == 6, "the query below has a place for every word") };
        let mut query = self.db.prepare(
            "SELECT visits.id, url, title, time,
                unixepoch(time / 1000, 'unixepoch', 'localtime') * 1000
             FROM visits JOIN pages ON pages.id = page
             WHERE time >= :start AND time < :end
                AND instr(search, :a) AND instr(search, :b) AND instr(search, :c)
                AND instr(search, :d) AND instr(search, :e) AND instr(search, :f)
             ORDER BY time DESC, visits.id DESC LIMIT :limit OFFSET :skip",
        )?;
        let visits = query.query_map(
            named_params! {
                ":start": range.start, ":end": range.end, ":limit": limit, ":skip": skip,
                ":a": a, ":b": b, ":c": c, ":d": d, ":e": e, ":f": f,
            },
            |row| {
                Ok(Visit {
                    id: row.get(0)?,
                    url: row.get(1)?,
                    title: row.get(2)?,
                    time: row.get(3)?,
                    local: row.get(4)?,
                })
            },
        )?;
        Ok(visits.collect::<rusqlite::Result<_>>()?)
    }

    /// The time that clocks here show at `time`, like [`Visit::local`].
    pub fn local_time(&self, time: Time) -> Result<Time> {
        Ok(self.db.query_row(
            "SELECT unixepoch(?1 / 1000, 'unixepoch', 'localtime') * 1000",
            [time],
            |row| row.get(0),
        )?)
    }

    /// Deletes a single visit from the list.
    pub fn delete_visit(&mut self, id: i64) -> Result<()> {
        let change = self.db.transaction()?;
        let page: Option<i64> = change
            .query_row(
                "DELETE FROM visits WHERE id = ?1 RETURNING page",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(page) = page {
            recount(&change, page)?;
        }
        icons::prune(&change)?;
        change.commit()?;
        self.erase()
    }

    /// Deletes a page and all its visits, for example a suggestion that is not wanted. That
    /// includes the other spellings that the suggestions show as one.
    pub fn delete_page(&mut self, url: &str) -> Result<()> {
        let address = fold_address(&clean_url(url));
        let change = self.db.transaction()?;
        change.execute(
            "DELETE FROM pages WHERE rtrim(address, '/') = ?1",
            [address.trim_end_matches('/')],
        )?;
        icons::prune(&change)?;
        change.commit()?;
        self.erase()
    }

    pub fn delete_history(&mut self, range: Range<Time>) -> Result<()> {
        let change = self.db.transaction()?;
        delete_range(&change, &range)?;
        change.commit()?;
        self.erase()
    }

    /// Deletes what is older than [`keys::HISTORY_DAYS`]. Call it at the start and once a day.
    pub fn expire_history(&mut self, now: Time) -> Result<()> {
        let days = self.setting(&keys::HISTORY_DAYS)?;
        if days <= 0 {
            return Ok(());
        }
        let end = now.saturating_sub(days.saturating_mul(DAY));
        let old: bool = self.db.query_row(
            "SELECT EXISTS (SELECT 1 FROM visits WHERE time < ?1)",
            [end],
            |row| row.get(0),
        )?;
        if old {
            self.delete_history(Time::MIN..end)?;
        }
        Ok(())
    }
}

pub fn delete_range(db: &Connection, range: &Range<Time>) -> Result<()> {
    let pages: Vec<i64> = db
        .prepare("SELECT DISTINCT page FROM visits WHERE time >= ?1 AND time < ?2")?
        .query_map((range.start, range.end), |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    db.execute(
        "DELETE FROM visits WHERE time >= ?1 AND time < ?2",
        (range.start, range.end),
    )?;
    for page in pages {
        recount(db, page)?;
    }
    icons::prune(db)
}

/// Brings the counters of a page up to date after a delete. A page without visits goes away.
fn recount(db: &Connection, page: i64) -> Result<()> {
    let gone = db.execute(
        "DELETE FROM pages WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM visits WHERE page = ?1)",
        [page],
    )?;
    if gone == 0 {
        db.execute(
            "UPDATE pages SET (visits, typed, last_visit) =
                (SELECT count(*), sum(typed), max(time) FROM visits WHERE page = ?1)
             WHERE id = ?1",
            [page],
        )?;
    }
    Ok(())
}
