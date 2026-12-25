use crate::{Result, Store};
use rusqlite::{Connection, OptionalExtension};

/// A setting with its type and default, for example [`keys::HISTORY_DAYS`].
pub struct Key<T> {
    name: &'static str,
    default: fn() -> T,
}

/// A type that settings can have.
pub trait Value: Sized {
    fn parse(text: &str) -> Option<Self>;
    fn text(&self) -> String;
}

impl Value for bool {
    fn parse(text: &str) -> Option<Self> {
        text.parse().ok()
    }
    fn text(&self) -> String {
        self.to_string()
    }
}

impl Value for i64 {
    fn parse(text: &str) -> Option<Self> {
        text.parse().ok()
    }
    fn text(&self) -> String {
        self.to_string()
    }
}

impl Value for String {
    fn parse(text: &str) -> Option<Self> {
        Some(text.to_owned())
    }
    fn text(&self) -> String {
        self.clone()
    }
}

/// All settings. A name must never be used again for something else.
pub mod keys {
    use super::Key;

    macro_rules! keys {
        ($($(#[$doc:meta])* $name:ident: $type:ty = $text:literal, $default:expr;)*) => {
            $($(#[$doc])* pub const $name: Key<$type> = Key { name: $text, default: || $default };)*
        };
    }

    keys! {
        /// `id` of the search engine for the address bar.
        SEARCH_ENGINE: String = "search.engine", "brave".into();
        /// Send what is typed to the search engine for suggestions. Off for privacy (OMN-03).
        SEARCH_SUGGESTIONS: bool = "search.suggestions", false;
        /// The same two for private windows.
        PRIVATE_ENGINE: String = "search.private_engine", "brave".into();
        PRIVATE_SUGGESTIONS: bool = "search.private_suggestions", false;
        SUGGEST_HISTORY: bool = "suggest.history", true;
        SUGGEST_BOOKMARKS: bool = "suggest.bookmarks", true;
        /// Tabs that are already open.
        SUGGEST_TABS: bool = "suggest.tabs", true;
        /// The sites that are used most, before anything is typed.
        SUGGEST_SITES: bool = "suggest.sites", true;
        /// Days to keep history; 0 keeps it forever.
        HISTORY_DAYS: i64 = "history.days", 90;
        CLEAR_ON_EXIT: bool = "history.clear_on_exit", false;
        /// Open the tabs of the last time at the start.
        RESTORE_SESSION: bool = "session.restore", true;
        /// Set while tabs are brought back after a crash. Still set at the next start, it means
        /// that one of them probably causes the crash.
        RECOVERING: bool = "session.recovering", false;
        /// When to show the bookmark bar: `always`, `new_tab` or `never`.
        BOOKMARK_BAR: String = "bookmarks.bar", "new_tab".into();
        /// Ask before several tabs are closed at once.
        WARN_CLOSE: bool = "tabs.warn_close", true;
        /// Closing the last tab closes the window; otherwise a new tab takes its place.
        LAST_TAB_CLOSES: bool = "tabs.last_closes_window", true;
        /// Empty for the new tab page.
        HOME_PAGE: String = "home.page", String::new();
        /// Empty for the Downloads folder of Windows.
        DOWNLOAD_FOLDER: String = "download.folder", String::new();
        DOWNLOAD_ASK: bool = "download.ask", false;
        /// Background of the new tab page: `rotate`, `plain` or the number of a picture.
        START_PICTURE: String = "start.picture", "rotate".into();
        START_CLOCK: bool = "start.clock", true;
        START_SITES: bool = "start.sites", true;
        START_NUMBERS: bool = "start.numbers", true;
        /// Hosts that must not be shown on the new tab page, one per line.
        START_HIDDEN: String = "start.hidden", String::new();
        /// Requests that were blocked in all sessions together.
        BLOCKED: i64 = "shields.blocked", 0;
        /// `off`, `standard` or `aggressive`.
        BLOCKING: String = "shields.blocking", "standard".into();
        /// The switch of older versions. It only counts while [`HTTPS`] is empty.
        UPGRADE_HTTPS: bool = "shields.upgrade_https", true;
        /// `off`, `standard` or `strict`.
        HTTPS: String = "shields.https", String::new();
        /// `allow`, `third_party` or `all`.
        COOKIES: String = "shields.cookies", "third_party".into();
        NO_SCRIPTS: bool = "shields.no_scripts", false;
        HIDE_FINGERPRINT: bool = "shields.hide_fingerprint", true;
        /// Delete cookies and files of a site when its last tab is closed.
        FORGET: bool = "shields.forget", false;
        /// Only block ads and trackers, and change nothing else about pages.
        ONLY_ADS: bool = "shields.only_ads", false;
        /// Names of filter lists with `+` or `-` in front, one per line. Others keep their
        /// default.
        LISTS: String = "shields.lists", String::new();
        /// Addresses of other filter lists, one per line.
        OWN_LISTS: String = "shields.own_lists", String::new();
        /// Own filter rules, one per line.
        OWN_RULES: String = "shields.own_rules", String::new();
        STRIP_TRACKING: bool = "shields.strip_tracking", true;
        DEBOUNCE: bool = "shields.debounce", true;
        /// Tabs that nobody has seen for this many minutes go to sleep; 0 is never (RAM-02).
        SLEEP_MINUTES: i64 = "ram.sleep_minutes", 30;
        /// RAM limit for all tabs in MB; 0 is no limit (RAM-04).
        RAM_LIMIT_MB: i64 = "ram.limit_mb", 0;
        /// Who finds the addresses of sites: `windows`, `automatic` or `strict` (PRV-08).
        DNS: String = "dns.mode", "windows".into();
        /// Name of a known DNS service, or `own`.
        DNS_SERVICE: String = "dns.service", "cloudflare".into();
        DNS_ADDRESS: String = "dns.address", String::new();
        /// `system`, `off` or `own` (PRV-09).
        PROXY: String = "proxy.mode", "system".into();
        PROXY_SERVER: String = "proxy.server", String::new();
        PROXY_USER: String = "proxy.user", String::new();
        /// The password, encrypted by Windows for this user.
        PROXY_SECRET: String = "proxy.secret", String::new();
        PROXY_EXCEPTIONS: String = "proxy.exceptions", String::new();
        /// Zoom in percent for sites without their own.
        ZOOM: i64 = "zoom", 100;
    }
}

/// Copies the settings for a private window. Those that tell what was open or visited stay
/// behind.
pub fn copy(from: &Connection, to: &Connection) -> Result<()> {
    to.execute("DELETE FROM settings", [])?;
    let mut all = from.prepare(
        "SELECT key, value FROM settings
         WHERE key NOT IN ('session.running', 'session.recovering', 'shields.blocked',
                           'start.hidden')",
    )?;
    let mut rows = all.query([])?;
    while let Some(row) = rows.next()? {
        let (key, value): (String, String) = row.try_into()?;
        to.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)",
            (key, value),
        )?;
    }
    Ok(())
}

impl Store {
    /// Reads a setting. A missing or unreadable value gives the default.
    pub fn setting<T: Value>(&self, key: &Key<T>) -> Result<T> {
        let text: Option<String> = self
            .db
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                [key.name],
                |row| row.get(0),
            )
            .optional()?;
        Ok(text
            .and_then(|text| T::parse(&text))
            .unwrap_or_else(key.default))
    }

    pub fn set_setting<T: Value>(&mut self, key: &Key<T>, value: &T) -> Result<()> {
        self.db.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            (key.name, value.text()),
        )?;
        Ok(())
    }

    /// Goes back to the default, also if a later version changes it.
    pub fn reset_setting<T>(&mut self, key: &Key<T>) -> Result<()> {
        self.db
            .execute("DELETE FROM settings WHERE key = ?1", [key.name])?;
        Ok(())
    }
}
