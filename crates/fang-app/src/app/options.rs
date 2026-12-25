//! The page with the settings: chapters at the left, and cards with rows at the right.
//! It only has what works.

use super::card::asleep;
use super::network::Change;
use super::shields::{Do, describe, list_state};
use super::sleep::Usage;
use super::start::megabytes;
use super::view::{GROUND, Panel, rect};
use super::{Action, App, Focus, Inner};
use crate::backdrop;
use crate::loader::Loader;
use crate::profile::{Backdrop, BarMode, Settings};
use crate::strings::strings;
use crate::tabs::{Tab, zoom_step};
use fang_css::Color;
use fang_paint::Flat;
use fang_shields::{Blocking, Cookies, Https, LISTS};
use fang_store::fold;
use fang_ui::{Button, CARD, Look, MOON, NETWORK, TextField, Type, icons, text_width};
use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

const HEADER: f32 = 76.0;
const ROW: f32 = 60.0;
const ENGINE: f32 = 42.0;
const CHAPTER_ROW: f32 = 44.0;
const GAP: f32 = 24.0;
/// Sites with their own shields in the settings.
const MAX_SITES: usize = 500;
/// Width of everything together, if there is room.
const WIDTH: f32 = 1000.0;
/// Size of a small background picture.
const PICTURE: (f32, f32) = (136.0, 76.0);
const PICTURE_GAP: f32 = 12.0;
const LOGO: f32 = 56.0;
/// Width and height of the bars that compare the RAM of the tabs.
const BAR: (f32, f32) = (120.0, 4.0);
const SOURCE: &str = "https://github.com/ethemdemirkaya/fang-browser";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Chapter {
    #[default]
    Tabs,
    Look,
    Start,
    Search,
    Shields,
    Filters,
    Memory,
    Network,
    Privacy,
    Downloads,
    About,
}

impl Chapter {
    const ALL: [Self; 11] = [
        Self::Tabs,
        Self::Look,
        Self::Start,
        Self::Search,
        Self::Shields,
        Self::Filters,
        Self::Memory,
        Self::Network,
        Self::Privacy,
        Self::Downloads,
        Self::About,
    ];

    fn name(self) -> &'static str {
        let text = strings();
        match self {
            Self::Tabs => text.tabs,
            Self::Look => text.appearance,
            Self::Start => text.start_page,
            Self::Search => text.search,
            Self::Shields => text.shields,
            Self::Filters => text.filter_lists,
            Self::Memory => text.memory,
            Self::Network => text.network,
            Self::Privacy => text.privacy,
            Self::Downloads => text.downloads,
            Self::About => text.about,
        }
    }

    fn icon(self) -> icons::Icon {
        match self {
            Self::Tabs => icons::HOME,
            Self::Look => icons::SIDEBAR,
            Self::Start => icons::PLUS,
            Self::Search => icons::SEARCH,
            Self::Shields => icons::SHIELD,
            Self::Filters => icons::STOP,
            Self::Memory => MOON,
            Self::Network => NETWORK,
            Self::Privacy => icons::LOCK,
            Self::Downloads => icons::DOWNLOAD,
            Self::About => icons::GLOBE,
        }
    }
}

#[derive(Default)]
pub struct SettingsPage {
    pub chapter: Chapter,
    pub search: TextField,
    /// How much RAM everything uses, and when that was measured.
    pub usage: Option<Usage>,
    pub measured: Option<Instant>,
    /// Small pictures in the size they are shown in.
    pictures: RefCell<Vec<(usize, Rc<Flat>)>>,
}

/// Number of the logo in [`SettingsPage::pictures`].
const LOGO_NUMBER: usize = usize::MAX;

impl SettingsPage {
    pub fn shows_usage(&self) -> bool {
        self.chapter == Chapter::Memory && self.search.text().trim().is_empty()
    }

    fn picture(&self, number: usize, scale: f32) -> Rc<Flat> {
        let pixels = |length: f32| (length * scale).round() as usize;
        let (width, height) = match number {
            LOGO_NUMBER => (pixels(LOGO), pixels(LOGO)),
            _ => (pixels(PICTURE.0), pixels(PICTURE.1)),
        };
        let mut pictures = self.pictures.borrow_mut();
        let same = |(other, flat): &&(usize, Rc<Flat>)| *other == number && flat.size().0 == width;
        if let Some((_, flat)) = pictures.iter().find(same) {
            return flat.clone();
        }
        let flat = Rc::new(match number {
            LOGO_NUMBER => backdrop::logo(width, CARD),
            _ => backdrop::background(number, width, height),
        });
        pictures.retain(|(other, _)| *other != number);
        pictures.push((number, flat.clone()));
        flat
    }
}

/// One thing that can be set.
pub(super) struct Row {
    pub chapter: Chapter,
    pub label: Cow<'static, str>,
    /// A sentence below the label.
    pub detail: Cow<'static, str>,
    pub control: Control,
}

pub(super) enum Control {
    Switch(bool, Action),
    /// Something that can be taken away.
    Remove(Action),
    /// Buttons of which one is chosen.
    Choice(Vec<(&'static str, bool, Action)>),
    Zoom,
    Button(&'static str, Action),
    Backdrops,
    /// A search engine, by its place in the list. `chosen`: it is the one for all searches.
    Engine {
        index: usize,
        chosen: bool,
        own: bool,
    },
    /// The same for private windows.
    PrivateEngine {
        index: usize,
        chosen: bool,
    },
    /// A DNS service, and whether it is the chosen one.
    Service(bool, Action),
    /// A site whose tabs stay awake, by its place in the list.
    AwakeSite(usize),
    /// RAM of a tab, by its place in the strip, or of something else.
    Usage {
        tab: Option<usize>,
        fact: String,
        /// Compared with the largest one. 0 has no bar.
        part: f32,
    },
    Fact(String),
    /// Logo, name and version.
    Name,
}

impl Row {
    /// The name of the card with this row.
    fn heading(&self) -> &'static str {
        match self.control {
            Control::Usage { .. } => strings().memory_used,
            Control::PrivateEngine { .. } => strings().private_engine,
            Control::Service(..) => strings().dns_service,
            Control::Button(_, Action::Network(_)) => strings().proxy,
            Control::Choice(ref choices)
                if matches!(choices[0].2, Action::Network(Change::Proxy(_))) =>
            {
                strings().proxy
            }
            _ => self.chapter.name(),
        }
    }
}

impl App {
    /// The RAM of the window and of every tab that has a page or sleeps.
    fn usage_rows(&self, usage: &Usage) -> Vec<Row> {
        let text = strings();
        let largest = usage.tabs.iter().map(|(_, used)| *used);
        let largest = largest.chain([usage.browser]).max().unwrap_or(0).max(1);
        let row = |label: &str, tab, fact, part: u64| Row {
            chapter: Chapter::Memory,
            label: label.to_owned().into(),
            detail: "".into(),
            control: Control::Usage {
                tab,
                fact,
                part: part as f32 / largest as f32,
            },
        };
        let mut rows = vec![
            row(text.memory_all, None, megabytes(usage.all), 0),
            row(
                text.memory_browser,
                None,
                megabytes(usage.browser),
                usage.browser,
            ),
        ];
        for (index, tab) in self.tabs.list().iter().enumerate() {
            let title = self.title(tab);
            let used = usage.tabs.iter().find(|(id, _)| *id == tab.id);
            if tab.is_waiting() {
                rows.push(row(title, Some(index), asleep(tab), 0));
            } else if let Some((_, used)) = used {
                rows.push(row(title, Some(index), megabytes(*used), *used));
            }
        }
        let saved = self.saved_memory();
        if saved > 0 {
            rows.push(row(text.memory_saved, None, megabytes(saved), 0));
        }
        rows
    }

    fn rows(&self) -> Vec<Row> {
        let text = strings();
        let now = self.settings;
        let mut rows = Vec::new();
        let mut chapter = Chapter::Tabs;
        let mut add = |chapter, label: &'static str, detail: &'static str, control| {
            rows.push(Row {
                chapter,
                label: label.into(),
                detail: detail.into(),
                control,
            });
        };
        macro_rules! switch {
            ($field:ident, $label:expr, $detail:expr) => {
                let change = Settings {
                    $field: !now.$field,
                    ..now
                };
                add(
                    chapter,
                    $label,
                    $detail,
                    Control::Switch(now.$field, Action::Set(change)),
                );
            };
        }
        macro_rules! choice {
            ($field:ident, $label:expr, $detail:expr, $($name:expr => $value:expr),+) => {
                let choices = vec![$({
                    let change = Settings { $field: $value, ..now };
                    ($name, change == now, Action::Set(change))
                }),+];
                add(chapter, $label, $detail, Control::Choice(choices));
            };
        }

        let restore_off = if now.clear_on_exit {
            text.restore_tabs_off
        } else {
            ""
        };
        switch!(restore, text.restore_tabs, restore_off);
        switch!(warn_close, text.warn_close, "");
        choice!(last_tab_closes, text.last_tab, "",
            text.last_tab_window => true, text.last_tab_new => false);

        chapter = Chapter::Look;
        choice!(bar, text.bar_folder, "",
            text.bar_always => BarMode::Always,
            text.bar_new_tab => BarMode::NewTab,
            text.bar_never => BarMode::Never);
        add(chapter, text.default_zoom, "", Control::Zoom);

        chapter = Chapter::Start;
        let detail = text.background_detail;
        add(chapter, text.background, detail, Control::Backdrops);
        switch!(clock, text.show_clock, "");
        switch!(sites, text.show_sites, text.show_sites_detail);
        switch!(numbers, text.show_numbers, text.show_numbers_detail);

        chapter = Chapter::Search;
        switch!(suggest_history, text.suggest_history, "");
        switch!(suggest_bookmarks, text.suggest_bookmarks, "");
        switch!(suggest_tabs, text.suggest_tabs, "");
        switch!(suggest_sites, text.suggest_sites, "");
        switch!(
            suggest_search,
            text.suggest_search,
            text.suggest_search_note
        );
        switch!(
            suggest_private,
            text.suggest_private,
            text.suggest_private_note
        );
        let new = Control::Button(text.add, Action::AddEngine);
        add(chapter, text.add_engine, text.engine_hint, new);

        chapter = Chapter::Shields;
        choice!(blocking, text.blocking, text.blocking_detail,
            text.blocking_off => Blocking::Off,
            text.blocking_standard => Blocking::Standard,
            text.blocking_aggressive => Blocking::Aggressive);
        choice!(https, text.upgrade_https, text.upgrade_https_detail,
            text.blocking_off => Https::Off,
            text.blocking_standard => Https::Standard,
            text.https_strict => Https::Strict);
        choice!(cookies, text.cookies, text.cookies_detail,
            text.cookies_allow => Cookies::Allow,
            text.cookies_third => Cookies::BlockThirdParty,
            text.cookies_all => Cookies::BlockAll);
        switch!(forget, text.forget_site, text.forget_detail);
        switch!(no_scripts, text.no_scripts, text.no_scripts_detail);
        switch!(
            hide_fingerprint,
            text.hide_fingerprint,
            text.fingerprint_note
        );
        switch!(
            strip_tracking,
            text.strip_tracking,
            text.strip_tracking_detail
        );
        switch!(debounce, text.debounce, text.debounce_detail);
        switch!(only_ads, text.only_ads, text.only_ads_detail);

        chapter = Chapter::Memory;
        choice!(sleep_minutes, text.sleep_after, text.sleep_after_detail,
            text.minutes_5 => 5, text.minutes_30 => 30, text.hour_1 => 60,
            text.hours_2 => 120, text.bar_never => 0);
        choice!(ram_limit, text.ram_limit, text.ram_limit_detail,
            "100 MB" => 100, "200 MB" => 200, "500 MB" => 500, "1 GB" => 1024,
            text.no_limit => 0);
        let new = Control::Button(text.add, Action::AddAwakeSite);
        add(chapter, text.awake_sites, text.awake_sites_detail, new);

        chapter = Chapter::Privacy;
        choice!(history_days, text.keep_history, "",
            text.days_7 => 7, text.days_30 => 30, text.days_90 => 90,
            text.days_365 => 365, text.forever => 0);
        switch!(clear_on_exit, text.clear_on_exit, "");
        if !self.private {
            let delete = Control::Button(text.delete, Action::ClearData);
            add(chapter, text.clear_data, "", delete);
        }

        chapter = Chapter::Downloads;
        let change = Control::Button(text.change, Action::ChooseDownloadFolder);
        add(chapter, text.download_folder, "", change);
        switch!(ask_place, text.ask_place, "");

        chapter = Chapter::About;
        add(chapter, "Fang", text.about_detail, Control::Name);
        if let Some(used) = crate::memory::used() {
            let used = Control::Fact(megabytes(used));
            add(chapter, text.memory_used, "", used);
        }
        let source = Control::Button(text.open, Action::OpenSource);
        add(chapter, text.source, text.license, source);
        let folder = rows
            .iter_mut()
            .find(|row| row.chapter == Chapter::Downloads);
        if let Some(row) = folder {
            row.detail = self.download_folder().display().to_string().into();
        }
        // The engines come first in their chapter.
        let place = rows.iter().position(|row| row.chapter == Chapter::Search);
        let place = place.unwrap_or_default();
        let engines = self.engines.list.iter().enumerate();
        let engines = engines.map(|(index, engine)| Row {
            chapter: Chapter::Search,
            label: engine.name.clone(),
            detail: engine.keyword.clone(),
            control: Control::Engine {
                index,
                chosen: index == self.engines.chosen,
                own: engine.is_own(),
            },
        });
        rows.splice(place..place, engines);
        // At the end of the chapter, as a card of their own.
        let place = rows.iter().rposition(|row| row.chapter == Chapter::Search);
        let place = place.map_or(rows.len(), |place| place + 1);
        let engines = self.engines.list.iter().enumerate();
        let engines = engines.map(|(index, engine)| Row {
            chapter: Chapter::Search,
            label: engine.name.clone(),
            detail: "".into(),
            control: Control::PrivateEngine {
                index,
                chosen: index == self.engines.private,
            },
        });
        rows.splice(place..place, engines);
        self.shields_rows(&mut rows);
        let place = rows.iter().position(|row| row.chapter == Chapter::Privacy);
        let place = place.unwrap_or(rows.len());
        rows.splice(place..place, self.network_rows());
        // The sites come below the button that adds one, and then the live numbers.
        let sites = self.awake.iter().enumerate().map(|(index, site)| Row {
            chapter: Chapter::Memory,
            label: site.clone().into(),
            detail: "".into(),
            control: Control::AwakeSite(index),
        });
        let mut more: Vec<_> = sites.collect();
        if let Some(Inner::Settings(page)) = &self.inner
            && page.shows_usage()
            && let Some(usage) = &page.usage
        {
            more.extend(self.usage_rows(usage));
        }
        let place = rows.iter().rposition(|row| row.chapter == Chapter::Memory);
        let place = place.map_or(rows.len(), |place| place + 1);
        rows.splice(place..place, more);
        rows
    }

    /// Sites with their own shields, and everything about filter lists.
    fn shields_rows(&self, rows: &mut Vec<Row>) {
        let text = strings();
        let mut add = |chapter, label: String, detail: String, control| {
            rows.push(Row {
                chapter,
                label: label.into(),
                detail: detail.into(),
                control,
            });
        };
        let sites = Loader::shared().shields().sites();
        for (index, (site, rules)) in sites.into_iter().enumerate().take(MAX_SITES) {
            let remove = Control::Remove(Action::Shields(Do::RemoveSite(index)));
            add(Chapter::Shields, site, describe(&rules), remove);
        }
        for (index, list) in LISTS.iter().enumerate() {
            let on = self.filters.is_on(list);
            let mut detail = list.licence.to_owned();
            if on {
                detail = format!("{} · {detail}", list_state(list.url));
            }
            let switch = Control::Switch(on, Action::Shields(Do::FilterList(index)));
            add(Chapter::Filters, list.name.into(), detail, switch);
        }
        let button = |label, action| Control::Button(label, Action::Shields(action));
        let (label, detail) = (text.update_lists, text.update_lists_detail);
        let update = button(text.update, Do::UpdateLists);
        add(Chapter::Filters, label.into(), detail.into(), update);
        let (label, detail) = (text.own_lists, text.own_lists_detail);
        let new = button(text.add, Do::AddList);
        add(Chapter::Filters, label.into(), detail.into(), new);
        for (index, url) in self.filters.lists.iter().enumerate() {
            let remove = Control::Remove(Action::Shields(Do::RemoveList(index)));
            add(Chapter::Filters, url.clone(), list_state(url), remove);
        }
        let (label, detail) = (text.own_rules, text.own_rules_detail);
        let new = button(text.add, Do::AddRule);
        add(Chapter::Filters, label.into(), detail.into(), new);
        for (index, rule) in self.filters.rules.iter().enumerate() {
            let remove = Control::Remove(Action::Shields(Do::RemoveRule(index)));
            add(Chapter::Filters, rule.clone(), String::new(), remove);
        }
    }

    pub fn open_source(&mut self) {
        self.open_saved(SOURCE, true);
        let index = self.tabs.active() + 1;
        self.select_tab(index);
    }

    /// Left edge and width of the cards, and width of the list of chapters.
    fn settings_columns(&self) -> (f32, f32, f32) {
        let view = self.viewport().width - super::input::SCROLLBAR;
        let all = (view - 32.0).min(WIDTH);
        // In a narrow window the chapters are only icons.
        let chapters = if all < 720.0 { 48.0 } else { 240.0 };
        let x = (view - all) / 2.0;
        (x + chapters + GAP, all - chapters - GAP, chapters)
    }

    /// Puts the rows below each other. Returns where they end.
    fn settings_rows<'a>(
        &'a self,
        page: &'a SettingsPage,
        mut panel: Option<&mut Panel<'a>>,
    ) -> f32 {
        let (x, width, _) = self.settings_columns();
        let scroll = self.tabs.current().scroll;
        let words = fold(page.search.text());
        let words: Vec<_> = words.split_whitespace().collect();
        let mut rows = self.rows();
        rows.retain(|row| {
            let text = fold(&format!(
                "{} {} {} {}",
                match row.control {
                    _ if row.heading() != row.chapter.name() => row.chapter.name(),
                    Control::Engine { .. } => strings().search_engine,
                    Control::Remove(Action::Shields(Do::RemoveSite(_))) => strings().site_rules,
                    _ => "",
                },
                row.heading(),
                row.label,
                row.detail
            ));
            if words.is_empty() {
                row.chapter == page.chapter
            } else {
                words.iter().all(|word| text.contains(word))
            }
        });
        let mut y = HEADER;
        if rows.is_empty()
            && let Some(panel) = &mut panel
        {
            panel.dim(rect(x, y, width, 40.0), strings().nothing_found);
        }
        for rows in rows.chunk_by(|a, b| a.heading() == b.heading()) {
            let heights: Vec<_> = rows.iter().map(|row| self.row_height(row, width)).collect();
            let height: f32 = heights.iter().sum();
            if let Some(panel) = &mut panel {
                let top = y - scroll;
                let name = rows[0].heading();
                panel.text(rect(x + 4.0, top, width, 36.0), name, Type::Heading);
                let mut top = top + 40.0;
                panel.add(rect(x, top, width, height), Look::Card, None);
                for (index, (row, height)) in rows.iter().zip(&heights).enumerate() {
                    if index > 0 {
                        let line = rect(x + 18.0, top, width - 36.0, 1.0);
                        panel.add(line, Look::Line, None);
                    }
                    self.settings_row(page, row, rect(x, top, width, *height), panel);
                    top += height;
                }
            }
            y += 40.0 + height + GAP;
        }
        y
    }

    /// Width of the buttons of a row, and whether they fit next to the label.
    fn choice_width(&self, row: &Row, width: f32) -> (f32, bool) {
        let Control::Choice(choices) = &row.control else {
            return (0.0, true);
        };
        let buttons = choices
            .iter()
            .map(|(name, ..)| self.button_width(name) + 6.0);
        let buttons = buttons.sum::<f32>() - 6.0;
        let label = text_width(&self.fonts, Type::Normal, &row.label);
        let detail = text_width(&self.fonts, Type::Small, &row.detail);
        (buttons, buttons + label.max(detail) + 56.0 < width)
    }

    fn row_height(&self, row: &Row, width: f32) -> f32 {
        match row.control {
            Control::Backdrops => {
                let columns = ((width - 36.0 + PICTURE_GAP) / (PICTURE.0 + PICTURE_GAP)).max(1.0);
                // Two more for "changes" and "none".
                let lines = (backdrop::COUNT + 2).div_ceil(columns as usize);
                ROW + lines as f32 * (PICTURE.1 + PICTURE_GAP) + 8.0
            }
            Control::Name => LOGO + 36.0,
            Control::Engine { .. }
            | Control::PrivateEngine { .. }
            | Control::Service(..)
            | Control::AwakeSite(_)
            | Control::Usage { .. } => ENGINE,
            _ if !self.choice_width(row, width).1 => ROW + 38.0,
            _ => ROW,
        }
    }

    fn settings_row<'a>(
        &'a self,
        page: &'a SettingsPage,
        row: &Row,
        area: fang_layout::Rect,
        panel: &mut Panel<'a>,
    ) {
        let (left, end) = (area.x + 18.0, area.x + area.width - 18.0);
        let head = rect(area.x, area.y, area.width, ROW);
        if let Control::Switch(_, action) = row.control {
            let inside = rect(area.x + 4.0, area.y + 4.0, area.width - 8.0, ROW - 8.0);
            panel.add(inside, Look::Row, Some(action));
        }
        if let Control::Engine { index, chosen, own } = row.control {
            let action = Action::ChooseEngine(index);
            self.engine_row(row, (chosen, action), area, panel);
            if own {
                let bin = rect(end - 28.0, area.y + (ENGINE - 28.0) / 2.0, 28.0, 28.0);
                panel.icon(bin, icons::BIN, 0, Action::RemoveEngine(index));
            }
            return;
        }
        if let Control::PrivateEngine { index, chosen } = row.control {
            let action = Action::ChoosePrivateEngine(index);
            return self.engine_row(row, (chosen, action), area, panel);
        }
        if let Control::Service(chosen, action) = row.control {
            return self.engine_row(row, (chosen, action), area, panel);
        }
        if let Control::AwakeSite(index) = row.control {
            panel.text(
                rect(left, area.y, end - left - 40.0, ENGINE),
                row.label.clone(),
                Type::Normal,
            );
            let bin = rect(end - 28.0, area.y + (ENGINE - 28.0) / 2.0, 28.0, 28.0);
            return panel.icon(bin, icons::BIN, 0, Action::RemoveAwakeSite(index));
        }
        if let Control::Usage { tab, fact, part } = &row.control {
            return self.usage_row(row, (*tab, fact, *part), area, panel);
        }
        let mut label = left;
        if matches!(row.control, Control::Name) {
            let flat = page.picture(LOGO_NUMBER, self.scale() * self.zoom());
            let place = rect(left, area.y + 18.0, LOGO, LOGO);
            let chosen = false;
            panel.add(place, Look::Picture { flat, chosen }, None);
            label += LOGO + 18.0;
        }
        let (middle, width) = (area.y + head.height.min(area.height) / 2.0, end - label);
        let middle = match row.control {
            Control::Name => area.y + area.height / 2.0,
            _ => middle,
        };
        if row.detail.is_empty() {
            panel.text(
                rect(label, middle - 12.0, width, 24.0),
                row.label.clone(),
                Type::Normal,
            );
        } else {
            panel.text(
                rect(label, middle - 21.0, width, 22.0),
                row.label.clone(),
                Type::Normal,
            );
            let detail = rect(label, middle + 1.0, width, 18.0);
            let room = match row.control {
                Control::Switch(..) | Control::Remove(_) => width - 60.0,
                Control::Button(name, _) => width - self.button_width(name) - 16.0,
                _ => width,
            };
            panel.dim(
                rect(detail.x, detail.y, room, detail.height),
                row.detail.clone(),
            );
        }
        match &row.control {
            Control::Switch(on, _) => {
                panel.add(
                    rect(end - 36.0, middle - 10.0, 36.0, 20.0),
                    Look::Switch(f32::from(u8::from(*on))),
                    None,
                );
            }
            Control::Choice(choices) => {
                let (buttons, fits) = self.choice_width(row, area.width);
                let (mut x, y) = if fits {
                    (end - buttons, middle - 15.0)
                } else {
                    (left, area.y + ROW - 6.0)
                };
                for (name, chosen, action) in choices {
                    let width = self.button_width(name);
                    let kind = if *chosen {
                        Button::Chosen
                    } else {
                        Button::Plain
                    };
                    panel.button(rect(x, y, width, 30.0), *name, kind, *action);
                    x += width + 6.0;
                }
            }
            Control::Zoom => self.zoom_buttons(end, middle, panel),
            Control::Button(name, action) => {
                let width = self.button_width(name);
                let area = rect(end - width, middle - 16.0, width, 32.0);
                panel.button(area, *name, Button::Plain, *action);
            }
            Control::Engine { .. }
            | Control::PrivateEngine { .. }
            | Control::Service(..)
            | Control::AwakeSite(_)
            | Control::Usage { .. } => {}
            Control::Remove(action) => {
                let bin = rect(end - 28.0, middle - 14.0, 28.0, 28.0);
                panel.icon(bin, icons::BIN, 0, *action);
            }
            Control::Backdrops => self.backdrops(page, left, area.y + ROW, end, panel),
            Control::Fact(fact) => {
                let width = text_width(&self.fonts, Type::Normal, fact) + 1.0;
                let area = rect(end - width, middle - 12.0, width, 24.0);
                panel.text(area, fact.clone(), Type::Normal);
            }
            Control::Name => {
                let version = concat!("v", env!("CARGO_PKG_VERSION"));
                let width = text_width(&self.fonts, Type::Normal, version) + 1.0;
                panel.text(
                    rect(end - width, middle - 12.0, width, 24.0),
                    version,
                    Type::Normal,
                );
            }
        }
    }

    /// A radio button with the name and keyword of a search engine.
    fn engine_row(
        &self,
        row: &Row,
        (chosen, action): (bool, Action),
        area: fang_layout::Rect,
        panel: &mut Panel,
    ) {
        let (left, end) = (area.x + 18.0, area.x + area.width - 18.0);
        let inside = rect(area.x + 4.0, area.y + 2.0, area.width - 8.0, ENGINE - 4.0);
        panel.add(inside, Look::Row, Some(action));
        let half = (end - left) * 0.6;
        let look = Look::Choice {
            label: row.label.clone(),
            on: chosen,
        };
        panel.add(rect(left, area.y, half, ENGINE), look, None);
        let keyword = rect(left + half + 12.0, area.y, half * 0.4, ENGINE);
        panel.dim(keyword, row.detail.clone());
    }

    /// Icon and title of a tab, a bar, and how much RAM it uses.
    fn usage_row<'a>(
        &'a self,
        row: &Row,
        (tab, fact, part): (Option<usize>, &str, f32),
        area: fang_layout::Rect,
        panel: &mut Panel<'a>,
    ) {
        let (left, end) = (area.x + 18.0, area.x + area.width - 18.0);
        let tab = tab.and_then(|index| self.tabs.list().get(index));
        let width = text_width(&self.fonts, Type::Small, fact) + 1.0;
        let place = rect(end - width, area.y, width, ENGINE);
        let mut end = place.x - 12.0;
        if tab.is_some_and(Tab::is_waiting) {
            panel.dim(place, fact.to_owned());
        } else {
            panel.text(place, fact.to_owned(), Type::Small);
        }
        // All bars end at the same place, whatever the numbers are.
        let bar = rect(
            area.x + area.width - 18.0 - 64.0 - BAR.0,
            area.y + (ENGINE - BAR.1) / 2.0,
            BAR.0,
            BAR.1,
        );
        if part > 0.0 && area.width > 420.0 {
            panel.add(bar, Look::Shade(Color::rgb(0x3a3a3e)), None);
            let width = (BAR.0 * part).max(BAR.1);
            let used = rect(bar.x, bar.y, width, BAR.1);
            panel.add(used, Look::Shade(Color::rgb(0xfff6e8)), None);
            end = bar.x - 12.0;
        }
        let mut start = left;
        if let Some(tab) = tab {
            let icon = rect(left, area.y + (ENGINE - 16.0) / 2.0, 16.0, 16.0);
            let picture = self.tab_icon(tab).map(|icon| &**icon);
            panel.add(icon, Look::Site(picture), None);
            start += 26.0;
        }
        let label = rect(start, area.y, end - start, ENGINE);
        panel.text(label, row.label.clone(), Type::Normal);
    }

    fn zoom_buttons(&self, end: f32, middle: f32, panel: &mut Panel) {
        let now = self.settings;
        for (x, sign, closer) in [(end - 132.0, "−", false), (end - 32.0, "+", true)] {
            let zoom = zoom_step(now.zoom, closer);
            let area = rect(x, middle - 15.0, 32.0, 30.0);
            panel.button(
                area,
                sign,
                Button::Plain,
                Action::Set(Settings { zoom, ..now }),
            );
        }
        let percent = strings().percent.replace("{}", &now.zoom.to_string());
        let width = text_width(&self.fonts, Type::Normal, &percent);
        let area = rect(end - 66.0 - width / 2.0, middle - 15.0, width + 1.0, 30.0);
        panel.text(area, percent, Type::Normal);
    }

    /// Small pictures to choose the background from.
    fn backdrops<'a>(
        &'a self,
        page: &'a SettingsPage,
        left: f32,
        top: f32,
        end: f32,
        panel: &mut Panel<'a>,
    ) {
        let text = strings();
        let scale = self.scale() * self.zoom();
        let kinds = [
            (Backdrop::Rotate, Some(text.background_rotate)),
            (Backdrop::Plain, Some(text.background_plain)),
        ];
        let pictures = (0..backdrop::COUNT).map(|number| (Backdrop::One(number), None));
        let (mut x, mut y) = (left, top);
        for (kind, name) in kinds.into_iter().chain(pictures) {
            if x + PICTURE.0 > end + 1.0 {
                (x, y) = (left, y + PICTURE.1 + PICTURE_GAP);
            }
            let area = rect(x, y, PICTURE.0, PICTURE.1);
            let chosen = kind == self.settings.backdrop;
            let action = Action::Set(Settings {
                backdrop: kind,
                ..self.settings
            });
            if let Some(name) = name {
                let kind = if chosen {
                    Button::Chosen
                } else {
                    Button::Plain
                };
                panel.button(area, name, kind, action);
            } else if let Backdrop::One(number) = kind {
                let flat = page.picture(number, scale);
                panel.add(area, Look::Picture { flat, chosen }, Some(action));
            }
            x += PICTURE.0 + PICTURE_GAP;
        }
    }

    pub fn settings_height(&self, page: &SettingsPage) -> f32 {
        self.settings_rows(page, None)
    }

    pub fn settings_panel<'a>(&'a self, page: &'a SettingsPage, panel: &mut Panel<'a>) {
        let text = strings();
        self.settings_rows(page, Some(&mut *panel));
        let (x, width, chapters) = self.settings_columns();
        let view = self.viewport().width;
        panel.add(
            rect(0.0, 0.0, view, HEADER - 8.0),
            Look::Ground(GROUND),
            None,
        );
        let left = x - GAP - chapters;
        if chapters > 100.0 {
            panel.text(
                rect(left + 4.0, 20.0, chapters, 32.0),
                text.settings,
                Type::Title,
            );
        }
        let field = rect(x, 18.0, width.min(420.0), 36.0);
        let (search, now) = (&page.search, self.focus);
        panel.field(field, search, text.search_settings, Focus::Search, now);
        for (index, chapter) in Chapter::ALL.into_iter().enumerate() {
            let y = HEADER + index as f32 * CHAPTER_ROW;
            let look = Look::Chapter {
                icon: chapter.icon(),
                label: chapter.name().into(),
                chosen: chapter == page.chapter && page.search.text().trim().is_empty(),
            };
            let area = rect(left, y, chapters, CHAPTER_ROW - 4.0);
            panel.add(area, look, Some(Action::Chapter(chapter)));
        }
    }
}
