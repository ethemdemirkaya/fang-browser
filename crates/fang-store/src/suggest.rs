use crate::fold::{fold_address, words};
use crate::{Result, Store, Time, keys};
use rusqlite::named_params;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub url: String,
    pub title: String,
    pub bookmarked: bool,
}

/// What a bookmark is worth: about as much as two visits in the last days.
const BOOKMARK: i64 = 200;

/// Position in the text: a site name that starts with what was typed is nearly always meant,
/// and the start of a word is better than the middle of one.
macro_rules! place {
    () => {
        "CASE WHEN substr(address, 1, length(:a)) = :a THEN 10
              WHEN instr(' ' || search, ' ' || :a) THEN 2
              ELSE 1 END"
    };
}

macro_rules! all_words {
    () => {
        "instr(search, :a) AND instr(search, :b) AND instr(search, :c)
         AND instr(search, :d) AND instr(search, :e) AND instr(search, :f)"
    };
}

/// Visits, where typed ones count three times, weighted by how long ago the last one was.
const PAGES: &str = concat!(
    "SELECT url, title, (visits + 2 * typed) * ",
    place!(),
    " * CASE WHEN last_visit > :now - 4 * 86400000 THEN 100
             WHEN last_visit > :now - 14 * 86400000 THEN 70
             WHEN last_visit > :now - 31 * 86400000 THEN 50
             WHEN last_visit > :now - 90 * 86400000 THEN 30
             ELSE 10 END AS score
     FROM pages WHERE ",
    all_words!(),
    " ORDER BY score DESC, last_visit DESC LIMIT :limit"
);

const BOOKMARKS: &str = concat!(
    "SELECT url, title, ",
    place!(),
    " AS score FROM bookmarks WHERE url IS NOT NULL AND ",
    all_words!(),
    " ORDER BY score DESC, added DESC LIMIT :limit"
);

/// A site for the new tab page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopSite {
    pub host: String,
    /// The page of the site that is used most.
    pub url: String,
    pub title: String,
}

/// The pages that are looked at to find the best sites.
const TOP_PAGES: i64 = 400;

impl Store {
    /// The sites that are used most, without those that a person removed.
    pub fn top_sites(&self, now: Time, limit: usize) -> Result<Vec<TopSite>> {
        let hidden = self.setting(&keys::START_HIDDEN)?;
        let hidden: Vec<_> = hidden.lines().collect();
        let mut sites: Vec<(i64, TopSite)> = Vec::new();
        for (url, title, score) in self.matches(PAGES, &words(""), TOP_PAGES, Some(now))? {
            let Some(host) = site_host(&url).filter(|host| !hidden.contains(&host.as_str())) else {
                continue;
            };
            // The first page of a site is its best one.
            match sites.iter_mut().find(|(_, site)| site.host == host) {
                Some((sum, _)) => *sum = sum.saturating_add(score),
                None => sites.push((score, TopSite { host, url, title })),
            }
        }
        sites.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        sites.truncate(limit);
        Ok(sites.into_iter().map(|(_, site)| site).collect())
    }

    /// Never shows this site on the new tab page again.
    pub fn hide_top_site(&mut self, host: &str) -> Result<()> {
        let mut hidden = self.setting(&keys::START_HIDDEN)?;
        if !hidden.lines().any(|line| line == host) {
            hidden.push_str(host);
            hidden.push('\n');
            self.set_setting(&keys::START_HIDDEN, &hidden)?;
        }
        Ok(())
    }

    /// Pages and bookmarks for the address bar, the best first. An empty `text` gives the pages
    /// that are used most. Follows the settings that turn each source off.
    pub fn suggest(&self, text: &str, now: Time, limit: usize) -> Result<Vec<Suggestion>> {
        let words = words(text);
        // The same page often exists with and without `www.` or the last slash. They are merged,
        // so ask for more than needed.
        let rows = limit.saturating_mul(3).min(300) as i64;
        let mut found: HashMap<String, (i64, Suggestion)> = HashMap::new();
        if self.setting(&keys::SUGGEST_HISTORY)? {
            for (url, title, score) in self.matches(PAGES, &words, rows, Some(now))? {
                add(&mut found, score, url, title, false);
            }
        }
        if self.setting(&keys::SUGGEST_BOOKMARKS)? {
            for (url, title, score) in self.matches(BOOKMARKS, &words, rows, None)? {
                add(&mut found, score * BOOKMARK, url, title, true);
            }
        }
        let mut found: Vec<_> = found.into_values().collect();
        found.sort_by(|(a, x), (b, y)| b.cmp(a).then_with(|| x.url.cmp(&y.url)));
        found.truncate(limit);
        Ok(found.into_iter().map(|(_, found)| found).collect())
    }

    fn matches(
        &self,
        sql: &str,
        [a, b, c, d, e, f]: &[String; 6],
        limit: i64,
        now: Option<Time>,
    ) -> Result<Vec<(String, String, i64)>> {
        let mut query = self.db.prepare(sql)?;
        let mut params = named_params! {
            ":a": a, ":b": b, ":c": c, ":d": d, ":e": e, ":f": f, ":limit": limit,
        }
        .to_vec();
        if let Some(now) = &now {
            params.push((":now", now));
        }
        let rows = query.query_map(params.as_slice(), |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

fn site_host(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    let host = url.host_str()?;
    Some(host.strip_prefix("www.").unwrap_or(host).to_owned())
}

fn add(
    found: &mut HashMap<String, (i64, Suggestion)>,
    score: i64,
    url: String,
    title: String,
    bookmarked: bool,
) {
    let key = fold_address(&url).trim_end_matches('/').to_owned();
    let entry = found.entry(key).or_insert_with(|| {
        let suggestion = Suggestion {
            url,
            title: title.clone(),
            bookmarked,
        };
        (0, suggestion)
    });
    entry.0 = entry.0.saturating_add(score);
    entry.1.bookmarked |= bookmarked;
    if entry.1.title.is_empty() {
        entry.1.title = title;
    }
}
