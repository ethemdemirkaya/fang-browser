//! The button of the shields in the address bar and the panel under it, and what the person
//! changes about filter lists and sites. Everything here comes from the person: a page can
//! only cause that something is counted.

use super::history::date;
use super::options::Chapter;
use super::view::{Panel, rect};
use super::{Action, App, Focus, Overlay};
use crate::filters::{self, Filters, Status};
use crate::loader::Loader;
use crate::page::Reload;
use crate::strings::{Strings, strings};
use crate::tabs::is_web;
use fang_net::Url;
use fang_shields::{Blocking, Cookies, Entry, Https, Kind, LISTS, SiteRules, site};
use fang_store::now;
use fang_ui::{Button, Hit, Look, ShieldsView, TextField, Type, icons, text_width};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

const WIDTH: f32 = 360.0;
const PADDING: f32 = 18.0;
const LINE: f32 = 18.0;
const ROW: f32 = 34.0;
const CHOICE: f32 = 28.0;
/// Lines of the list of blocked addresses.
const MAX_SHOWN: usize = 60;
/// A site that is opened again soon was not really closed. Signing in with another site, for
/// example, leaves both for a moment.
const FORGET_AFTER: Duration = Duration::from_secs(30);
/// How often to look whether a filter list is old. That needs no network.
const LISTS_EVERY: Duration = Duration::from_secs(3 * 60 * 60);

/// A control of the panel with several choices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Blocking,
    Https,
    Cookies,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Blocking(Blocking),
    Https(Https),
    Cookies(Cookies),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    Shields,
    Scripts,
    Fingerprint,
    Forget,
}

/// What a click in the panel, or in the settings of the shields, does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    // In the panel, for its site.
    Toggle(Switch),
    Choose(Choice),
    /// Shows or hides the choices of a control.
    Open(Control),
    /// Shows or hides the blocked addresses.
    List,
    Advanced,
    /// Opens a chapter of the settings.
    Settings(Chapter),
    // In the settings.
    RemoveSite(usize),
    /// Turns a known filter list on or off.
    FilterList(usize),
    AddList,
    AddRule,
    RemoveList(usize),
    RemoveRule(usize),
    UpdateLists,
}

/// The panel. It shows what counts for the page, so it has only little state of its own.
pub struct ShieldsPanel {
    url: Url,
    open: Option<Control>,
    list: bool,
    scroll: f32,
}

/// Asks for the address of a filter list, or for a rule.
pub struct FilterDialog {
    rule: bool,
    pub field: TextField,
    /// The last try to save it was refused.
    invalid: bool,
}

/// Cookies and files that have to go when their site is closed.
#[derive(Default)]
pub struct Leaving {
    /// Registrable domains that were open and that must be forgotten.
    seen: BTreeSet<String>,
    /// Those of them that are closed now.
    gone: BTreeSet<String>,
    at: Option<Instant>,
}

fn kind_name(kind: Kind, text: &Strings) -> &'static str {
    match kind {
        Kind::Document | Kind::Frame => text.kind_page,
        Kind::Script => text.kind_script,
        Kind::Style => text.kind_style,
        Kind::Image => text.kind_image,
        _ => text.kind_other,
    }
}

fn blocking_name(blocking: Blocking, text: &Strings) -> &'static str {
    match blocking {
        Blocking::Off => text.blocking_off,
        Blocking::Standard => text.blocking_standard,
        Blocking::Aggressive => text.blocking_aggressive,
    }
}

fn https_name(https: Https, text: &Strings) -> &'static str {
    match https {
        Https::Off => text.blocking_off,
        Https::Standard => text.blocking_standard,
        Https::Strict => text.https_strict,
    }
}

fn cookies_name(cookies: Cookies, text: &Strings) -> &'static str {
    match cookies {
        Cookies::Allow => text.cookies_allow,
        Cookies::BlockThirdParty => text.cookies_third,
        Cookies::BlockAll => text.cookies_all,
    }
}

/// What is different on a site, in one line.
pub fn describe(rules: &SiteRules) -> String {
    let text = strings();
    let on = |name: &'static str, on: Option<bool>| {
        let state = |on| if on { "✓" } else { "✗" };
        on.map(|on| format!("{name} {}", state(on)))
    };
    let named = |name: &str, value: Option<&str>| value.map(|value| format!("{name}: {value}"));
    let blocking = rules.blocking.map(|value| blocking_name(value, text));
    let https = rules.https.map(|value| https_name(value, text));
    let cookies = rules.cookies.map(|value| cookies_name(value, text));
    let parts = [
        rules.off.then(|| text.site_off.to_owned()),
        named(text.blocking, blocking),
        named(text.upgrade_https, https),
        named(text.cookies, cookies),
        on(text.no_scripts, rules.no_scripts),
        on(text.hide_fingerprint, rules.hide_fingerprint),
        on(text.forget_site, rules.forget),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// How the last download of a list went.
pub fn list_state(url: &str) -> String {
    let text = strings();
    match filters::status(url) {
        Some(Status::Loaded(time)) => text.list_updated.replace("{}", &date(time, text)),
        Some(Status::Failed(why)) => text.list_failed.replace("{}", &why),
        None => text.list_waiting.to_owned(),
    }
}

/// `None` if the choice is the one for all sites, so that the site follows later changes.
fn own<T: PartialEq>(choice: T, general: T) -> Option<T> {
    (choice != general).then_some(choice)
}

impl App {
    /// What the button in the address bar shows.
    pub fn shields_view(&self) -> Option<ShieldsView> {
        let tab = self.tabs.current();
        let url = tab.url().filter(|url| is_web(url))?;
        let log = tab.loaded.as_ref().map(|loaded| &loaded.log);
        Some(ShieldsView {
            on: !Loader::shared().shields().site_rules(url).off,
            count: log.map_or(0, |log| log.count()),
        })
    }

    pub fn open_shields(&mut self) {
        let url = self.tabs.current().url().filter(|url| is_web(url));
        let Some(url) = url.cloned() else { return };
        self.overlay = Overlay::Shields(ShieldsPanel {
            url,
            open: None,
            list: false,
            scroll: 0.0,
        });
        self.redraw();
    }

    /// The page may lead to another site while the panel is open.
    pub fn follow_shields(&mut self) {
        let Overlay::Shields(panel) = &mut self.overlay else {
            return;
        };
        match self.tabs.current().url().filter(|url| is_web(url)) {
            Some(url) if site(url) == site(&panel.url) => panel.url = url.clone(),
            _ => self.overlay = Overlay::None,
        }
    }

    pub fn do_shields(&mut self, what: Do) {
        match what {
            Do::Toggle(switch) => self.change_site(|rules, all| match switch {
                Switch::Shields => rules.off = !rules.off,
                Switch::Scripts => {
                    let on = !rules.no_scripts.unwrap_or(all.no_scripts);
                    rules.no_scripts = own(on, all.no_scripts);
                }
                Switch::Fingerprint => {
                    let on = !rules.hide_fingerprint.unwrap_or(all.hide_fingerprint);
                    rules.hide_fingerprint = own(on, all.hide_fingerprint);
                }
                Switch::Forget => {
                    let on = !rules.forget.unwrap_or(all.forget);
                    rules.forget = own(on, all.forget);
                }
            }),
            Do::Choose(choice) => self.change_site(|rules, all| match choice {
                Choice::Blocking(value) => rules.blocking = own(value, all.blocking),
                Choice::Https(value) => rules.https = own(value, all.https),
                Choice::Cookies(value) => rules.cookies = own(value, all.cookies),
            }),
            Do::Open(control) => {
                if let Overlay::Shields(panel) = &mut self.overlay {
                    panel.open = (panel.open != Some(control)).then_some(control);
                }
            }
            Do::List => {
                if let Overlay::Shields(panel) = &mut self.overlay {
                    panel.list = !panel.list;
                }
            }
            Do::Advanced => self.advanced = !self.advanced,
            Do::Settings(chapter) => {
                self.close_overlay();
                self.act(Action::ShowSettings(chapter));
            }
            Do::RemoveSite(index) => {
                let sites = Loader::shared().shields().sites();
                if let Some((site, _)) = sites.get(index) {
                    self.save_site(site.clone(), SiteRules::default());
                }
            }
            Do::FilterList(index) => {
                if let Some(list) = LISTS.get(index) {
                    self.change_filters(|filters| filters.toggle(list));
                }
            }
            Do::AddList | Do::AddRule => {
                self.overlay = Overlay::Filter(FilterDialog {
                    rule: what == Do::AddRule,
                    field: TextField::default(),
                    invalid: false,
                });
                self.focus = Focus::Name;
            }
            Do::RemoveList(index) => self.change_filters(|filters| {
                if index < filters.lists.len() {
                    filters.lists.remove(index);
                }
            }),
            Do::RemoveRule(index) => self.change_filters(|filters| {
                if index < filters.rules.len() {
                    filters.rules.remove(index);
                }
            }),
            Do::UpdateLists => self.update_filters(true),
        }
        self.scroll_shields(0.0);
        // The settings may be shorter now.
        self.scroll_by(0.0);
    }

    /// Changes the rules for the site of the panel and loads the page again.
    fn change_site(&mut self, change: impl FnOnce(&mut SiteRules, &fang_shields::Settings)) {
        let Overlay::Shields(panel) = &self.overlay else {
            return;
        };
        let shields = Loader::shared().shields();
        let mut rules = shields.site_rules(&panel.url);
        change(&mut rules, &shields.settings());
        self.save_site(site(&panel.url).to_owned(), rules);
        // This asks first if it sends a form again.
        self.reload(self.tabs.active(), Reload::Page);
    }

    fn save_site(&mut self, site: String, rules: SiteRules) {
        Loader::shared().shields().set_site_rules(&site, rules);
        let value = (!rules.is_empty()).then(|| rules.text());
        self.worker
            .run(move |store| store.set_shields(&site, value.as_deref(), now()));
        self.follow_sites();
    }

    // Filter lists.

    fn change_filters(&mut self, change: impl FnOnce(&mut Filters)) {
        change(&mut self.filters);
        let filters = self.filters.clone();
        self.worker.run_setting(move |store| filters.write(store));
        self.update_filters(false);
    }

    pub fn save_filter(&mut self, dialog: FilterDialog) {
        let mut new = self.filters.clone();
        let line = dialog.field.text();
        let added = if dialog.rule {
            new.add_rule(line)
        } else {
            new.add_list(line)
        };
        if added {
            self.focus = Focus::Page;
            self.change_filters(|filters| *filters = new);
        } else {
            self.overlay = Overlay::Filter(FilterDialog {
                invalid: true,
                ..dialog
            });
        }
    }

    /// Loads filter lists that are old. A private window leaves that to the others. If there are
    /// no rules at all yet, it makes some in its memory.
    pub fn renew_filters(&mut self) {
        if !self.private {
            self.lists_at = Some(Instant::now() + LISTS_EVERY);
            self.load_filters(false, true);
        } else if !Loader::shared().has_rules() {
            self.load_filters(false, false);
        }
    }

    /// The person changed the lists, or wants all of them again.
    fn update_filters(&mut self, fresh: bool) {
        if !self.private {
            self.lists_at = Some(Instant::now() + LISTS_EVERY);
        }
        self.load_filters(fresh, true);
    }

    /// Uses the new rules when they are ready. All of that happens in the background.
    fn load_filters(&mut self, fresh: bool, keep: bool) {
        let (filters, send) = (self.filters.clone(), self.send.clone());
        std::thread::spawn(move || {
            filters::update(Loader::shared(), &filters, fresh, keep);
            // The settings show when that was.
            send(super::Event::Answer(Box::new(|_| {})));
        });
    }

    // Forgetting sites.

    fn open_sites(&self) -> BTreeSet<String> {
        let urls = self.tabs.list().iter().flat_map(|tab| {
            let shown = tab.loaded.as_ref().map(|loaded| &loaded.url);
            tab.url().into_iter().chain(shown)
        });
        let web = urls.filter(|url| is_web(url));
        web.map(|url| site(url).to_owned()).collect()
    }

    /// Notes which sites are open, and which of the others have to be forgotten soon.
    pub fn follow_sites(&mut self) {
        let shields = Loader::shared().shields();
        if !shields.forgets() {
            self.leaving = Leaving::default();
            return;
        }
        let open = self.open_sites();
        let leaving = &mut self.leaving;
        let forget = open.iter().filter(|site| shields.forgets_site(site));
        leaving.seen.extend(forget.cloned());
        let gone: BTreeSet<_> = leaving.seen.difference(&open).cloned().collect();
        if gone != leaving.gone {
            leaving.at = (!gone.is_empty()).then(|| Instant::now() + FORGET_AFTER);
            leaving.gone = gone;
        }
    }

    /// Deletes what the closed sites have stored, if the person wants that.
    pub fn forget_closed(&mut self) {
        let gone = std::mem::take(&mut self.leaving.gone);
        self.leaving.at = None;
        self.leaving.seen.retain(|site| !gone.contains(site));
        let open = self.open_sites();
        self.worker.run(move |store| {
            Loader::shared().forget_closed(&open, &gone);
            Loader::shared().save(store)
        });
    }

    /// The same at the end, when no site is open any more.
    pub fn forget_all_closed(&mut self) {
        if Loader::shared().shields().forgets() {
            let seen = std::mem::take(&mut self.leaving.seen);
            self.worker.run(move |_| {
                Loader::shared().forget_closed(&BTreeSet::new(), &seen);
                Ok(())
            });
        }
    }

    /// When [`Self::tick_shields`] has something to do.
    pub fn shields_due(&self) -> impl Iterator<Item = Instant> {
        self.lists_at.into_iter().chain(self.leaving.at)
    }

    pub fn tick_shields(&mut self) {
        let due = |at: Option<Instant>| at.is_some_and(|at| at <= Instant::now());
        if due(self.lists_at) {
            self.renew_filters();
        }
        if due(self.leaving.at) {
            self.forget_closed();
        }
    }

    // Drawing.

    /// Moves the content of the panel if it does not fit. Returns whether it is open.
    pub fn scroll_shields(&mut self, steps: f32) -> bool {
        let Overlay::Shields(panel) = &self.overlay else {
            return false;
        };
        let (_, height) = self.shields_content(panel);
        let end = (height - self.shields_room().1).max(0.0);
        let Overlay::Shields(panel) = &mut self.overlay else {
            return false;
        };
        panel.scroll = (panel.scroll + steps * 60.0).clamp(0.0, end);
        self.redraw();
        true
    }

    /// Where the panel starts, and how high it can be.
    fn shields_room(&self) -> ((f32, f32), f32) {
        let button = self.chrome_area(Hit::Shields).unwrap_or_default();
        let right = button.x + button.width;
        let width = self.shields_width();
        let left = (right - width).min(self.size.0 - width - 8.0).max(8.0);
        let top = button.y + button.height + 8.0;
        ((left, top), (self.size.1 - top - 8.0).max(80.0))
    }

    fn shields_width(&self) -> f32 {
        WIDTH.min(self.size.0 - 16.0)
    }

    pub fn shields_panel<'a>(&'a self, shields: &'a ShieldsPanel, panel: &mut Panel<'a>) {
        let ((left, top), room) = self.shields_room();
        let (content, height) = self.shields_content(shields);
        let shown = height.min(room);
        let width = self.shields_width();
        panel.add(rect(left, top, width, shown), Look::Box, None);
        for mut element in content.elements {
            element.area.x += left;
            element.area.y += top - shields.scroll;
            // Parts are shown whole or not at all, so nothing sticks out of the box.
            let end = element.area.y + element.area.height;
            if element.area.y >= top - 0.5 && end <= top + shown + 0.5 {
                panel.elements.push(element);
            }
        }
        if height > shown {
            let long = (shown - 12.0) * shown / height;
            let y = top + 6.0 + (shown - 12.0) * shields.scroll / height;
            let color = fang_css::Color {
                a: 90,
                ..fang_css::Color::WHITE
            };
            panel.add(
                rect(left + width - 7.0, y, 4.0, long),
                Look::Shade(color),
                None,
            );
        }
    }

    /// Everything in the panel, from its upper left corner on, and how high that is.
    fn shields_content<'a>(&'a self, shields: &'a ShieldsPanel) -> (Panel<'a>, f32) {
        let text = strings();
        let mut panel = Panel::default();
        let all = Loader::shared().shields().settings();
        let rules = Loader::shared().shields().site_rules(&shields.url);
        let now = rules.with(&all);
        let full = self.shields_width();
        let (x, width) = (PADDING, full - 2.0 * PADDING);
        let mut y = 14.0;
        let line = |panel: &mut Panel, y: f32| {
            panel.add(rect(0.0, y, full, 1.0), Look::Line, None);
        };

        let host = shields.url.host_str().unwrap_or_default();
        panel.text(rect(x, y, width, 24.0), host, Type::Heading);
        y += 32.0;
        let switch = rect(x + width - 54.0, y + 1.0, 54.0, 30.0);
        let row = rect(x - 8.0, y - 5.0, width + 16.0, 42.0);
        let toggle = |switch| Some(Action::Shields(Do::Toggle(switch)));
        panel.add(row, Look::Row, toggle(Switch::Shields));
        let on = !rules.off;
        panel.add(rect(x, y + 2.0, 28.0, 28.0), Look::Shield { on }, None);
        let name = if on {
            text.shields_up
        } else {
            text.shields_down
        };
        let area = rect(x + 38.0, y, width - 38.0 - 62.0, 32.0);
        panel.text(area, name, Type::Normal);
        panel.add(switch, Look::Switch(f32::from(u8::from(on))), None);
        y += 42.0;
        let note = match (on, all.only_ads) {
            (true, true) => text.only_ads_note,
            (true, false) => text.shields_up_note,
            (false, _) => text.shields_down_note,
        };
        y = self.note(&mut panel, note, (x, y, width));
        y += 12.0;

        if on {
            line(&mut panel, y);
            y += 8.0;
            y = self.blocked_part(shields, &mut panel, (x, y, width));
            y += 8.0;
            line(&mut panel, y);
            y += 4.0;
            let area = rect(x - 8.0, y, width + 16.0, ROW);
            let action = Action::Shields(Do::Advanced);
            panel.add(area, Look::Row, Some(action));
            panel.text(rect(x, y, width - 24.0, ROW), text.advanced, Type::Heading);
            let turns = if self.advanced { 3 } else { 1 };
            arrow(&mut panel, (x + width - 14.0, y, ROW), turns);
            y += ROW + 2.0;
            if self.advanced {
                y = self.advanced_part((shields, &now), &mut panel, (x, y, width));
            }
            y += 4.0;
        }

        line(&mut panel, y);
        y += 10.0;
        let mut left = x;
        for (label, chapter) in [
            (text.global_defaults, Chapter::Shields),
            (text.filter_lists, Chapter::Filters),
        ] {
            let button = self.button_width(label);
            if left > x && left + button > x + width {
                (left, y) = (x, y + 38.0);
            }
            let area = rect(left, y, button.min(width), 30.0);
            let action = Action::Shields(Do::Settings(chapter));
            panel.button(area, label, Button::Plain, action);
            left += button + 8.0;
        }
        (panel, y + 30.0 + 14.0)
    }

    /// Small text in several lines. Returns where it ends.
    fn note<'a>(
        &self,
        panel: &mut Panel<'a>,
        note: &'a str,
        (x, mut y, width): (f32, f32, f32),
    ) -> f32 {
        for part in self.wrap(note, width) {
            panel.dim(rect(x, y, width, LINE), part);
            y += LINE;
        }
        y
    }

    /// How much was blocked, and the list of it.
    fn blocked_part<'a>(
        &'a self,
        shields: &ShieldsPanel,
        panel: &mut Panel<'a>,
        (x, mut y, width): (f32, f32, f32),
    ) -> f32 {
        let text = strings();
        let log = self.tabs.current().loaded.as_ref().map(|page| &page.log);
        let count = log.map_or(0, |log| log.count());
        if count == 0 {
            panel.dim(rect(x, y, width, 28.0), text.blocked_nothing);
            y += 28.0;
        } else {
            let row = rect(x - 8.0, y, width + 16.0, 40.0);
            panel.add(row, Look::Row, Some(Action::Shields(Do::List)));
            let shown = count.to_string();
            let number = text_width(&self.fonts, Type::Number, &shown).ceil() + 1.0;
            let number = number.min(width / 2.0);
            panel.text(rect(x, y, number, 40.0), shown, Type::Number);
            let left = x + number + 12.0;
            let area = rect(left, y, x + width - 24.0 - left, 40.0);
            panel.text(area, text.blocked_here, Type::Small);
            let turns = if shields.list { 3 } else { 1 };
            arrow(panel, (x + width - 14.0, y, 40.0), turns);
            y += 42.0;
        }
        if shields.list
            && let Some(log) = log
        {
            y = blocked_list(&log.entries(), panel, (x, y, width));
        }
        let cookies = log.map_or(0, |log| log.cookies());
        if cookies > 0 {
            let label = text.blocked_cookies.replace("{}", &cookies.to_string());
            panel.dim(rect(x, y, width, LINE + 4.0), label);
            y += LINE + 4.0;
        }
        y
    }

    fn advanced_part<'a>(
        &'a self,
        (shields, now): (&ShieldsPanel, &fang_shields::Settings),
        panel: &mut Panel<'a>,
        (x, mut y, width): (f32, f32, f32),
    ) -> f32 {
        let text = strings();
        let blocking = [Blocking::Aggressive, Blocking::Standard, Blocking::Off];
        let https = [Https::Strict, Https::Standard, Https::Off];
        let cookies = [Cookies::BlockThirdParty, Cookies::BlockAll, Cookies::Allow];
        let blocking = blocking.map(|value| {
            let on = value == now.blocking;
            (blocking_name(value, text), Choice::Blocking(value), on)
        });
        let https = https.map(|value| {
            let on = value == now.https;
            (https_name(value, text), Choice::Https(value), on)
        });
        let cookies = cookies.map(|value| {
            let on = value == now.cookies;
            (cookies_name(value, text), Choice::Cookies(value), on)
        });
        for (control, label, choices) in [
            (Control::Blocking, text.blocking, blocking),
            (Control::Https, text.upgrade_https, https),
            (Control::Cookies, text.cookies, cookies),
        ] {
            // The others do nothing in this mode.
            if now.only_ads && control != Control::Blocking {
                continue;
            }
            let row = rect(x - 8.0, y, width + 16.0, ROW);
            let action = Action::Shields(Do::Open(control));
            panel.add(row, Look::Row, Some(action));
            let chosen = choices.iter().find(|(_, _, on)| *on);
            let chosen = chosen.map_or("", |(name, _, _)| *name);
            let size = text_width(&self.fonts, Type::Small, chosen).ceil() + 1.0;
            let end = x + width - 22.0;
            panel.text(rect(x, y, end - size - 8.0 - x, ROW), label, Type::Normal);
            panel.dim(rect(end - size, y, size, ROW), chosen);
            let open = shields.open == Some(control);
            arrow(panel, (x + width - 14.0, y, ROW), if open { 3 } else { 1 });
            y += ROW;
            if !open {
                continue;
            }
            for (name, choice, on) in choices {
                let row = rect(x, y, width, CHOICE);
                let action = Action::Shields(Do::Choose(choice));
                panel.add(row, Look::Row, Some(action));
                let label = name.into();
                let area = rect(x + 10.0, y, width - 20.0, CHOICE);
                panel.add(area, Look::Choice { label, on }, None);
                y += CHOICE;
            }
            y += 6.0;
        }
        if now.only_ads {
            return y;
        }
        for (label, switch, on, note) in [
            (text.forget_site, Switch::Forget, now.forget, ""),
            (
                text.no_scripts,
                Switch::Scripts,
                now.no_scripts,
                if now.no_scripts {
                    text.no_scripts_detail
                } else {
                    ""
                },
            ),
            (
                text.hide_fingerprint,
                Switch::Fingerprint,
                now.hide_fingerprint,
                text.fingerprint_note,
            ),
        ] {
            let row = rect(x - 8.0, y, width + 16.0, ROW);
            let action = Action::Shields(Do::Toggle(switch));
            panel.add(row, Look::Row, Some(action));
            panel.text(rect(x, y, width - 46.0, ROW), label, Type::Normal);
            let place = rect(x + width - 36.0, y + 7.0, 36.0, 20.0);
            panel.add(place, Look::Switch(f32::from(u8::from(on))), None);
            y += ROW;
            if !note.is_empty() {
                y = self.note(panel, note, (x, y, width)) + 4.0;
            }
        }
        y
    }

    pub fn filter_panel<'a>(&'a self, dialog: &'a FilterDialog, panel: &mut Panel<'a>) {
        let text = strings();
        let inside = self.dialog_box(500.0, 202.0, panel);
        let (x, y, width) = (inside.x, inside.y, inside.width);
        let (title, label, example, invalid) = if dialog.rule {
            let example = "||ads.example^$third-party";
            (text.add_rule, text.rule, example, text.rule_invalid)
        } else {
            let example = "https://example.org/list.txt";
            (text.add_list, text.list_address, example, text.list_invalid)
        };
        panel.text(rect(x, y, width, 28.0), title, Type::Title);
        panel.dim(rect(x, y + 36.0, width, 18.0), label);
        let area = rect(x, y + 56.0, width, 32.0);
        panel.field(area, &dialog.field, example, Focus::Name, self.focus);
        if dialog.invalid {
            panel.text(rect(x, y + 94.0, width, 18.0), invalid, Type::Small);
        }
        self.dialog_buttons(inside, text.add, panel);
    }
}

/// A small arrow in the middle of a row. `turns` are quarters: 1 points down and 3 up.
fn arrow(panel: &mut Panel, (x, y, height): (f32, f32, f32), turns: u8) {
    let area = rect(x, y + height / 2.0 - 7.0, 14.0, 14.0);
    panel.add(area, Look::Icon(icons::FORWARD, turns), None);
}

/// Blocked addresses in groups by kind.
fn blocked_list(entries: &[Entry], panel: &mut Panel, (x, mut y, width): (f32, f32, f32)) -> f32 {
    let text = strings();
    let mut names: Vec<_> = entries.iter().map(|e| kind_name(e.kind, text)).collect();
    names.sort_unstable();
    names.dedup();
    let mut left = MAX_SHOWN;
    for name in names {
        if left == 0 {
            break;
        }
        panel.text(rect(x, y, width, 22.0), name, Type::Small);
        y += 22.0;
        let group = entries.iter().filter(|e| kind_name(e.kind, text) == name);
        for entry in group.take(left) {
            // The scheme is the same nearly everywhere and takes the room of the host.
            let address = entry.address.split_once("://").map_or("", |(_, rest)| rest);
            let count = match entry.count {
                1 => String::new(),
                count => format!("{count}× "),
            };
            let area = rect(x + 10.0, y, width - 10.0, LINE);
            panel.dim(area, format!("{count}{address}"));
            y += LINE;
            left -= 1;
        }
        y += 4.0;
    }
    if entries.len() > MAX_SHOWN {
        let more = (entries.len() - MAX_SHOWN).to_string();
        let area = rect(x, y, width, LINE);
        panel.dim(area, text.blocked_more.replace("{}", &more));
        y += LINE + 4.0;
    }
    y
}
