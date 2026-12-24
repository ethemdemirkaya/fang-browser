//! Tabs that nobody has seen for a while go to sleep: their page process ends, and the page is
//! loaded again when the tab is shown. If Fang uses more RAM than the person allows, they do
//! so earlier.
//!
//! Nothing here runs all the time. A tab says when it is due, and the RAM is only measured
//! after a page did something, or while its numbers can be seen in the settings.

use super::view::{Panel, rect};
use super::{App, Focus, Inner, Overlay};
use crate::memory;
use crate::strings::strings;
use crate::tabs::{Tab, is_web, typed_address};
use fang_net::Url;
use fang_store::now;
use fang_ui::{TextField, Type};
use std::time::{Duration, Instant};

/// How long after an event the RAM is compared with the limit. Pages come in many pieces.
const LIMIT_DELAY: Duration = Duration::from_secs(2);
/// Time between two measurements for the settings.
const USAGE_STEP: Duration = Duration::from_secs(2);

/// RAM in bytes, rounded up to whole MB, so that it only changes when the text does.
#[derive(Debug, PartialEq, Eq)]
pub struct Usage {
    pub all: u64,
    /// The process with the window.
    pub browser: u64,
    /// Awake tabs with a page, by [`Tab::id`].
    pub tabs: Vec<(u64, u64)>,
}

#[derive(Default)]
pub struct AwakeDialog {
    pub site: TextField,
    /// The last try to add it was refused.
    invalid: bool,
}

/// How many of these tabs have to sleep, from the first one on, to get below the limit.
fn surplus(mut used: u64, limit: u64, tabs: &[u64]) -> usize {
    let needed = tabs.iter().take_while(|memory| {
        let over = used > limit;
        used = used.saturating_sub(**memory);
        over
    });
    needed.count()
}

/// Whether a host is this site or a part of it.
fn belongs(host: &str, site: &str) -> bool {
    let rest = host.strip_suffix(site);
    rest.is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}

/// The site that a person means, without "www.", which most people leave out.
fn site_of(url: &Url) -> Option<&str> {
    let host = url.host_str().filter(|_| is_web(url))?;
    Some(host.strip_prefix("www.").unwrap_or(host))
}

impl App {
    /// Whether the page of a tab may leave the memory. Everything that keeps a tab awake
    /// belongs here: later also sound and calls. Downloads do not need their tab.
    fn may_sleep(&self, tab: &Tab) -> bool {
        tab.hidden_since.is_some()
            && tab.has_page()
            && tab.request.is_none()
            // What was typed would be lost, and the answer to a form would need it once more.
            && !tab.loaded.as_ref().is_some_and(|page| page.has_input())
            && !tab.would_send()
            // Waking up must not send a password that nobody entered again.
            && !tab.is_secret()
            && !tab.url().is_some_and(|url| self.keeps_awake(url))
    }

    /// Whether the person wants the tabs of this site to stay awake.
    pub fn keeps_awake(&self, url: &Url) -> bool {
        let host = url.host_str().unwrap_or_default();
        self.awake.iter().any(|site| belongs(host, site))
    }

    /// Tabs that may sleep, the one that was hidden first at the start.
    pub fn sleepy(&self) -> Vec<(Instant, usize)> {
        let tabs = self.tabs.list().iter().enumerate();
        let tabs = tabs.filter(|(_, tab)| self.may_sleep(tab));
        let mut tabs: Vec<_> = tabs
            .filter_map(|(index, tab)| Some((tab.hidden_since?, index)))
            .collect();
        tabs.sort();
        tabs
    }

    fn sleep_after(&self) -> Option<Duration> {
        let minutes = self.settings.sleep_minutes as u64;
        (minutes > 0).then(|| Duration::from_secs(minutes * 60))
    }

    /// When [`Self::sleep_tabs`] has something to do.
    pub fn next_sleep(&self) -> Option<Instant> {
        let due = self.sleep_after().and_then(|after| {
            let (hidden, _) = *self.sleepy().first()?;
            Some(hidden + after)
        });
        due.into_iter().chain(self.limit_at).min()
    }

    pub fn sleep_tabs(&mut self, now: Instant) {
        if let Some(after) = self.sleep_after() {
            for (hidden, index) in self.sleepy() {
                if hidden + after <= now {
                    self.put_to_sleep(index);
                }
            }
        }
        if self.limit_at.take_if(|at| *at <= now).is_some()
            && let Some(used) = memory::used()
        {
            let tabs = self.sleepy();
            let memory = |(_, index): &(_, usize)| self.tabs.list()[*index].memory();
            let sizes: Vec<_> = tabs.iter().map(|tab| memory(tab).unwrap_or(0)).collect();
            let limit = (self.settings.ram_limit as u64) << 20;
            for (_, index) in &tabs[..surplus(used, limit, &sizes)] {
                self.put_to_sleep(*index);
            }
        }
    }

    fn put_to_sleep(&mut self, index: usize) {
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.sleep();
            self.redraw_top();
        }
    }

    /// Something happened that can need RAM. If there is a limit, looks at it soon.
    pub fn watch_limit(&mut self) {
        if self.settings.ram_limit > 0 && self.limit_at.is_none() && !self.sleepy().is_empty() {
            self.limit_at = Some(Instant::now() + LIMIT_DELAY);
        }
    }

    // The numbers in the settings.

    fn measure(&self) -> Option<Usage> {
        let whole = |bytes: u64| bytes.next_multiple_of(1 << 20);
        let tabs = self.tabs.list().iter();
        Some(Usage {
            all: whole(memory::used()?),
            browser: whole(memory::own()?),
            tabs: tabs
                .filter_map(|tab| Some((tab.id, whole(tab.memory()?))))
                .collect(),
        })
    }

    /// When the numbers in the settings are out of date. Nothing if nobody can see them.
    pub fn next_usage(&self) -> Option<Instant> {
        let Some(Inner::Settings(page)) = &self.inner else {
            return None;
        };
        let window = self.window.as_ref();
        let hidden = window.is_some_and(|window| window.is_minimized() == Some(true));
        let due = page.measured.map_or(self.started, |at| at + USAGE_STEP);
        (page.shows_usage() && !hidden).then_some(due)
    }

    pub fn renew_usage(&mut self, now: Instant) {
        if self.next_usage().is_none_or(|at| at > now) {
            return;
        }
        let usage = self.measure();
        if let Some(Inner::Settings(page)) = &mut self.inner {
            page.measured = Some(now);
            if page.usage != usage {
                page.usage = usage;
                self.redraw();
            }
        }
    }

    /// RAM that all sleeping tabs together gave back.
    pub fn saved_memory(&self) -> u64 {
        self.tabs.list().iter().filter_map(|tab| tab.saved).sum()
    }

    // Sites whose tabs stay awake.

    pub fn add_awake_site(&mut self) {
        self.overlay = Overlay::Awake(AwakeDialog::default());
        self.focus = Focus::Name;
    }

    /// Adds the site of the dialog, or shows the dialog again if it is none.
    pub fn save_awake_site(&mut self, dialog: AwakeDialog) {
        let url = typed_address(dialog.site.text());
        if let Some(site) = url.as_ref().and_then(site_of) {
            self.focus = Focus::Page;
            self.set_awake(site.to_owned(), true);
        } else {
            self.overlay = Overlay::Awake(AwakeDialog {
                invalid: true,
                ..dialog
            });
        }
    }

    pub fn remove_awake_site(&mut self, index: usize) {
        if let Some(site) = self.awake.get(index) {
            self.set_awake(site.clone(), false);
        }
    }

    /// From the menu of a tab.
    pub fn toggle_awake(&mut self, index: usize) {
        let Some(url) = self.tabs.list().get(index).and_then(Tab::url) else {
            return;
        };
        if !self.keeps_awake(url) {
            if let Some(site) = site_of(url) {
                self.set_awake(site.to_owned(), true);
            }
            return;
        }
        let host = url.host_str().unwrap_or_default();
        let sites = self.awake.iter().filter(|site| belongs(host, site));
        for site in sites.cloned().collect::<Vec<_>>() {
            self.set_awake(site, false);
        }
    }

    fn set_awake(&mut self, site: String, on: bool) {
        self.awake.retain(|other| *other != site);
        let address = format!("https://{site}/");
        if on {
            self.awake.push(site);
            self.awake.sort();
        }
        self.worker
            .run(move |store| store.set_awake(&address, on, now()));
        self.relayout();
    }

    pub fn awake_panel<'a>(&'a self, dialog: &'a AwakeDialog, panel: &mut Panel<'a>) {
        let text = strings();
        let inside = self.dialog_box(460.0, 200.0, panel);
        let (x, y, width) = (inside.x, inside.y, inside.width);
        panel.text(rect(x, y, width, 28.0), text.awake_sites, Type::Title);
        panel.dim(rect(x, y + 36.0, width, 18.0), text.address);
        let area = rect(x, y + 56.0, width, 32.0);
        panel.field(area, &dialog.site, "example.com", Focus::Name, self.focus);
        if dialog.invalid {
            let area = rect(x, y + 94.0, width, 18.0);
            panel.text(area, text.not_a_site, Type::Small);
        }
        self.dialog_buttons(inside, text.add, panel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unloads_no_more_than_needed() {
        assert_eq!(surplus(100, 100, &[10, 10]), 0);
        assert_eq!(surplus(101, 100, &[10, 10]), 1);
        assert_eq!(surplus(115, 100, &[10, 10, 10]), 2);
        assert_eq!(surplus(500, 100, &[10, 10]), 2);
        assert_eq!(surplus(500, 100, &[]), 0);
        assert_eq!(surplus(5, 0, &[10, 10]), 1);
    }

    #[test]
    fn a_site_includes_its_parts() {
        assert!(belongs("mail.example.com", "example.com"));
        assert!(belongs("example.com", "example.com"));
        assert!(!belongs("notexample.com", "example.com"));
        assert!(!belongs("com", "example.com"));
        let site = |text| {
            typed_address(text)
                .as_ref()
                .and_then(site_of)
                .map(str::to_owned)
        };
        assert_eq!(site("WWW.Example.com/a?b").as_deref(), Some("example.com"));
        assert_eq!(site("localhost:80").as_deref(), Some("localhost"));
        assert_eq!(site("two words"), None);
        assert_eq!(site("fang://settings"), None);
    }
}
