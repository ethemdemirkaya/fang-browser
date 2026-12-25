//! The page of an empty tab: a drawing, the time, a search field and the sites that are used most.

use super::omnibox::Target;
use super::options::Chapter;
use super::view::{Panel, rect};
use super::{Action, App, Focus, Inner};
use crate::backdrop;
use crate::loader::Loader;
use crate::place::Place;
use crate::profile::Backdrop;
use crate::strings::strings;
use fang_css::Color;
use fang_image::Image;
use fang_layout::Rect;
use fang_paint::{Canvas, Flat};
use fang_store::{Time, TopSite, icon_site, now};
use fang_ui::{Look, TextField, Type, icons, text_width};
use std::rc::Rc;
use std::time::{Duration, Instant};

const MINUTE: Time = 60_000;
const EDGE: f32 = 28.0;
const TILE: (f32, f32) = (96.0, 92.0);
const MAX_SITES: usize = 8;
const NUMBER_WIDTH: f32 = 176.0;
/// The brand red is too dark for text on a dark ground.
const NUMBER_COLORS: [Color; 3] = [
    Color::rgb(0xff6b52),
    Color::rgb(0xf0b45a),
    Color::rgb(0xfff6e8),
];
/// Colors of the drawings, for squares with letters.
const TILE_COLORS: [Color; 6] = [
    Color::rgb(0xc93a26),
    Color::rgb(0x5e6135),
    Color::rgb(0x34506e),
    Color::rgb(0x7a2a2c),
    Color::rgb(0xa36a1c),
    Color::rgb(0x4d4a45),
];
/// What a blocked request would have cost, roughly. Brave uses the same value.
const SAVED_PER_REQUEST: u64 = 50;

#[derive(Default)]
pub struct StartPage {
    pub search: TextField,
    /// The sites that are used most, and their icons.
    sites: Vec<(TopSite, Option<Image>)>,
    /// Local time minus UTC, once it is known.
    offset: Option<Time>,
}

/// The background in the size of the window. Made again only when something changes.
#[derive(Default)]
pub struct Drawing {
    number: usize,
    flat: Rc<Flat>,
}

#[cfg(test)]
impl Drawing {
    pub fn flat_size(&self) -> (usize, usize) {
        self.flat.size()
    }
}

/// "1 234 567" with the separator of the language.
fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push_str(strings().thousands);
        }
        out.push(digit);
    }
    out
}

fn duration(milliseconds: u64) -> String {
    let [seconds, minutes, hours] = strings().time_units;
    match milliseconds / 1000 {
        time @ 0..60 => format!("{time} {seconds}"),
        time @ 60..3600 => format!("{} {minutes}", time / 60),
        time => format!("{} {hours}", time / 3600),
    }
}

pub fn megabytes(bytes: u64) -> String {
    format!("{} MB", bytes.div_ceil(1 << 20))
}

/// The same site always gets the same color.
fn tile_color(host: &str) -> Color {
    let sum = host.bytes().fold(7u32, |sum, byte| {
        sum.wrapping_mul(31).wrapping_add(byte.into())
    });
    TILE_COLORS[sum as usize % TILE_COLORS.len()]
}

impl App {
    pub fn read_start(&mut self) {
        if self.private {
            return;
        }
        let sites = self.settings.sites;
        let side = self.large_icon_side();
        self.worker.ask(
            move |store| {
                let time = now();
                let sites = if sites {
                    store.top_sites(time, MAX_SITES)?
                } else {
                    Vec::new()
                };
                let icons = sites.iter().map(|site| icon_site(&site.url)).collect();
                let icons = super::icons::read(store, icons, side)?.into_iter();
                let sites: Vec<_> = sites.into_iter().zip(icons.map(|(_, icon)| icon)).collect();
                Ok((sites, store.local_time(time)? - time))
            },
            |app, (sites, offset)| {
                if let Some(Inner::Start(page)) = &mut app.inner {
                    page.sites = sites;
                    page.offset = Some(offset);
                }
            },
        );
    }

    /// When the clock shows another minute. Nothing if nobody can see it.
    pub fn next_minute(&self) -> Option<Instant> {
        let window = self.window.as_ref()?;
        let shown = matches!(self.inner, Some(Inner::Start(_)))
            && self.settings.clock
            && !self.private
            && window.is_minimized() != Some(true);
        let left = MINUTE - now().rem_euclid(MINUTE);
        shown.then(|| Instant::now() + Duration::from_millis(left as u64))
    }

    pub fn open_site(&mut self, index: usize, new_tab: bool) {
        if let Some(Inner::Start(page)) = &self.inner
            && let Some((site, _)) = page.sites.get(index)
        {
            let url = site.url.clone();
            self.open_saved(&url, new_tab);
        }
    }

    pub fn hide_site(&mut self, index: usize) {
        if let Some(Inner::Start(page)) = &mut self.inner
            && index < page.sites.len()
        {
            let (site, _) = page.sites.remove(index);
            self.worker
                .run(move |store| store.hide_top_site(&site.host));
            self.read_start();
        }
    }

    /// Searches for the text in the field of the page, or opens it if it is an address.
    pub fn start_search(&mut self) {
        if matches!(self.inner, Some(Inner::Start(_))) {
            self.focus = Focus::Search;
            self.enter_address(Target::Here, false);
        }
    }

    /// The search field, if there is room for it, and where the next things can start.
    fn start_field(&self, page: &StartPage) -> (Option<Rect>, f32) {
        let view = self.viewport();
        if self.private {
            let field = self.private_field();
            return (Some(field), field.y + field.height);
        }
        let numbers = self.settings.numbers && view.width > 800.0;
        let clock = self.settings.clock && page.offset.is_some();
        let top: f32 = if numbers || clock { 92.0 } else { 24.0 };
        let width = (view.width - 2.0 * EDGE).min(600.0);
        let y = top.max((view.height * 0.24).min(view.height - 330.0));
        let field = rect((view.width - width) / 2.0, y, width, 48.0);
        ((y + 48.0 < view.height).then_some(field), y + 48.0)
    }

    /// The search field in logical pixels of the window, for the suggestions under it.
    pub fn start_field_in_window(&self, page: &StartPage) -> Option<Rect> {
        let field = self.start_field(page).0?;
        let zoom = self.zoom();
        let y = self.top() + field.y * zoom;
        Some(rect(
            field.x * zoom,
            y,
            field.width * zoom,
            field.height * zoom,
        ))
    }

    pub fn start_panel<'a>(&'a self, page: &'a StartPage, panel: &mut Panel<'a>) {
        if self.private {
            return self.private_panel(page, panel);
        }
        let view = self.viewport();
        if self.settings.numbers && view.width > 800.0 {
            self.numbers(panel);
        }
        if self.settings.clock
            && let Some(offset) = page.offset
        {
            self.clock(now() + offset, panel);
        }

        let (field, end) = self.start_field(page);
        if let Some(field) = field {
            let engine = self.omnibox.engine_name().filter(|_| self.is_typing());
            let hint = engine.unwrap_or(strings().search_web);
            panel.field(field, &page.search, hint, Focus::Search, self.focus);
            let button = rect(field.x + field.width - 42.0, field.y + 8.0, 32.0, 32.0);
            panel.icon(button, icons::SEARCH, 0, Action::StartSearch);
        }
        let y = end + 28.0;
        if y + TILE.1 < view.height {
            self.tiles(page, y, panel);
        }
        self.corner(panel);
    }

    fn numbers(&self, panel: &mut Panel) {
        let text = strings();
        let blocked = self.blocked + Loader::shared().blocked();
        let mut numbers = vec![
            (grouped(blocked), text.blocked),
            (duration(blocked * SAVED_PER_REQUEST), text.time_saved),
        ];
        numbers.extend(crate::memory::used().map(|used| (megabytes(used), text.memory_used)));
        for (index, (number, label)) in numbers.into_iter().enumerate() {
            let x = EDGE + index as f32 * NUMBER_WIDTH;
            let look = Look::Colored {
                text: number.into(),
                kind: Type::Number,
                color: NUMBER_COLORS[index],
            };
            panel.add(rect(x, 22.0, NUMBER_WIDTH - 10.0, 32.0), look, None);
            let area = rect(x, 54.0, NUMBER_WIDTH - 10.0, 18.0);
            panel.text(area, label, Type::Small);
        }
    }

    fn clock(&self, local: Time, panel: &mut Panel) {
        let end = self.viewport().width - EDGE;
        let minutes = local.div_euclid(MINUTE).rem_euclid(24 * 60);
        let time = format!("{:02}:{:02}", minutes / 60, minutes % 60);
        let width = text_width(&self.fonts, Type::Clock, &time) + 1.0;
        panel.text(rect(end - width, 14.0, width, 50.0), time, Type::Clock);
        let date = super::history::date(local, strings());
        let width = text_width(&self.fonts, Type::Small, &date) + 1.0;
        panel.text(rect(end - width, 66.0, width, 18.0), date, Type::Small);
    }

    fn tiles<'a>(&'a self, page: &'a StartPage, y: f32, panel: &mut Panel<'a>) {
        let view = self.viewport().width;
        let room = ((view - 2.0 * EDGE) / TILE.0).max(1.0) as usize;
        let count = page.sites.len().min(room);
        let left = (view - count as f32 * TILE.0) / 2.0;
        for (index, (site, icon)) in page.sites.iter().take(count).enumerate() {
            let x = left + index as f32 * TILE.0;
            let title = if site.title.is_empty() {
                &site.host
            } else {
                &site.title
            };
            let look = Look::Tile {
                icon: icon.as_ref(),
                letter: site
                    .host
                    .chars()
                    .next()
                    .map_or('?', |c| c.to_ascii_uppercase()),
                color: tile_color(&site.host),
                label: title.as_str().into(),
            };
            let place = panel.elements.len();
            panel.add(
                rect(x, y, TILE.0, TILE.1),
                look,
                Some(Action::OpenSite(index)),
            );
            // The cross is there only while the mouse is on the site.
            let cross = rect(x + TILE.0 - 24.0, y + 2.0, 22.0, 22.0);
            let over = [place, place + 1].map(super::input::Over::Inner);
            if over.contains(&self.over) {
                panel.icon(cross, icons::STOP, 0, Action::HideSite(index));
            } else {
                panel.add(cross, Look::Blank, None);
            }
        }
    }

    /// Buttons at the lower right corner.
    fn corner(&self, panel: &mut Panel) {
        let view = self.viewport();
        let buttons = [
            (icons::SETTINGS, Action::ShowSettings(Chapter::Start)),
            (icons::HISTORY, Action::Show(Place::History)),
            (icons::BOOKMARK, Action::Show(Place::Bookmarks)),
        ];
        let y = view.height - 48.0;
        let width = buttons.len() as f32 * 36.0 + 8.0;
        let x = view.width - width - 16.0;
        // The drawings are bright at the bottom.
        let shade = Color {
            a: 225,
            ..Color::rgb(0x161412)
        };
        panel.add(rect(x, y - 2.0, width, 36.0), Look::Shade(shade), None);
        for (index, (icon, action)) in buttons.into_iter().enumerate() {
            let x = view.width - 16.0 - 36.0 * (index + 1) as f32 - 2.0;
            panel.icon(rect(x, y, 32.0, 32.0), icon, 0, action);
        }
    }

    /// Fills the page with the background. Returns whether there is a drawing.
    pub fn draw_backdrop(&self, canvas: &mut Canvas) -> bool {
        if self.private {
            canvas
                .pixels
                .fill(super::view::pixel(super::private::GROUND));
            return true;
        }
        let number = match self.settings.backdrop {
            Backdrop::Plain => return false,
            Backdrop::One(number) => number,
            Backdrop::Rotate => self.tabs.current().drawing.unwrap_or(0) % backdrop::COUNT,
        };
        let size = (canvas.width, canvas.height);
        let mut drawing = self.drawing.borrow_mut();
        if drawing.number != number || drawing.flat.size() != size {
            *drawing = Drawing {
                number,
                flat: Rc::new(backdrop::background(number, size.0, size.1)),
            };
        }
        canvas.flat(&drawing.flat, 0, 0);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_numbers() {
        let separator = strings().thousands;
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1_234_567), format!("1{separator}234{separator}567"));
        let [seconds, minutes, hours] = strings().time_units;
        assert_eq!(duration(59_999), format!("59 {seconds}"));
        assert_eq!(duration(60_000), format!("1 {minutes}"));
        assert_eq!(duration(7_300_000), format!("2 {hours}"));
        assert_eq!(megabytes((14 << 20) + 1), "15 MB");
    }
}
