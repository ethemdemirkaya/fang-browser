//! The bar that finds text in the page.

use super::view::{Panel, rect};
use super::{Action, App, Focus};
use fang_sandbox::message::Go;
use fang_ui::{Button, Look, TextField, icons};

const WIDTH: f32 = 396.0;

#[derive(Default)]
pub struct FindBar {
    pub field: TextField,
    match_case: bool,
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
        if !self.tabs.current().has_page() {
            return;
        }
        let bar = self.find.get_or_insert_default();
        bar.field.select_all();
        self.focus = Focus::Find;
        self.over = super::input::Over::Nothing;
    }

    /// Closes the bar and removes the marks from the page.
    pub fn end_find(&mut self) {
        if self.find.take().is_some()
            && let Some(loaded) = &mut self.tabs.current_mut().loaded
        {
            loaded.find("", false, Go::To(0), false);
        }
    }

    pub fn close_find(&mut self) {
        self.end_find();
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

    /// Searches after the text or the page changed. `jump` goes to the first match from the
    /// visible part on. The page process looks for it, and the answer comes later.
    pub fn find_again(&mut self, jump: bool) {
        let tab = self.tabs.current_mut();
        let (Some(bar), Some(loaded)) = (&self.find, &mut tab.loaded) else {
            return;
        };
        let go = if jump {
            Go::From(tab.scroll)
        } else {
            Go::To(loaded.found.at)
        };
        loaded.find(bar.field.text(), bar.match_case, go, jump);
    }

    pub fn find_next(&mut self, forward: bool) {
        let Some(bar) = &self.find else {
            return self.open_find();
        };
        if let Some(loaded) = &mut self.tabs.current_mut().loaded
            && loaded.found.count > 0
        {
            let count = loaded.found.count;
            let step = if forward { 1 } else { count - 1 };
            let next = (u64::from(loaded.found.at) + u64::from(step)) % u64::from(count);
            loaded.find(bar.field.text(), bar.match_case, Go::To(next as u32), true);
        }
        self.redraw();
    }

    /// Scrolls to a match, unless it can already be seen.
    pub fn show_match(&mut self, (y, height): (f32, f32)) {
        // The bar itself covers the top.
        let (view, covered) = (self.viewport().height, 60.0 / self.zoom());
        let place = y - self.tabs.current().scroll;
        if place < covered || place + height > view {
            self.scroll_to(y - view / 3.0);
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
        let loaded = self.tabs.current().loaded.as_ref();
        let found = loaded.map_or_else(Default::default, |loaded| loaded.found);
        let number = found.count.min(found.at + 1);
        let count = format!("{number}/{}", found.count);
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
}
