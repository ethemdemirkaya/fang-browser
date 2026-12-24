//! The page with the history, grouped by day.

use super::view::{Panel, rect};
use super::{Action, App, Focus, Inner};
use crate::profile::erased;
use crate::strings::{Strings, strings};
use crate::tabs::shown_address;
use fang_net::Url;
use fang_store::{Time, Visit, now};
use fang_ui::{Button, Look, TextField, Type, icons, text_width};

const HEADER: f32 = 74.0;
const DAY_ROW: f32 = 44.0;
const ROW: f32 = 36.0;
const DAY: Time = 24 * 60 * 60 * 1000;
/// Visits that are read at once. More follow while scrolling.
const PART: u32 = 150;
const ALL: std::ops::Range<Time> = Time::MIN..Time::MAX;

#[derive(Default)]
pub struct HistoryPage {
    pub search: TextField,
    visits: Vec<Visit>,
    /// Local time when the list was read.
    now: Time,
    /// There are older visits than the ones above.
    more: bool,
    reading: bool,
    ready: bool,
}

impl HistoryPage {
    /// The visits with their place on the page. The first of each day has the day above it.
    fn rows(&self) -> impl Iterator<Item = (f32, bool, &Visit)> {
        let mut y = HEADER;
        let mut day = None;
        self.visits.iter().map(move |visit| {
            let first = day.replace(visit.local.div_euclid(DAY)) != day;
            if first {
                y += DAY_ROW;
            }
            y += ROW;
            (y - ROW, first, visit)
        })
    }

    pub fn height(&self) -> f32 {
        let last = self.rows().last();
        last.map_or(HEADER, |(y, ..)| y + ROW) + 24.0
    }
}

/// "Today", "Yesterday" or the date, for a local time.
pub fn day_name(time: Time, now: Time, text: &Strings) -> String {
    let (day, today) = (time.div_euclid(DAY), now.div_euclid(DAY));
    let date = date(time, text);
    match today - day {
        0 => format!("{} - {date}", text.today),
        1 => format!("{} - {date}", text.yesterday),
        _ => date,
    }
}

/// The date of a local time, as people write it.
pub fn date(time: Time, text: &Strings) -> String {
    let day = time.div_euclid(DAY);
    let (year, month, date) = civil(day);
    // 1 January 1970 was a Thursday.
    let weekday = text.weekdays[(day + 3).rem_euclid(7) as usize];
    (text.date)(date, text.months[month as usize - 1], year, weekday)
}

/// Year, month and day for a number of days since 1970.
fn civil(days: i64) -> (i64, u32, u32) {
    // Counts in years that start in March, so that the leap day is the last one, and in
    // blocks of 400 years, which are all equally long.
    let days = days + 719_468;
    let block = days.div_euclid(146_097);
    let day = days.rem_euclid(146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let date = day - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + block * 400 + i64::from(month <= 2);
    (year, month as u32, date as u32)
}

impl App {
    /// Reads the newest visits that fit the search.
    pub fn read_history(&mut self) {
        self.read_visits(0);
    }

    /// Reads older visits when the end of the list comes into view.
    pub fn more_visits(&mut self) {
        let (view, scroll) = (self.viewport().height, self.tabs.current().scroll);
        if let Some(Inner::History(page)) = &self.inner
            && page.more
            && !page.reading
            && page.height() - scroll - view < view
        {
            self.read_visits(page.visits.len() as u32);
        }
    }

    fn read_visits(&mut self, skip: u32) {
        let Some(Inner::History(page)) = &mut self.inner else {
            return;
        };
        page.reading = true;
        let search = page.search.text().to_owned();
        let wanted = search.clone();
        self.worker.ask(
            move |store| {
                let visits = store.history(&search, ALL, skip, PART)?;
                Ok((visits, store.local_time(now())?))
            },
            move |app, (mut visits, now)| {
                let Some(Inner::History(page)) = &mut app.inner else {
                    return;
                };
                // The search changed since; its own answer is on the way.
                if page.search.text() != wanted {
                    return;
                }
                page.more = visits.len() == PART as usize;
                page.reading = false;
                page.ready = true;
                page.now = now;
                let urls: Vec<_> = visits.iter().map(|visit| visit.url.clone()).collect();
                if skip == 0 {
                    page.visits = visits;
                } else {
                    // New visits push older ones back, so some may come twice.
                    visits.retain(|visit| page.visits.iter().rev().all(|old| old.id != visit.id));
                    page.visits.append(&mut visits);
                }
                app.want_icons(urls.iter().map(String::as_str));
                app.scroll_by(0.0);
            },
        );
    }

    fn visit(&self, id: i64) -> Option<&Visit> {
        match &self.inner {
            Some(Inner::History(page)) => page.visits.iter().find(|visit| visit.id == id),
            _ => None,
        }
    }

    pub fn open_visit(&mut self, id: i64, new_tab: bool) {
        if let Some(url) = self.visit(id).map(|visit| visit.url.clone()) {
            self.open_saved(&url, new_tab);
        }
    }

    pub fn delete_visit(&mut self, id: i64) {
        self.worker.ask(
            move |store| erased(store.delete_visit(id)),
            move |app, erased| {
                app.warn_unless(erased);
                if let Some(Inner::History(page)) = &mut app.inner {
                    page.visits.retain(|visit| visit.id != id);
                }
                app.scroll_by(0.0);
            },
        );
    }

    pub fn more_from_site(&mut self, id: i64) {
        let url = self.visit(id).and_then(|visit| Url::parse(&visit.url).ok());
        if let Some(host) = url.as_ref().and_then(Url::host_str)
            && let Some(Inner::History(page)) = &mut self.inner
        {
            page.search.set(host);
            self.search_changed();
        }
    }

    pub fn history_panel<'a>(&'a self, page: &'a HistoryPage, panel: &mut Panel<'a>) {
        let text = strings();
        let (x, width) = self.column();
        let view = self.viewport().height;
        let scroll = self.tabs.current().scroll;
        for (y, first, visit) in page.rows() {
            let y = y - scroll;
            if y > view + DAY_ROW {
                break;
            }
            if first && y > HEADER - DAY_ROW {
                let area = rect(x, y - DAY_ROW + 8.0, width, DAY_ROW - 8.0);
                panel.text(area, day_name(visit.local, page.now, text), Type::Heading);
            }
            if y + ROW < HEADER {
                continue;
            }
            let action = Action::OpenVisit(visit.id);
            panel.add(rect(x, y, width, ROW - 2.0), Look::Row, Some(action));
            let minutes = visit.local.rem_euclid(DAY) / 60_000;
            let time = format!("{:02}:{:02}", minutes / 60, minutes % 60);
            panel.dim(rect(x + 12.0, y, 44.0, ROW - 2.0), time);
            let url = Url::parse(&visit.url).ok();
            let shown = url.as_ref().map_or(visit.url.as_str(), shown_address);
            let shown = shown.to_owned();
            let icon = rect(x + 62.0, y + 9.0, 16.0, 16.0);
            panel.add(icon, Look::Site(self.site_icon(&visit.url)), None);
            let (left, room) = (x + 88.0, width - 88.0 - 40.0);
            let title = if visit.title.is_empty() {
                shown.clone()
            } else {
                visit.title.clone()
            };
            let wide = text_width(&self.fonts, Type::Normal, &title).min(room * 0.65);
            panel.text(rect(left, y, wide + 1.0, ROW - 2.0), title, Type::Normal);
            let after = left + wide + 12.0;
            let area = rect(after, y, left + room - after, ROW - 2.0);
            panel.dim(area, shown);
            let area = rect(x + width - 32.0, y + 4.0, 26.0, 26.0);
            panel.icon(area, icons::BIN, 0, Action::DeleteVisit(visit.id));
        }
        if page.ready && page.visits.is_empty() {
            let note = if page.search.text().trim().is_empty() {
                match self.private {
                    true => text.private_history,
                    false => text.no_history,
                }
            } else {
                text.nothing_found
            };
            panel.dim(rect(x + 12.0, HEADER + 8.0, width, ROW), note);
        }

        self.inner_header(text.history, HEADER - 6.0, panel);
        let button = self.button_width(text.clear_data);
        let area = rect(x + width - button, 20.0, button, 32.0);
        if !self.private {
            panel.button(area, text.clear_data, Button::Plain, Action::ClearData);
        }
        let left = x + text_width(&self.fonts, Type::Title, text.history) + 24.0;
        let area = rect(left, 20.0, area.x - left - 12.0, 32.0);
        panel.field(
            area,
            &page.search,
            text.search_history,
            Focus::Search,
            self.focus,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_calendar() {
        for (days, date) in [
            (0, (1970, 1, 1)),
            (-1, (1969, 12, 31)),
            (11_016, (2000, 2, 29)),
            (11_017, (2000, 3, 1)),
            (20_811, (2026, 12, 24)),
            (47_540, (2100, 2, 28)),
            (47_541, (2100, 3, 1)),
        ] {
            assert_eq!(civil(days), date);
        }
    }

    #[test]
    fn names_days() {
        let text = strings();
        let day = |days: i64| day_name(days * DAY + DAY - 1, 20_811 * DAY, text);
        assert!(day(20_811).starts_with(text.today));
        assert!(day(20_810).starts_with(text.yesterday));
        // 24 December 2026 is a Thursday, and so is the week before.
        let date = day(20_804);
        assert!(
            date.contains(text.weekdays[3]) && date.contains("17"),
            "{date}"
        );
        assert!(date.contains(text.months[11]) && date.contains("2026"));
    }
}
