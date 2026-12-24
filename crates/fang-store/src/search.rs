use crate::{Error, Result, Store, fold, keys};
use std::borrow::Cow;
use url::{Url, form_urlencoded::byte_serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchEngine {
    /// The value for [`keys::SEARCH_ENGINE`].
    pub id: Cow<'static, str>,
    pub name: Cow<'static, str>,
    /// Typed before a search to use this engine once: `!ddg rust`. The `!` can be left out for
    /// custom engines only, because "g" and "e" are also the first word of real searches.
    pub keyword: Cow<'static, str>,
    /// `%s` stands for the search words.
    pub url: Cow<'static, str>,
}

/// Start of the ids of engines that the person added.
const CUSTOM: &str = "custom-";

const fn engine(
    id: &'static str,
    name: &'static str,
    keyword: &'static str,
    url: &'static str,
) -> SearchEngine {
    SearchEngine {
        id: Cow::Borrowed(id),
        name: Cow::Borrowed(name),
        keyword: Cow::Borrowed(keyword),
        url: Cow::Borrowed(url),
    }
}

pub const BUILT_IN_ENGINES: [SearchEngine; 7] = [
    engine(
        "brave",
        "Brave Search",
        "br",
        "https://search.brave.com/search?q=%s",
    ),
    engine(
        "duckduckgo",
        "DuckDuckGo",
        "ddg",
        "https://duckduckgo.com/?q=%s",
    ),
    engine(
        "google",
        "Google",
        "g",
        "https://www.google.com/search?q=%s",
    ),
    engine("bing", "Bing", "b", "https://www.bing.com/search?q=%s"),
    engine(
        "startpage",
        "Startpage",
        "sp",
        "https://www.startpage.com/do/search?q=%s",
    ),
    engine("qwant", "Qwant", "q", "https://www.qwant.com/?q=%s"),
    engine(
        "ecosia",
        "Ecosia",
        "e",
        "https://www.ecosia.org/search?q=%s",
    ),
];

impl SearchEngine {
    pub fn search(&self, words: &str) -> String {
        let words: String = byte_serialize(words.trim().as_bytes()).collect();
        self.url.replace("%s", &words)
    }
}

impl Store {
    /// The engines that the person added, then the built-in ones.
    pub fn search_engines(&self) -> Result<Vec<SearchEngine>> {
        let mut query = self
            .db
            .prepare("SELECT id, name, keyword, url FROM engines ORDER BY id")?;
        let custom = query.query_map([], |row| {
            Ok(SearchEngine {
                id: format!("{CUSTOM}{}", row.get::<_, i64>(0)?).into(),
                name: row.get::<_, String>(1)?.into(),
                keyword: row.get::<_, String>(2)?.into(),
                url: row.get::<_, String>(3)?.into(),
            })
        })?;
        let mut engines: Vec<_> = custom.collect::<rusqlite::Result<_>>()?;
        engines.extend(BUILT_IN_ENGINES);
        Ok(engines)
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

    /// The address to open for a search typed in the address bar.
    pub fn search_url(&self, text: &str) -> Result<String> {
        let engines = self.search_engines()?;
        if let Some((first, words)) = text.trim().split_once(char::is_whitespace) {
            let bang = first.strip_prefix('!');
            let keyword = fold(bang.unwrap_or(first));
            let named = engines.iter().find(|engine| {
                engine.keyword == keyword && (bang.is_some() || engine.id.starts_with(CUSTOM))
            });
            if let Some(engine) = named {
                return Ok(engine.search(words));
            }
        }
        let chosen = self.setting(&keys::SEARCH_ENGINE)?;
        // The chosen engine can be one that was removed.
        let engine = engines.iter().find(|engine| engine.id == chosen);
        Ok(engine.unwrap_or(&BUILT_IN_ENGINES[0]).search(text))
    }
}
