//! The suggestions under the address bar, and under the search field of the new tab page, which
//! works the same way.
//!
//! Everything in them comes from the profile and the open tabs. The database answers later, and
//! until then the rows that still fit stay, so typing never waits and nothing flickers.

use super::phrases::Phrases;
use super::start::StartPage;
use super::view::{Panel, rect};
use super::{Action, App, Focus, Inner};
use crate::loader::Loader;
use crate::profile::erased;
use crate::strings::strings;
use crate::tabs::{is_web, shown_address, typed_address};
use fang_layout::Rect;
use fang_net::{Url, parse_address};
use fang_store::{SearchEngine, Store, Suggestion, fold, fold_address, now, words};
use fang_ui::{Hit, Look, TextField, Type, icons, marked_width};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use winit::keyboard::{Key, NamedKey};

const ROW: f32 = 36.0;
const PADDING: f32 = 6.0;
/// Rows from the profile and the open tabs.
const ROWS: usize = 8;
const MAX_TABS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Page,
    /// The page is open in another tab.
    Tab,
    Search,
}

#[derive(Debug)]
struct Row {
    kind: Kind,
    /// Where it leads.
    url: String,
    title: String,
    detail: String,
    /// The parts of title and detail that were typed.
    marks: [Vec<Range<usize>>; 2],
    visited: bool,
    bookmarked: bool,
}

impl Row {
    fn is_same(&self, other: &Self) -> bool {
        self.kind == other.kind && self.url == other.url
    }

    /// What the address bar shows while the row is chosen.
    fn text(&self) -> &str {
        match self.kind {
            Kind::Search => &self.title,
            // Without `http://`, opening the text again would lead to `https://`.
            _ if self.url.starts_with("https://") => {
                let url = &self.url["https://".len()..];
                url.strip_suffix('/')
                    .filter(|host| !host.contains('/'))
                    .unwrap_or(url)
            }
            _ => &self.url,
        }
    }
}

/// Where a suggestion opens.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Here,
    NewTab,
    Background,
}

#[derive(Default)]
pub struct Omnibox {
    open: bool,
    rows: Vec<Row>,
    chosen: Option<usize>,
    /// The arrow keys chose a row, whose text is in the address bar now.
    moved: bool,
    /// What the person has typed, without anything that was added. `None` before the first key.
    typed: Option<String>,
    /// The text that was put in the address bar last, and how many bytes at its end were added
    /// to what is typed.
    shown: String,
    added: usize,
    /// Whether a known address may be completed. Not after deleting, or nobody could delete.
    completes: bool,
    completion: Option<Suggestion>,
    pages: Vec<Suggestion>,
    /// From the search engine, if the person wants that.
    pub phrases: Phrases,
    /// Site for which a connection was opened early.
    early: Option<String>,
    /// The engine whose keyword was typed.
    pub engine: Option<SearchEngine>,
    /// Number of the latest question to the database. Older ones are not answered any more.
    question: Arc<AtomicU64>,
}

impl Omnibox {
    pub fn engine_name(&self) -> Option<&str> {
        self.engine.as_ref().map(|engine| &*engine.name)
    }

    #[cfg(test)]
    pub fn first_url(&self) -> &str {
        &self.rows[0].url
    }

    #[cfg(test)]
    pub fn latest_question(&self) -> u64 {
        self.question.load(Relaxed)
    }

    pub fn typed(&self) -> &str {
        self.typed.as_deref().unwrap_or_default()
    }

    fn next_question(&self) -> u64 {
        self.question.fetch_add(1, Relaxed) + 1
    }
}

/// The best page of each of the most used sites.
fn top_pages(store: &Store) -> fang_store::Result<Vec<Suggestion>> {
    let sites = store.top_sites(now(), ROWS)?.into_iter();
    let pages = sites.map(|site| Suggestion {
        url: site.url,
        title: site.title,
        bookmarked: false,
        visited: true,
    });
    Ok(pages.collect())
}

/// The same page in different spellings has the same key.
fn page_key(url: &str) -> String {
    fold_address(url).trim_end_matches('/').to_owned()
}

/// What is missing after `typed` to make it a known address. Case does not matter in what is
/// typed, and `https://` and `www.` can be left out.
fn missing<'a>(typed: &str, url: &'a str) -> Option<&'a str> {
    let plain = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let short = plain.strip_prefix("www.").unwrap_or(plain);
    let root = plain.find('/') == Some(plain.len() - 1);
    if typed.is_empty() {
        return None;
    }
    [url, plain, short].into_iter().find_map(|full| {
        let full = if root && !typed.ends_with('/') {
            full.trim_end_matches('/')
        } else {
            full
        };
        let start = full.get(..typed.len())?;
        start
            .eq_ignore_ascii_case(typed)
            .then(|| &full[typed.len()..])
    })
}

/// Whether completing makes sense. After "a.test/" it would lead to some page of the site.
fn can_complete(typed: &str) -> bool {
    let start = typed.split_once("://").map_or(typed, |(_, rest)| rest);
    !typed.contains(char::is_whitespace)
        && start.find('/').is_none_or(|at| at + 1 < start.len())
        && !start.is_empty()
}

fn has_words(words: &[String], title: &str, url: &str) -> bool {
    let text = format!("{} {}", fold(title), fold_address(url));
    words.iter().all(|word| text.contains(word.as_str()))
}

/// The parts of `text` that match the words. Starts of words count first.
fn marks(text: &str, words: &[String]) -> Vec<Range<usize>> {
    // Folding changes the length, so note where each byte came from.
    let mut folded = String::new();
    let mut from = Vec::new();
    for (at, char) in text.char_indices() {
        folded.push_str(&fold(char.encode_utf8(&mut [0; 4])));
        from.resize(folded.len(), at..at + char.len_utf8());
    }
    let mut found = Vec::new();
    for word in words.iter().filter(|word| !word.is_empty()) {
        let all = || folded.match_indices(word.as_str()).map(|(at, _)| at);
        let is_start = |at: &usize| !folded[..*at].ends_with(char::is_alphanumeric);
        let mut places: Vec<_> = all().filter(is_start).collect();
        if places.is_empty() {
            places.extend(all().next());
        }
        found.extend(
            places
                .into_iter()
                .map(|at| from[at].start..from[at + word.len() - 1].end),
        );
    }
    found.sort_by_key(|range| range.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for range in found {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

impl App {
    /// Whether the focus is in a field that opens addresses.
    pub fn is_typing(&self) -> bool {
        self.focus == Focus::Address || self.start_page().is_some()
    }

    /// The new tab page, while its search field has the focus.
    fn start_page(&self) -> Option<&StartPage> {
        match &self.inner {
            Some(Inner::Start(page)) if self.focus == Focus::Search => Some(page),
            _ => None,
        }
    }

    fn typing_field(&self) -> &TextField {
        self.start_page().map_or(&self.address, |page| &page.search)
    }

    fn typing_field_mut(&mut self) -> &mut TextField {
        match &mut self.inner {
            Some(Inner::Start(page)) if self.focus == Focus::Search => &mut page.search,
            _ => &mut self.address,
        }
    }

    /// Forgets what was typed, and hides the suggestions.
    pub fn reset_omnibox(&mut self) {
        let used = self.omnibox.open || !self.omnibox.rows.is_empty();
        self.omnibox.next_question();
        self.omnibox = Omnibox {
            shown: self.typing_field().text().to_owned(),
            question: self.omnibox.question.clone(),
            ..Omnibox::default()
        };
        if used {
            self.release_icons();
        }
    }

    pub fn suggestions_shown(&self) -> bool {
        self.omnibox.open && self.is_typing() && !self.omnibox.rows.is_empty()
    }

    /// Puts text in the address bar and selects the last `added` bytes, so that the next key
    /// replaces them.
    fn show_text(&mut self, text: &str, added: usize) {
        self.typing_field_mut().set(text);
        let start = self.typing_field().text().len() - added;
        self.typing_field_mut().place(start, true);
        self.omnibox.shown = self.typing_field().text().to_owned();
        self.omnibox.added = added;
    }

    /// Shows what was typed and what completes it.
    fn show_typed(&mut self) {
        let typed = self.omnibox.typed().to_owned();
        let known = self.omnibox.completion.as_ref();
        let more = known.and_then(|page| missing(&typed, &page.url));
        let more = more.unwrap_or_default();
        let (text, added) = (format!("{typed}{more}"), more.len());
        // Without a reason the cursor must not move.
        if self.typing_field().text() != text || added > 0 {
            self.show_text(&text, added);
        }
        self.omnibox.shown = text;
        self.omnibox.added = added;
    }

    /// The text in the address bar or the cursor may have changed.
    pub fn address_edited(&mut self, typed: bool) {
        let text = self.typing_field().text();
        if text == self.omnibox.shown {
            let added = text.len() - self.omnibox.added..text.len();
            if added.is_empty() || self.typing_field().selection() == added {
                return;
            }
            // Moving the cursor accepts what was added.
        }
        if typed
            && self.omnibox.engine.is_none()
            && let Some(word) = text.strip_suffix(' ')
            && let word = word.to_owned()
            && self.use_keyword(&word)
        {
            return;
        }
        self.typed_changed(typed);
    }

    /// Searches with the engine that has this keyword from now on. Returns whether there is one.
    fn use_keyword(&mut self, word: &str) -> bool {
        let engine = self.engines.by_keyword(word).cloned();
        let found = engine.is_some();
        if found {
            self.omnibox.engine = engine;
            self.typing_field_mut().set("");
            self.typed_changed(false);
        }
        found
    }

    fn typed_changed(&mut self, completes: bool) {
        let typed = self.typing_field().text().to_owned();
        let at_end = self.typing_field().selection() == (typed.len()..typed.len());
        let filter = words(&typed);
        let omnibox = &mut self.omnibox;
        omnibox.completes = completes && at_end && omnibox.engine.is_none() && can_complete(&typed);
        if !omnibox.completes {
            omnibox.completion = None;
        }
        omnibox
            .completion
            .take_if(|page| missing(&typed, &page.url).is_none());
        omnibox
            .pages
            .retain(|page| has_words(&filter, &page.title, &page.url));
        omnibox.typed = Some(typed);
        omnibox.open = true;
        omnibox.moved = false;
        self.plan_phrases();
        self.show_typed();
        self.rebuild();
        self.ask_suggestions();
    }

    fn ask_suggestions(&mut self) {
        let number = self.omnibox.next_question();
        if self.omnibox.engine.is_some() {
            return;
        }
        let latest = self.omnibox.question.clone();
        let text = self.omnibox.typed().trim().to_owned();
        let completes = self.omnibox.completes;
        let sites = self.settings.suggest_sites;
        let private = self.private;
        self.worker.ask_kept(
            move |store| {
                if latest.load(Relaxed) != number {
                    return Ok(None);
                }
                // A private window has no history, and does not show that of the others.
                let pages = match text.as_str() {
                    "" if private => Vec::new(),
                    text if private => store.suggest_bookmarks(text, now(), ROWS)?,
                    "" if sites => top_pages(store)?,
                    "" => Vec::new(),
                    text => store.suggest(text, now(), ROWS)?,
                };
                let best = match completes && !private {
                    true => store.complete(&text, now())?,
                    false => None,
                };
                Ok(Some((pages, best)))
            },
            move |app, found| {
                if let Some((pages, best)) = found
                    && app.omnibox.question.load(Relaxed) == number
                {
                    app.suggestions_arrived(pages, best);
                }
            },
        );
    }

    fn suggestions_arrived(&mut self, pages: Vec<Suggestion>, best: Option<Suggestion>) {
        let known: Vec<_> = pages
            .iter()
            .chain(&best)
            .map(|page| page.url.clone())
            .collect();
        self.want_icons(known.iter().map(String::as_str));
        let omnibox = &mut self.omnibox;
        let typed = omnibox.typed.as_deref().unwrap_or_default();
        omnibox.completion = best.filter(|page| missing(typed, &page.url).is_some());
        omnibox.pages = pages;
        if omnibox.typed.is_some() && !omnibox.moved {
            self.show_typed();
            self.expect_completion();
        }
        self.rebuild();
    }

    /// Two letters say enough about where a person wants to go; one is too often a guess.
    fn expect_completion(&mut self) {
        let typed = self.omnibox.typed().chars().count();
        let known = self.omnibox.completion.as_ref().filter(|_| typed > 1);
        if let Some(url) = known.map(|page| page.url.clone()) {
            self.expect(&url);
        }
    }

    /// Connects to a site from the history that will probably be opened. Never call this for
    /// an address that was only typed: its owner would learn about it before Enter.
    fn expect(&mut self, url: &str) {
        let Some(url) = Url::parse(url).ok().filter(is_web) else {
            return;
        };
        let site = url.origin().ascii_serialization();
        if self.omnibox.early.as_ref() != Some(&site) {
            Loader::shared().preconnect(&url, None);
            self.omnibox.early = Some(site);
        }
    }

    /// A row for an address. It takes what is known about the page from the profile.
    fn page_row(&self, kind: Kind, url: &str, title: &str, words: &[String]) -> Row {
        let key = page_key(url);
        let known = &self.omnibox.pages;
        let known = known.iter().find(|page| page_key(&page.url) == key);
        let title = match (title, known) {
            ("", Some(page)) => &page.title,
            _ => title,
        };
        let address = Url::parse(url).map_or(url.to_owned(), |url| shown_address(&url).to_owned());
        let (title, detail) = match title {
            "" => (address, String::new()),
            title => (title.to_owned(), address),
        };
        Row {
            kind,
            url: url.to_owned(),
            marks: [marks(&title, words), marks(&detail, words)],
            title,
            detail,
            visited: known.is_some_and(|page| page.visited),
            bookmarked: known.is_some_and(|page| page.bookmarked),
        }
    }

    fn search_row(&self, engine: &SearchEngine, search: &str) -> Row {
        Row {
            kind: Kind::Search,
            url: engine.search(search),
            title: search.to_owned(),
            detail: strings().search_with.replace("{}", &engine.name),
            marks: Default::default(),
            visited: false,
            bookmarked: false,
        }
    }

    fn make_rows(&self) -> Vec<Row> {
        let omnibox = &self.omnibox;
        let typed = omnibox.typed().trim();
        let filter = words(typed);
        let mut rows = Vec::new();
        if let Some(engine) = &omnibox.engine {
            if !typed.is_empty() {
                rows.push(self.search_row(engine, typed));
                self.phrase_rows(engine, &mut rows);
            }
            return self.fitting(rows);
        }
        if !typed.is_empty() {
            // First comes what Enter does.
            if let Some(page) = &omnibox.completion {
                let mut row = self.page_row(Kind::Page, &page.url, &page.title, &filter);
                row.visited |= page.visited;
                rows.push(row);
            } else if let Some(url) = typed_address(typed) {
                rows.push(self.page_row(Kind::Page, url.as_str(), "", &filter));
            }
            if !typed.contains("://") {
                let (engine, search) = self.engines.pick(typed);
                rows.push(self.search_row(engine, search));
            }
            if self.settings.suggest_tabs {
                rows.extend(self.tab_rows(&filter));
            }
        }
        for page in &omnibox.pages {
            let key = page_key(&page.url);
            // A page may have been the first row, or a tab, already.
            if rows.iter().all(|row| page_key(&row.url) != key) {
                rows.push(self.page_row(Kind::Page, &page.url, &page.title, &filter));
            }
        }
        rows.truncate(ROWS);
        // These arrive last, so they stay below the others.
        self.phrase_rows(self.engines.pick(typed).0, &mut rows);
        self.fitting(rows)
    }

    fn phrase_rows(&self, engine: &SearchEngine, rows: &mut Vec<Row>) {
        let filter = words(self.omnibox.typed());
        for phrase in self.omnibox.phrases.found() {
            let row = self.search_row(engine, phrase);
            if rows.iter().all(|other| !other.is_same(&row)) {
                let marks = [marks(phrase, &filter), Vec::new()];
                rows.push(Row { marks, ..row });
            }
        }
    }

    /// Without the rows that would end below the window.
    fn fitting(&self, mut rows: Vec<Row>) -> Vec<Row> {
        let room = self.size.1 - self.suggestion_area().y - 2.0 * PADDING;
        rows.truncate((room / ROW).max(1.0) as usize);
        rows
    }

    /// Open tabs with all these words.
    fn tab_rows(&self, words: &[String]) -> Vec<Row> {
        let mut rows: Vec<Row> = Vec::new();
        for (index, tab) in self.tabs.list().iter().enumerate() {
            let Some(url) = tab.url().filter(|_| index != self.tabs.active()) else {
                continue;
            };
            let title = self.title(tab);
            if has_words(words, title, url.as_str())
                && rows.iter().all(|row| row.url != url.as_str())
            {
                rows.push(self.page_row(Kind::Tab, url.as_str(), title, words));
            }
            if rows.len() == MAX_TABS {
                break;
            }
        }
        rows
    }

    /// Makes the rows again from what is known now. A row that was chosen with the keyboard
    /// stays chosen.
    pub fn rebuild(&mut self) {
        let rows = self.make_rows();
        let omnibox = &mut self.omnibox;
        let old = std::mem::replace(&mut omnibox.rows, rows);
        let first = (!omnibox.typed().is_empty() && !omnibox.rows.is_empty()).then_some(0);
        if !omnibox.moved {
            omnibox.chosen = first;
        } else {
            let old = omnibox.chosen.and_then(|index| old.get(index));
            let mut rows = omnibox.rows.iter();
            omnibox.chosen = old.and_then(|old| rows.position(|row| row.is_same(old)));
            if omnibox.chosen.is_none() {
                omnibox.chosen = first;
                omnibox.moved = false;
                self.show_typed();
            }
        }
        self.redraw();
    }

    /// Shows the most used sites, or the suggestions for what is typed already.
    fn open_suggestions(&mut self) {
        self.omnibox.open = true;
        self.rebuild();
        self.ask_suggestions();
    }

    pub fn address_clicked(&mut self) {
        if !self.omnibox.open {
            self.open_suggestions();
        }
    }

    /// Chooses the next row, and shows its address.
    fn step_suggestion(&mut self, forward: bool) {
        let count = self.omnibox.rows.len();
        if count == 0 {
            return;
        }
        let next = match self.omnibox.chosen {
            Some(index) if forward => (index + 1) % count,
            Some(index) => (index + count - 1) % count,
            None if forward => 0,
            None => count - 1,
        };
        self.choose_suggestion(next);
    }

    fn choose_suggestion(&mut self, index: usize) {
        self.omnibox.chosen = Some(index);
        let typed = !self.omnibox.typed().is_empty();
        self.omnibox.moved = !typed || index > 0;
        if !self.omnibox.moved {
            return self.show_typed();
        }
        if let Some(row) = self.omnibox.rows.get(index) {
            let text = row.text().to_owned();
            let url = row.visited.then(|| row.url.clone());
            self.show_text(&text, 0);
            if let Some(url) = url {
                self.expect(&url);
            }
        }
    }

    /// Keys that work differently in the address bar than in other fields. Returns whether the
    /// key was used up.
    pub fn suggestion_key(&mut self, key: &Key, control: bool) -> bool {
        let (shift, alt) = (self.modifiers.shift_key(), self.modifiers.alt_key());
        let shown = self.suggestions_shown();
        match key.as_ref() {
            Key::Named(NamedKey::ArrowDown | NamedKey::ArrowUp) if !shown => {
                self.open_suggestions();
            }
            Key::Named(NamedKey::ArrowDown) => self.step_suggestion(true),
            Key::Named(NamedKey::ArrowUp) => self.step_suggestion(false),
            Key::Named(NamedKey::Tab) if !control => {
                let word = self.omnibox.typed().trim().to_owned();
                let keyword = self.omnibox.engine.is_none() && !shift && self.use_keyword(&word);
                if !keyword && shown {
                    self.step_suggestion(!shift);
                }
            }
            Key::Named(NamedKey::Enter) => {
                let target = if alt { Target::NewTab } else { Target::Here };
                self.enter_address(target, control);
            }
            Key::Named(NamedKey::Delete) if shift && shown => {
                let chosen = self.omnibox.chosen.filter(|_| self.omnibox.moved);
                let Some(index) = chosen else { return false };
                self.delete_suggestion(index);
            }
            Key::Named(NamedKey::Backspace)
                if self.omnibox.engine.is_some() && self.typing_field().selection() == (0..0) =>
            {
                self.omnibox.engine = None;
                self.typed_changed(false);
            }
            // The first time it only takes back what was added, and hides the list.
            Key::Named(NamedKey::Escape) if shown || self.omnibox.engine.is_some() => {
                self.omnibox.next_question();
                self.omnibox.phrases = Phrases::default();
                self.omnibox.completion = None;
                self.omnibox.completes = false;
                self.omnibox.engine = None;
                if self.omnibox.typed.is_some() {
                    self.show_typed();
                } else if self.omnibox.moved {
                    match self.focus {
                        Focus::Address => self.edit_address(),
                        _ => self.show_text("", 0),
                    }
                }
                self.omnibox.moved = false;
                self.omnibox.open = false;
                self.omnibox.rows.clear();
                self.release_icons();
            }
            _ => return false,
        }
        true
    }

    /// The address for "example" is "example.com". `None` if more than one word was typed.
    pub fn with_com(&self) -> Option<Url> {
        let name = self.omnibox.typed().trim();
        let is_name = |c: char| c.is_alphanumeric() || c == '-';
        let plain = !name.is_empty() && name.chars().all(is_name);
        plain.then(|| parse_address(&format!("{name}.com")).ok())?
    }

    /// Enter in the address bar. `site` adds ".com" to a single word.
    pub fn enter_address(&mut self, target: Target, site: bool) {
        if site && let Some(url) = self.with_com() {
            return self.open_typed(url, target);
        }
        if self.suggestions_shown()
            && let Some(index) = self.omnibox.chosen
        {
            return self.open_suggestion(index, target);
        }
        let text = self.typing_field().text().trim();
        let url = match &self.omnibox.engine {
            Some(engine) if !text.is_empty() => Url::parse(&engine.search(text)).ok(),
            Some(_) => None,
            None => self.typed(text),
        };
        if let Some(url) = url {
            self.open_typed(url, target);
        }
    }

    fn open_typed(&mut self, url: Url, target: Target) {
        match target {
            Target::Here => self.go(url, None, true),
            Target::NewTab | Target::Background => {
                let background = target == Target::Background;
                let index = self.tabs.open(Some(url), background);
                self.focus = Focus::Page;
                self.load(index, Some(true), crate::page::Reload::Nothing);
                if background {
                    self.changed();
                } else {
                    self.shown_tab_changed();
                }
            }
        }
    }

    pub fn open_suggestion(&mut self, index: usize, target: Target) {
        let Some(row) = self.omnibox.rows.get(index) else {
            return;
        };
        if row.kind == Kind::Tab && target == Target::Here {
            let mut tabs = self.tabs.list().iter();
            let url = row.url.as_str();
            let open = tabs.position(|tab| tab.url().is_some_and(|other| other.as_str() == url));
            // It may be gone by now. Then the page opens here.
            if let Some(open) = open {
                return self.switch_to_tab(open);
            }
        }
        if let Ok(url) = Url::parse(&row.url) {
            self.open_typed(url, target);
        }
    }

    /// Shows another tab. An empty one that was only opened to find it goes away.
    fn switch_to_tab(&mut self, index: usize) {
        let from = self.tabs.active();
        self.tabs.select(index);
        let tab = self.tabs.list().get(from);
        if from != index && tab.is_some_and(|tab| tab.url().is_none() && !tab.pinned) {
            self.tabs.close(from);
        }
        self.shown_tab_changed();
    }

    /// Deletes the page of a row from the history. A bookmark of it stays.
    pub fn delete_suggestion(&mut self, index: usize) {
        let Some(row) = self.omnibox.rows.get(index).filter(|row| row.visited) else {
            return;
        };
        let (url, key) = (row.url.clone(), page_key(&row.url));
        self.worker.ask(
            move |store| erased(store.delete_page(&url)),
            |app, erased| {
                app.warn_unless(erased);
                app.renew_icons();
                if app.omnibox.open {
                    app.ask_suggestions();
                }
            },
        );
        let omnibox = &mut self.omnibox;
        omnibox.pages.retain(|page| page_key(&page.url) != key);
        omnibox
            .completion
            .take_if(|page| page_key(&page.url) == key);
        let (moved, chosen) = (omnibox.moved, omnibox.chosen);
        omnibox.moved = false;
        self.rebuild();
        if self.omnibox.typed.is_some() {
            self.show_typed();
        }
        // The keyboard goes on from the same place.
        let last = self.omnibox.rows.len().checked_sub(1);
        if let (true, Some(chosen), Some(last)) = (moved, chosen, last) {
            self.choose_suggestion(chosen.min(last));
        }
    }

    fn suggestion_area(&self) -> Rect {
        let field = match self.start_page() {
            Some(page) => self.start_field_in_window(page),
            None => self.chrome_area(Hit::Address),
        };
        let address = field.unwrap_or_default();
        let y = address.y + address.height + 4.0;
        let height = self.omnibox.rows.len() as f32 * ROW + 2.0 * PADDING;
        rect(address.x, y, address.width, height)
    }

    pub fn suggestion_panel<'a>(&'a self, panel: &mut Panel<'a>) {
        if !self.suggestions_shown() {
            return;
        }
        let area = self.suggestion_area();
        panel.add(area, Look::Box, None);
        for (index, row) in self.omnibox.rows.iter().enumerate() {
            let y = area.y + PADDING + index as f32 * ROW;
            let line = rect(area.x + PADDING, y, area.width - 2.0 * PADDING, ROW);
            if self.omnibox.chosen == Some(index) {
                panel.add(line, Look::ChosenRow, None);
            }
            panel.add(line, Look::Row, Some(Action::OpenSuggestion(index)));
            self.suggestion_row(index, row, line, panel);
        }
    }

    fn suggestion_row<'a>(&'a self, index: usize, row: &'a Row, line: Rect, panel: &mut Panel<'a>) {
        let middle = |x: f32, size: f32| rect(x, line.y + (ROW - size) / 2.0, size, size);
        let icon = middle(line.x + 8.0, 16.0);
        let look = match row.kind {
            Kind::Search => Look::Icon(icons::SEARCH, 0),
            _ => Look::Site(self.site_icon(&row.url)),
        };
        panel.add(icon, look, None);
        let mut end = line.x + line.width - 8.0;
        let hover = line.contains(self.mouse.0, self.mouse.1);
        if row.visited && row.kind == Kind::Page && hover {
            end -= 24.0;
            let delete = Action::DeleteSuggestion(index);
            panel.icon(middle(end, 24.0), icons::STOP, 0, delete);
            end -= 4.0;
        }
        match row.kind {
            Kind::Tab => {
                let label = strings().switch_tab;
                let width = fang_ui::text_width(&self.fonts, Type::Small, label).ceil();
                end -= width + 2.0;
                panel.dim(rect(end, line.y, width + 2.0, ROW), label);
            }
            Kind::Page if row.bookmarked => {
                end -= 18.0;
                panel.add(middle(end, 18.0), Look::Icon(icons::BOOKMARK, 0), None);
            }
            Kind::Page if row.visited => {
                end -= 18.0;
                panel.add(middle(end, 18.0), Look::Icon(icons::HISTORY, 0), None);
            }
            _ => {}
        }
        let x = line.x + 36.0;
        let room = (end - 12.0 - x).max(0.0);
        let [title_marks, detail_marks] = &row.marks;
        let width = marked_width(&self.fonts, Type::Normal, &row.title, title_marks).ceil() + 1.0;
        // A long title leaves some room for the address, which says more about where it leads.
        let width = if row.detail.is_empty() {
            room
        } else {
            width.min(room * 0.65)
        };
        let title = Look::Marked {
            text: &row.title,
            marks: title_marks,
            kind: Type::Normal,
            dim: false,
        };
        panel.add(rect(x, line.y, width, ROW), title, None);
        if !row.detail.is_empty() {
            let detail = Look::Marked {
                text: &row.detail,
                marks: detail_marks,
                kind: Type::Small,
                dim: true,
            };
            let left = x + width + 12.0;
            let area = rect(left, line.y, (x + room - left).max(0.0), ROW);
            panel.add(area, detail, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_addresses_in_any_spelling() {
        let site = "https://www.example.com/";
        for (typed, rest) in [
            ("e", Some("xample.com")),
            ("EXA", Some("mple.com")),
            ("www.e", Some("xample.com")),
            ("https://w", Some("ww.example.com")),
            ("example.com", Some("")),
            ("example.com/", Some("")),
            ("ample", None),
            ("ş", None),
            ("", None),
        ] {
            assert_eq!(missing(typed, site), rest, "{typed}");
        }
        assert_eq!(missing("a.test/x", "http://a.test/X/y/"), Some("/y/"));
        assert!(can_complete("a.test/x") && can_complete("https://a"));
        assert!(!can_complete("a.test/") && !can_complete("a b") && !can_complete("https://"));
    }

    #[test]
    fn marks_what_was_typed() {
        let find = |text: &str, search: &str| {
            let found = marks(text, &words(search)).into_iter();
            found
                .map(|range| text[range].to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(find("Işık ve IŞIK, aşık", "isik"), ["Işık", "IŞIK"]);
        assert_eq!(find("Straße", "se"), ["ße"]);
        assert_eq!(find("banana", "an"), ["an"]);
        assert_eq!(find("rust-lang", "rus rust lang"), ["rust", "lang"]);
        assert_eq!(find("abc", "x"), [""; 0]);
        assert_eq!(find("", "x"), [""; 0]);
    }
}
