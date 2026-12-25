use crate::{Error, Result, Store, fold, keys};
use rusqlite::Connection;
use std::borrow::Cow;
use url::{Url, form_urlencoded::byte_serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchEngine {
    /// The value for [`keys::SEARCH_ENGINE`].
    pub id: Cow<'static, str>,
    pub name: Cow<'static, str>,
    /// Typed before a search to use this engine once: `:d rust`. The built-in ones start with
    /// `:`, because "g" and "e" are also the first word of real searches.
    pub keyword: Cow<'static, str>,
    /// `%s` stands for the search words.
    pub url: Cow<'static, str>,
    /// Gives suggestions for the words at `%s`, as a list in JSON. Empty if there is none.
    pub suggest: &'static str,
}

/// Start of the ids of engines that the person added.
const CUSTOM: &str = "custom-";

const fn engine(
    id: &'static str,
    name: &'static str,
    keyword: &'static str,
    url: &'static str,
    suggest: &'static str,
) -> SearchEngine {
    SearchEngine {
        id: Cow::Borrowed(id),
        name: Cow::Borrowed(name),
        keyword: Cow::Borrowed(keyword),
        url: Cow::Borrowed(url),
        suggest,
    }
}

pub static BUILT_IN_ENGINES: [SearchEngine; 7] = [
    engine(
        "brave",
        "Brave Search",
        ":br",
        "https://search.brave.com/search?q=%s",
        "https://search.brave.com/api/suggest?q=%s",
    ),
    engine(
        "duckduckgo",
        "DuckDuckGo",
        ":d",
        "https://duckduckgo.com/?q=%s",
        "https://duckduckgo.com/ac/?type=list&q=%s",
    ),
    engine(
        "google",
        "Google",
        ":g",
        "https://www.google.com/search?q=%s",
        "https://www.google.com/complete/search?client=firefox&ie=utf-8&oe=utf-8&q=%s",
    ),
    engine(
        "bing",
        "Bing",
        ":b",
        "https://www.bing.com/search?q=%s",
        "https://www.bing.com/osjson.aspx?query=%s",
    ),
    engine(
        "startpage",
        "Startpage",
        ":sp",
        "https://www.startpage.com/do/search?q=%s",
        "https://www.startpage.com/osuggestions?q=%s",
    ),
    engine(
        "qwant",
        "Qwant",
        ":q",
        "https://www.qwant.com/?q=%s",
        // It answers only its own page.
        "",
    ),
    engine(
        "ecosia",
        "Ecosia",
        ":e",
        "https://www.ecosia.org/search?q=%s",
        "https://ac.ecosia.org/autocomplete?type=list&q=%s",
    ),
];

impl SearchEngine {
    pub fn search(&self, words: &str) -> String {
        fill(&self.url, words)
    }

    /// Where to ask for suggestions. Everything typed goes there, so only ask if the person
    /// wants it: [`keys::SEARCH_SUGGESTIONS`].
    pub fn suggestions(&self, words: &str) -> Option<String> {
        (!self.suggest.is_empty()).then(|| fill(self.suggest, words))
    }

    /// Where the engine searches for a picture with this address. Not every engine can.
    pub fn search_picture(&self, address: &str) -> Option<String> {
        let search = match &*self.id {
            "google" => "https://lens.google.com/uploadbyurl?url=%s",
            "bing" => "https://www.bing.com/images/search?view=detailv2&iss=sbi&q=imgurl:%s",
            _ => return None,
        };
        Some(fill(search, address))
    }

    /// Whether the person added it.
    pub fn is_own(&self) -> bool {
        self.id.starts_with(CUSTOM)
    }
}

fn fill(address: &str, words: &str) -> String {
    let words: String = byte_serialize(words.trim().as_bytes()).collect();
    address.replace("%s", &words)
}

/// The engines and the chosen one. The address bar keeps a copy, so that it never has to wait
/// for the database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Engines {
    /// The engines that the person added, then the built-in ones.
    pub list: Vec<SearchEngine>,
    /// Index of the engine for searches without a keyword.
    pub chosen: usize,
    /// The same for private windows.
    pub private: usize,
    /// Whether a private window uses them. The caller knows that, not the database.
    pub in_private: bool,
}

impl Engines {
    pub fn default_engine(&self) -> &SearchEngine {
        let index = if self.in_private {
            self.private
        } else {
            self.chosen
        };
        self.list.get(index).unwrap_or(&BUILT_IN_ENGINES[0])
    }

    pub fn by_keyword(&self, word: &str) -> Option<&SearchEngine> {
        let word = fold(word);
        self.list.iter().find(|engine| engine.keyword == word)
    }

    /// The engine for a search typed in the address bar, and the words for it.
    pub fn pick<'a>(&self, text: &'a str) -> (&SearchEngine, &'a str) {
        let text = text.trim();
        if let Some((first, words)) = text.split_once(char::is_whitespace) {
            if let Some(engine) = self.by_keyword(first) {
                return (engine, words.trim());
            }
            // Brave Search knows thousands of these shortcuts to other sites, others may not.
            let bang = first.strip_prefix('!');
            if bang.is_some_and(|name| name.starts_with(char::is_alphanumeric)) {
                return (&BUILT_IN_ENGINES[0], text);
            }
        }
        (self.default_engine(), text)
    }

    /// The address to open for a search typed in the address bar.
    pub fn search(&self, text: &str) -> String {
        let (engine, words) = self.pick(text);
        engine.search(words)
    }
}

/// Copies the engines that the person added, for a private window.
pub fn copy(from: &Connection, to: &Connection) -> Result<()> {
    to.execute("DELETE FROM engines", [])?;
    let mut all = from.prepare("SELECT id, name, keyword, url FROM engines")?;
    let mut rows = all.query([])?;
    while let Some(row) = rows.next()? {
        let values: (i64, String, String, String) = row.try_into()?;
        to.execute(
            "INSERT INTO engines (id, name, keyword, url) VALUES (?1, ?2, ?3, ?4)",
            values,
        )?;
    }
    Ok(())
}

impl Store {
    pub fn search_engines(&self) -> Result<Engines> {
        let mut query = self
            .db
            .prepare("SELECT id, name, keyword, url FROM engines ORDER BY id")?;
        let custom = query.query_map([], |row| {
            Ok(SearchEngine {
                id: format!("{CUSTOM}{}", row.get::<_, i64>(0)?).into(),
                name: row.get::<_, String>(1)?.into(),
                keyword: row.get::<_, String>(2)?.into(),
                url: row.get::<_, String>(3)?.into(),
                suggest: "",
            })
        })?;
        let mut engines: Vec<_> = custom.collect::<rusqlite::Result<_>>()?;
        engines.extend(BUILT_IN_ENGINES.iter().cloned());
        // The chosen engine can be one that was removed.
        let first = engines.len() - BUILT_IN_ENGINES.len();
        let find = |id: String| engines.iter().position(|engine| engine.id == id);
        let chosen = find(self.setting(&keys::SEARCH_ENGINE)?);
        let private = find(self.setting(&keys::PRIVATE_ENGINE)?);
        Ok(Engines {
            chosen: chosen.unwrap_or(first),
            private: private.unwrap_or(first),
            in_private: false,
            list: engines,
        })
    }

    /// Adds an engine and returns its id. If a built-in engine has the same keyword, the new
    /// one wins; if a custom engine has it, that one is replaced.
    pub fn add_search_engine(&mut self, name: &str, keyword: &str, url: &str) -> Result<String> {
        let keyword = fold(keyword.trim_start_matches('!'));
        if keyword.is_empty() || keyword.contains(char::is_whitespace) {
            return Err(Error::Invalid("the keyword must be one word"));
        }
        let web = Url::parse(url).is_ok_and(|url| matches!(url.scheme(), "http" | "https"));
        if !web || !url.contains("%s") {
            return Err(Error::Invalid("the address must be a web address with %s"));
        }
        let id: i64 = self.db.query_row(
            "INSERT INTO engines (name, keyword, url) VALUES (?1, ?2, ?3)
             ON CONFLICT (keyword) DO UPDATE SET name = excluded.name, url = excluded.url
             RETURNING id",
            (name.trim(), keyword, url),
            |row| row.get(0),
        )?;
        Ok(format!("{CUSTOM}{id}"))
    }

    /// Removes a custom engine. Built-in engines stay.
    pub fn remove_search_engine(&mut self, id: &str) -> Result<()> {
        if let Some(id) = id.strip_prefix(CUSTOM) {
            self.db.execute("DELETE FROM engines WHERE id = ?1", [id])?;
        }
        Ok(())
    }
}
