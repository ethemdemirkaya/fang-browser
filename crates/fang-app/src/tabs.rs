//! Open tabs and where they have been. Knows nothing about windows or drawing.

use crate::page::Loaded;
use fang_layout::Page;
use fang_net::{Url, parse_address};

const SEARCH: &str = "https://search.brave.com/search";
const MAX_CLOSED: usize = 25;
const ZOOM_STEPS: [f32; 13] = [
    0.25, 0.33, 0.5, 0.67, 0.75, 0.9, 1.0, 1.1, 1.25, 1.5, 2.0, 3.0, 4.0,
];

pub struct Tab {
    /// Visited addresses. Empty for a new tab.
    history: Vec<Url>,
    at: usize,
    /// The page with the link that led here. Servers and shields treat such visits
    /// differently from typed addresses.
    pub from: Option<Url>,
    /// The running download, if any. Answers with another number are too late.
    pub request: Option<u64>,
    pub loaded: Option<Box<Loaded>>,
    /// The request that `loaded` came from.
    shown: Option<u64>,
    /// The layout. Only the visible tab has one, to save memory.
    pub page: Option<Page>,
    pub scroll: f32,
    pub zoom: f32,
}

impl Tab {
    fn new(url: Option<Url>) -> Self {
        Self {
            history: url.into_iter().collect(),
            at: 0,
            from: None,
            request: None,
            loaded: None,
            shown: None,
            page: None,
            scroll: 0.0,
            zoom: 1.0,
        }
    }

    pub fn url(&self) -> Option<&Url> {
        self.history.get(self.at)
    }

    pub fn can_travel(&self, forward: bool) -> bool {
        if forward {
            self.at + 1 < self.history.len()
        } else {
            self.at > 0
        }
    }

    /// Goes one step back or forward. Returns whether there was one.
    pub fn travel(&mut self, forward: bool) -> bool {
        let can = self.can_travel(forward);
        if can {
            self.from = None;
            self.at = if forward { self.at + 1 } else { self.at - 1 };
        }
        can
    }

    pub fn go(&mut self, url: Url) {
        if self.url() == Some(&url) {
            return;
        }
        self.history.truncate(self.at + 1);
        self.history.push(url);
        self.at = self.history.len() - 1;
    }

    /// Shows a page that has arrived, or the part of it that has arrived so far.
    pub fn show(&mut self, mut loaded: Box<Loaded>) {
        if self.shown != self.request {
            self.scroll = 0.0;
        } else if let Some(old) = self.loaded.take() {
            loaded.replace(*old);
        }
        self.shown = self.request;
        if loaded.complete {
            self.request = None;
        }
        // Going back must not land on an address that only redirects.
        if let Some(url) = self.history.get_mut(self.at) {
            *url = loaded.url.clone();
        }
        self.loaded = Some(loaded);
        self.page = None;
    }

    pub fn shown(&self) -> Option<u64> {
        self.shown
    }

    /// The title, or else the address. `None` for a new tab.
    pub fn title(&self) -> Option<&str> {
        let url = self.url()?;
        match &self.loaded {
            Some(loaded) if loaded.url == *url && !loaded.title.is_empty() => Some(&loaded.title),
            _ => Some(url.as_str()),
        }
    }

    pub fn step_zoom(&mut self, closer: bool) {
        let next = if closer {
            ZOOM_STEPS.iter().find(|step| **step > self.zoom + 0.01)
        } else {
            ZOOM_STEPS
                .iter()
                .rev()
                .find(|step| **step < self.zoom - 0.01)
        };
        self.zoom = next.copied().unwrap_or(self.zoom);
    }
}

/// The tabs of a window. There is always at least one.
pub struct Tabs {
    list: Vec<Tab>,
    active: usize,
    closed: Vec<Url>,
}

impl Tabs {
    pub fn new(url: Option<Url>) -> Self {
        Self {
            list: vec![Tab::new(url)],
            active: 0,
            closed: Vec::new(),
        }
    }

    pub fn list(&self) -> &[Tab] {
        &self.list
    }

    pub fn active(&self) -> usize {
        self.active
    }

    pub fn current(&self) -> &Tab {
        &self.list[self.active]
    }

    pub fn current_mut(&mut self) -> &mut Tab {
        &mut self.list[self.active]
    }

    pub fn by_request(&mut self, request: u64) -> Option<&mut Tab> {
        self.list
            .iter_mut()
            .find(|tab| tab.request == Some(request))
    }

    /// The tab that shows the answer to this request.
    pub fn by_page(&mut self, request: u64) -> Option<&mut Tab> {
        self.list.iter_mut().find(|tab| tab.shown == Some(request))
    }

    /// Opens a tab and returns its position. Links open next to the current tab.
    pub fn open(&mut self, url: Option<Url>, background: bool) -> usize {
        let at = if background {
            self.active + 1
        } else {
            self.list.len()
        };
        self.list.insert(at, Tab::new(url));
        if !background {
            self.select(at);
        }
        at
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut Tab> {
        self.list.get_mut(index)
    }

    pub fn select(&mut self, index: usize) {
        if index < self.list.len() && index != self.active {
            // The layout can be made again quickly, so hidden tabs do not keep it.
            if let Some(old) = self.list.get_mut(self.active) {
                old.page = None;
                if let Some(loaded) = &mut old.loaded {
                    loaded.rest();
                }
            }
            self.active = index;
        }
    }

    pub fn step(&mut self, forward: bool) {
        let count = self.list.len();
        let step = if forward { 1 } else { count - 1 };
        self.select((self.active + step) % count);
    }

    /// Closes a tab. Returns `false` if it was the last one, which then stays.
    pub fn close(&mut self, index: usize) -> bool {
        if self.list.len() == 1 {
            return false;
        }
        if index >= self.list.len() {
            return true;
        }
        let tab = self.list.remove(index);
        if let Some(url) = tab.url() {
            if self.closed.len() == MAX_CLOSED {
                self.closed.remove(0);
            }
            self.closed.push(url.clone());
        }
        if index < self.active || self.active == self.list.len() {
            self.active -= 1;
        }
        true
    }

    pub fn reopen(&mut self) -> Option<usize> {
        let url = self.closed.pop()?;
        Some(self.open(Some(url), false))
    }
}

/// Turns typed text into an address: either the address itself or a search.
pub fn typed_address(text: &str) -> Option<Url> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let full = lower.starts_with("http://") || lower.starts_with("https://");
    if !text.contains(char::is_whitespace) && (full || looks_like_host(&lower)) {
        // Development servers on this computer rarely have certificates.
        let local = !full && is_local(&lower);
        let address = if local {
            Url::parse(&format!("http://{text}"))
        } else {
            parse_address(text)
        };
        if let Ok(url) = address {
            return Some(url);
        }
    }
    Url::parse_with_params(SEARCH, [("q", text)]).ok()
}

fn host(text: &str) -> &str {
    let end = text.find(['/', '?', '#']).unwrap_or(text.len());
    let host = &text[..end];
    match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    }
}

fn is_local(text: &str) -> bool {
    let host = host(text);
    host == "localhost" || host.ends_with(".localhost") || host == "127.0.0.1" || host == "[::1]"
}

fn looks_like_host(text: &str) -> bool {
    if is_local(text) {
        return true;
    }
    let host = host(text);
    if host.contains(['@', ':']) {
        return false;
    }
    let parts: Vec<_> = host.split('.').collect();
    let last = parts.last().copied().unwrap_or("");
    let numeric = parts.iter().all(|part| part.parse::<u8>().is_ok());
    // "3.14" is a number, "1.2.3.4" is an address.
    let ending = !last.is_empty() && !last.bytes().all(|b| b.is_ascii_digit());
    parts.iter().all(|part| !part.is_empty())
        && parts.len() > 1
        && (ending || (numeric && parts.len() == 4))
}

/// The address as shown when it is not being edited.
pub fn shown_address(url: &Url) -> &str {
    let text = url.as_str();
    let text = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
        .unwrap_or(text);
    match text.strip_suffix('/') {
        Some(host) if !host.contains('/') => host,
        _ => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn tells_addresses_from_searches() {
        let check = |text, want| assert_eq!(typed_address(text).unwrap().as_str(), want, "{text}");
        check("example.com", "https://example.com/");
        check(" http://a.b/c?d ", "http://a.b/c?d");
        check("localhost:8080/x", "http://localhost:8080/x");
        check("127.0.0.1", "http://127.0.0.1/");
        check("1.2.3.4", "https://1.2.3.4/");
        check("işık.com", "https://xn--ik-hpa7p.com/");
        for search in [
            "3.14",
            "rust",
            "what is example.com",
            "a..b",
            "javascript:alert(1)",
            "a@b.com",
            "hi.",
            "file:///C:/x",
        ] {
            assert_eq!(
                typed_address(search).unwrap().host_str(),
                Some("search.brave.com"),
                "{search}"
            );
        }
        check(
            "ışık & ses",
            "https://search.brave.com/search?q=%C4%B1%C5%9F%C4%B1k+%26+ses",
        );
        assert_eq!(typed_address("  "), None);
    }

    #[test]
    fn shortens_addresses() {
        let check = |text, want| assert_eq!(shown_address(&url(text)), want);
        check("https://example.com/", "example.com");
        check("https://example.com/a/", "example.com/a/");
        check("http://example.com/?q=1", "example.com/?q=1");
    }

    #[test]
    fn remembers_where_a_tab_has_been() {
        let mut tab = Tab::new(None);
        assert!(!tab.travel(false) && !tab.travel(true));
        for page in [
            "https://a.test",
            "https://b.test",
            "https://b.test",
            "https://c.test",
        ] {
            tab.go(url(page));
        }
        assert!(tab.travel(false) && tab.travel(false));
        assert_eq!(tab.url(), Some(&url("https://a.test")));
        assert!(!tab.can_travel(false));
        tab.go(url("https://d.test"));
        assert!(!tab.can_travel(true) && tab.can_travel(false));
    }

    #[test]
    fn keeps_the_right_tab_active() {
        let mut tabs = Tabs::new(Some(url("https://a.test")));
        tabs.open(Some(url("https://b.test")), false);
        tabs.open(Some(url("https://c.test")), false);
        tabs.select(1);
        tabs.close(0);
        assert_eq!(tabs.current().url(), Some(&url("https://b.test")));
        tabs.step(true);
        tabs.close(1);
        assert_eq!(tabs.active(), 0);
        assert!(!tabs.close(0));
        tabs.reopen();
        assert_eq!(tabs.current().url(), Some(&url("https://c.test")));
        assert_eq!(tabs.open(None, true), 2);
        assert_eq!(tabs.active(), 1);
        tabs.step(false);
        tabs.step(false);
        assert_eq!(tabs.active(), 2);
    }

    #[test]
    fn zooms_in_steps() {
        let mut tab = Tab::new(None);
        tab.step_zoom(true);
        assert_eq!(tab.zoom, 1.1);
        for _ in 0..20 {
            tab.step_zoom(false);
        }
        assert_eq!(tab.zoom, 0.25);
    }
}
