//! The bar that finds text in the page.

use super::view::{Panel, rect};
use super::{Action, App, Focus};
use crate::find::{Match, pieces, search};
use fang_css::Color;
use fang_layout::{Item, Page, Rect};
use fang_paint::Canvas;
use fang_ui::{Button, Look, TextField, icons};

const WIDTH: f32 = 396.0;
const FOUND: Color = Color::rgb(0xffeb3b);
const CURRENT: Color = Color::rgb(0xff9632);

#[derive(Default)]
pub struct FindBar {
    pub field: TextField,
    match_case: bool,
    matches: Vec<Match>,
    /// The match that is shown.
    at: usize,
}

impl App {
    pub fn open_find(&mut self) {
        if self.inner.is_some() {
            // These pages have their own search.
            if self.search_field().is_some() {
                self.focus = Focus::Search;
            }
            return;
        }
        if self.tabs.current().page.is_none() {
            return;
        }
        let bar = self.find.get_or_insert_default();
        bar.field.select_all();
        self.focus = Focus::Find;
        self.over = super::input::Over::Nothing;
    }

    pub fn close_find(&mut self) {
        self.find = None;
        if self.focus == Focus::Find {
            self.focus = Focus::Page;
        }
        self.redraw();
    }

    pub fn toggle_match_case(&mut self) {
        if let Some(bar) = &mut self.find {
            bar.match_case = !bar.match_case;
            self.find_again(true);
        }
    }

    /// Searches after the text or the layout changed. `jump` goes to the first match from the
    /// visible part on.
    pub fn find_again(&mut self, jump: bool) {
        let tab = self.tabs.current();
        let (Some(bar), Some(page)) = (&mut self.find, &tab.page) else {
            return;
        };
        bar.matches = search(page, &self.fonts, bar.field.text(), bar.match_case);
        if jump {
            let below = bar.matches.iter().position(|found| {
                let mut areas = pieces(page, &self.fonts, *found);
                areas.next().is_some_and(|(area, ..)| area.y >= tab.scroll)
            });
            bar.at = below.unwrap_or(0);
            self.show_match();
        }
        // After a new layout there may be fewer.
        if let Some(bar) = &mut self.find {
            bar.at = bar.at.min(bar.matches.len().saturating_sub(1));
        }
    }

    pub fn find_next(&mut self, forward: bool) {
        let Some(bar) = &mut self.find else {
            return self.open_find();
        };
        let count = bar.matches.len();
        if count > 0 {
            bar.at = (bar.at + if forward { 1 } else { count - 1 }) % count;
            self.show_match();
        }
        self.redraw();
    }

    /// Scrolls to the match, unless it can already be seen.
    fn show_match(&mut self) {
        let tab = self.tabs.current();
        let (Some(bar), Some(page)) = (&self.find, &tab.page) else {
            return;
        };
        let found = bar.matches.get(bar.at);
        let area = found.and_then(|found| pieces(page, &self.fonts, *found).next());
        let Some((area, ..)) = area else {
            return;
        };
        // The bar itself covers the top.
        let (view, covered) = (self.viewport().height, 60.0 / self.zoom());
        let place = area.y - tab.scroll;
        if place < covered || place + area.height > view {
            self.scroll_to(area.y - view / 3.0);
        }
    }

    pub fn find_panel<'a>(&'a self, top: f32, panel: &mut Panel<'a>) {
        let Some(bar) = &self.find else {
            return;
        };
        let width = WIDTH.min(self.size.0 - 16.0);
        let x = self.size.0 - width - 20.0_f32.min((self.size.0 - width) / 2.0);
        let y = top + 4.0;
        panel.add(rect(x, y, width, 44.0), Look::Box, None);
        let right = x + width;
        let field = rect(x + 6.0, y + 6.0, width - 218.0, 32.0);
        panel.field(field, &bar.field, "", Focus::Find, self.focus);
        let number = if bar.matches.is_empty() {
            0
        } else {
            bar.at + 1
        };
        let count = format!("{number}/{}", bar.matches.len());
        panel.dim(rect(right - 204.0, y + 6.0, 62.0, 32.0), count);
        panel.add(rect(right - 138.0, y + 10.0, 1.0, 24.0), Look::Line, None);
        let slot = |index: f32| rect(right - 132.0 + index * 32.0, y + 8.0, 28.0, 28.0);
        let kind = if bar.match_case {
            Button::Chosen
        } else {
            Button::Plain
        };
        panel.button(slot(0.0), "Aa", kind, Action::MatchCase);
        panel.icon(slot(1.0), icons::BACK, 1, Action::FindNext(false));
        panel.icon(slot(2.0), icons::FORWARD, 1, Action::FindNext(true));
        panel.icon(slot(3.0), icons::STOP, 0, Action::CloseFind);
    }

    /// Paints the matches: a coloured area with the same text on it again.
    pub fn draw_matches(&self, page: &Page, scroll: f32, zoom: f32, canvas: &mut Canvas) {
        let Some(bar) = &self.find else {
            return;
        };
        let view = canvas.height as f32 / zoom;
        for (index, found) in bar.matches.iter().enumerate() {
            for (area, piece, item) in pieces(page, &self.fonts, *found) {
                let y = area.y - scroll;
                let Item::Text { baseline, font, .. } = item else {
                    continue;
                };
                if y > view || y + area.height < 0.0 {
                    continue;
                }
                let area = Rect {
                    x: area.x * zoom,
                    y: y * zoom,
                    width: area.width * zoom,
                    height: area.height * zoom,
                };
                let color = if index == bar.at { CURRENT } else { FOUND };
                canvas.fill(area, color);
                let mut font = *font;
                font.size *= zoom;
                let baseline = (baseline - scroll) * zoom;
                canvas.text(&self.fonts, area.x, baseline, piece, font, Color::BLACK);
            }
        }
    }
}
