//! The dialogs that delete data and that ask before closing tabs.

use super::view::{Panel, rect};
use super::{Action, App, Inner, Overlay};
use crate::loader::Loader;
use crate::profile::erased;
use crate::strings::strings;
use fang_store::{Clear, Time, now};
use fang_ui::{Button, Type};

const HOUR: Time = 60 * 60 * 1000;
/// How far back the choices reach. The last one is everything.
const RANGES: [Time; 5] = [HOUR, 24 * HOUR, 7 * 24 * HOUR, 28 * 24 * HOUR, Time::MAX];

pub struct ClearDialog {
    range: usize,
    history: bool,
    cookies: bool,
    sites: bool,
    downloads: bool,
}

impl Default for ClearDialog {
    fn default() -> Self {
        Self {
            range: 0,
            history: true,
            cookies: true,
            sites: false,
            downloads: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closing {
    Window,
    Others { index: usize, only_right: bool },
}

pub struct CloseDialog {
    pub closing: Closing,
    pub count: usize,
    pub always_ask: bool,
    /// Downloads that would be deleted. Then the question is about them.
    pub lost: usize,
}

impl App {
    pub fn choose_clear(&mut self, action: Action) {
        if let Overlay::Clear(dialog) = &mut self.overlay {
            match action {
                Action::ClearRange(range) => dialog.range = range,
                Action::ClearHistory => dialog.history = !dialog.history,
                Action::ClearCookies => dialog.cookies = !dialog.cookies,
                Action::ClearSites => dialog.sites = !dialog.sites,
                Action::ClearDownloads => dialog.downloads = !dialog.downloads,
                _ => {}
            }
        }
    }

    pub fn clear_data(&mut self, dialog: ClearDialog) {
        let start = now().saturating_sub(RANGES[dialog.range]);
        if dialog.downloads {
            self.clear_downloads(start);
        }
        if !dialog.history && !dialog.cookies && !dialog.sites {
            return;
        }
        let what = Clear {
            history: dialog.history,
            // Done above, because running ones have to stay.
            downloads: false,
            sites: dialog.sites,
            cookies: dialog.cookies,
        };
        if dialog.history {
            // These are only in memory, without the time of the visit.
            self.tabs.forget_history();
            self.offer.clear();
            let restore = super::Notice::Restore;
            self.notices.retain(|notice| *notice != restore);
        }
        let cookies = dialog.cookies;
        self.worker.ask(
            move |store| {
                if cookies {
                    Loader::shared().forget(start);
                }
                // The clock may have been ahead when something was saved, so there is no end.
                let erased = erased(store.clear(what, start..Time::MAX))?;
                Ok((erased, store.sites()?))
            },
            |app, (erased, sites)| {
                app.warn_unless(erased);
                app.awake = crate::profile::awake(&sites);
                app.zooms = crate::profile::zooms(&sites);
                Loader::shared().restore_sites(&sites);
                app.renew_icons();
                if matches!(app.inner, Some(Inner::History(_))) {
                    app.read_history();
                }
                app.relayout();
                // The saved session went with the history.
                app.save();
            },
        );
    }

    pub fn clear_panel(&self, dialog: &ClearDialog, panel: &mut Panel) {
        let text = strings();
        let inside = self.dialog_box(520.0, 364.0, panel);
        let (x, y, width) = (inside.x, inside.y, inside.width);
        panel.text(rect(x, y, width, 28.0), text.clear_data, Type::Title);
        panel.dim(rect(x, y + 44.0, width, 20.0), text.time_range);
        let mut left = x;
        let labels = [
            text.last_hour,
            text.last_day,
            text.last_week,
            text.last_month,
            text.all_time,
        ];
        for (index, label) in labels.into_iter().enumerate() {
            let width = self.button_width(label);
            let kind = if index == dialog.range {
                Button::Chosen
            } else {
                Button::Plain
            };
            let area = rect(left, y + 68.0, width, 30.0);
            panel.button(area, label, kind, Action::ClearRange(index));
            left += width + 6.0;
        }
        let area = rect(x, y + 116.0, width, 26.0);
        panel.check(
            area,
            text.clear_history,
            dialog.history,
            Action::ClearHistory,
        );
        let area = rect(x, y + 148.0, width, 26.0);
        panel.check(
            area,
            text.clear_cookies,
            dialog.cookies,
            Action::ClearCookies,
        );
        let area = rect(x, y + 180.0, width, 26.0);
        panel.check(area, text.clear_sites, dialog.sites, Action::ClearSites);
        let area = rect(x, y + 212.0, width, 26.0);
        let action = Action::ClearDownloads;
        panel.check(area, text.clear_downloads, dialog.downloads, action);
        panel.dim(rect(x, y + 246.0, width, 20.0), text.clear_open_tabs);
        self.dialog_buttons(inside, text.delete, panel);
    }

    pub fn delete_folder_panel(&self, count: usize, panel: &mut Panel) {
        let text = strings();
        let inside = self.dialog_box(400.0, 170.0, panel);
        let area = rect(inside.x, inside.y, inside.width, 28.0);
        panel.text(area, text.delete_folder, Type::Title);
        let content = text.folder_content.replace("{}", &count.to_string());
        let area = rect(inside.x, inside.y + 42.0, inside.width, 22.0);
        panel.text(area, content, Type::Normal);
        self.dialog_buttons(inside, text.delete, panel);
    }

    pub fn close_panel(&self, dialog: &CloseDialog, panel: &mut Panel) {
        let text = strings();
        if dialog.lost > 0 {
            return self.lost_panel(dialog.lost, panel);
        }
        let inside = self.dialog_box(400.0, 170.0, panel);
        let question = text.close_question.replace("{}", &dialog.count.to_string());
        let area = rect(inside.x, inside.y, inside.width, 28.0);
        panel.text(area, question, Type::Title);
        let area = rect(inside.x, inside.y + 46.0, inside.width, 26.0);
        panel.check(area, text.always_ask, dialog.always_ask, Action::AlwaysAsk);
        self.dialog_buttons(inside, text.close, panel);
    }

    fn lost_panel(&self, count: usize, panel: &mut Panel) {
        let text = strings();
        let inside = self.dialog_box(440.0, 180.0, panel);
        let title = text.unfinished_downloads.replace("{}", &count.to_string());
        let area = rect(inside.x, inside.y, inside.width, 28.0);
        panel.text(area, title, Type::Title);
        let lines = self.wrap(text.unfinished_deleted, inside.width);
        let mut y = inside.y + 42.0;
        for line in lines {
            panel.text(rect(inside.x, y, inside.width, 20.0), line, Type::Small);
            y += 20.0;
        }
        self.dialog_buttons(inside, text.close, panel);
    }
}
