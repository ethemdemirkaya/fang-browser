//! The page with the settings. It only has what works.

use super::view::{Panel, rect};
use super::{Action, App};
use crate::profile::{BarMode, Settings};
use crate::strings::strings;
use crate::tabs::zoom_step;
use fang_ui::{Button, Type};

const ROW: f32 = 46.0;
const GROUP: f32 = 48.0;
const TOP: f32 = 64.0;
pub const SETTINGS_HEIGHT: f32 = TOP + 4.0 * GROUP + 8.0 * ROW + 40.0;

/// Puts rows below each other.
struct List<'a, 'b> {
    app: &'a App,
    panel: &'b mut Panel<'a>,
    x: f32,
    width: f32,
    y: f32,
}

impl List<'_, '_> {
    fn group(&mut self, name: &'static str) {
        let area = rect(self.x, self.y + 12.0, self.width, GROUP - 12.0);
        self.panel.text(area, name, Type::Heading);
        self.y += GROUP;
    }

    fn check(&mut self, label: &'static str, on: bool, change: Settings) {
        let area = rect(self.x + 12.0, self.y, self.width - 24.0, ROW - 8.0);
        self.panel.check(area, label, on, Action::Set(change));
        self.y += ROW;
    }

    /// A row of buttons of which one is chosen.
    fn choice(&mut self, label: &'static str, choices: &[(&'static str, Settings)]) {
        let text = rect(self.x + 12.0, self.y, self.width - 24.0, ROW - 8.0);
        self.panel.text(text, label, Type::Normal);
        let mut end = self.x + self.width - 12.0;
        for (label, change) in choices.iter().rev() {
            let width = self.app.button_width(label);
            let kind = if *change == self.app.settings {
                Button::Chosen
            } else {
                Button::Plain
            };
            let area = rect(end - width, self.y + 4.0, width, 30.0);
            self.panel.button(area, *label, kind, Action::Set(*change));
            end -= width + 6.0;
        }
        self.y += ROW;
    }
}

impl App {
    pub fn settings_panel<'a>(&'a self, panel: &mut Panel<'a>) {
        let text = strings();
        let now = self.settings;
        let (x, width) = self.column();
        let y = TOP - self.tabs.current().scroll;
        panel.text(rect(x, y - 44.0, width, 32.0), text.settings, Type::Title);
        let mut list = List {
            app: self,
            panel,
            x,
            width,
            y,
        };
        list.group(text.on_start);
        let change = Settings {
            restore: !now.restore,
            ..now
        };
        list.check(text.restore_tabs, now.restore, change);
        if now.clear_on_exit {
            let area = rect(x + 38.0, list.y - 18.0, width - 50.0, 16.0);
            list.panel.dim(area, text.restore_tabs_off);
        }

        list.group(text.tabs);
        let change = Settings {
            warn_close: !now.warn_close,
            ..now
        };
        list.check(text.warn_close, now.warn_close, change);
        let last_tab = |last_tab_closes| Settings {
            last_tab_closes,
            ..now
        };
        list.choice(
            text.last_tab,
            &[
                (text.last_tab_window, last_tab(true)),
                (text.last_tab_new, last_tab(false)),
            ],
        );

        list.group(text.appearance);
        let bar = |bar| Settings { bar, ..now };
        list.choice(
            text.bar_folder,
            &[
                (text.bar_always, bar(BarMode::Always)),
                (text.bar_new_tab, bar(BarMode::NewTab)),
                (text.bar_never, bar(BarMode::Never)),
            ],
        );
        self.zoom_row(&mut list);

        list.group(text.privacy);
        let days = |history_days| Settings {
            history_days,
            ..now
        };
        list.choice(
            text.keep_history,
            &[
                (text.days_7, days(7)),
                (text.days_30, days(30)),
                (text.days_90, days(90)),
                (text.days_365, days(365)),
                (text.forever, days(0)),
            ],
        );
        let change = Settings {
            clear_on_exit: !now.clear_on_exit,
            ..now
        };
        list.check(text.clear_on_exit, now.clear_on_exit, change);
        let button = self.button_width(text.clear_data);
        let area = rect(x + 12.0, list.y, button, 32.0);
        list.panel
            .button(area, text.clear_data, Button::Plain, Action::ClearData);
    }

    fn zoom_row(&self, list: &mut List) {
        let now = self.settings;
        let end = list.x + list.width - 12.0;
        let area = rect(list.x + 12.0, list.y, list.width - 160.0, ROW - 8.0);
        list.panel.text(area, strings().default_zoom, Type::Normal);
        for (x, sign, closer) in [(end - 132.0, "−", false), (end - 32.0, "+", true)] {
            let zoom = zoom_step(now.zoom, closer);
            let area = rect(x, list.y + 4.0, 32.0, 30.0);
            let change = Action::Set(Settings { zoom, ..now });
            list.panel.button(area, sign, Button::Plain, change);
        }
        let percent = strings().percent.replace("{}", &now.zoom.to_string());
        let width = fang_ui::text_width(&self.fonts, Type::Normal, &percent);
        let area = rect(end - 66.0 - width / 2.0, list.y + 4.0, width + 1.0, 30.0);
        list.panel.text(area, percent, Type::Normal);
        list.y += ROW;
    }
}
