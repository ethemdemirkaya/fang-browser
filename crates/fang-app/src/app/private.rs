//! What is different in a private window: its first page, how one is opened, and how it follows
//! changes that another window makes to the profile.

use super::start::StartPage;
use super::view::{Panel, rect};
use super::{Action, App, Event, Focus};
use crate::filters::Filters;
use crate::loader::Loader;
use crate::network::{Choices, SystemProxy};
use crate::profile::Settings;
use crate::strings::strings;
use crate::tabs::is_web;
use fang_css::Color;
use fang_layout::Rect;
use fang_net::Url;
use fang_store::{TOOLBAR, keys};
use fang_ui::{Look, Type, icons, text_width};

pub const GROUND: Color = Color::rgb(0x1a1328);
const CARD: Color = Color::rgb(0x2a2040);
const CIRCLE: Color = Color::rgb(0x4a3678);
const WIDTH: f32 = 760.0;
const TOP: f32 = 36.0;
const SIGN: f32 = 72.0;
const PADDING: f32 = 20.0;
const LINE: f32 = 19.0;
/// Between two sentences.
const GAP: f32 = 10.0;
const HEADING: f32 = 38.0;

impl App {
    pub fn is_private(&self) -> bool {
        self.private
    }

    /// Opens a private window, or a tab in the one that is open. For a link of a page, the site
    /// does not learn from where. This is all that a menu needs.
    pub fn open_private(&mut self, url: Option<Url>) {
        let url = url.filter(is_web);
        if self.private {
            return self.event(Event::Open(url));
        }
        if let Err(error) = crate::private::start(self.dir.as_deref(), url.as_ref()) {
            self.notify(strings().no_private.replace("{}", &error.to_string()));
        }
    }

    /// The window has the keyboard now. Meanwhile somebody may have changed bookmarks or settings
    /// in the other window. This is the only time to look, so nothing has to be asked again and
    /// again.
    pub fn focused(&mut self) {
        self.system_proxy_changed(SystemProxy::read());
        let (before, private) = (self.settings, self.private);
        let old_folder = self.folder_setting().to_owned();
        self.worker.ask_kept(
            move |store| {
                if !private && !store.changed_elsewhere()? {
                    return Ok(None);
                }
                Ok(Some((
                    Settings::read(store)?,
                    store.setting(&keys::DOWNLOAD_FOLDER)?,
                    store.search_engines()?,
                    Filters::read(store)?,
                    Choices::read(store)?,
                    store.bookmarks(TOOLBAR)?,
                )))
            },
            move |app, news| {
                let Some((settings, folder, engines, filters, network, bar)) = news else {
                    return;
                };
                // A change that was made here since the question is newer.
                if app.settings == before && settings != before {
                    app.settings = settings;
                    Loader::shared().shields().set_settings(settings.shields());
                    app.follow_sites();
                    app.relayout();
                }
                if app.folder_setting() == old_folder {
                    app.follow_folder(folder);
                }
                app.engines_changed(engines);
                if filters != app.filters {
                    app.filters = filters;
                    app.renew_filters();
                }
                app.network_changed(network);
                if !private || bar != app.bar {
                    app.marks_changed();
                }
            },
        );
    }

    // The page of an empty tab.

    /// Left edge and width of everything on it.
    fn private_column(&self) -> (f32, f32) {
        let view = self.viewport().width - super::input::SCROLLBAR;
        let width = (view - 32.0).min(WIDTH);
        ((view - width) / 2.0 + super::input::SCROLLBAR / 2.0, width)
    }

    /// The search field, where it is now.
    pub fn private_field(&self) -> Rect {
        let (x, width) = self.private_column();
        let field = width.min(600.0);
        let y = TOP + SIGN + 64.0 - self.tabs.current().scroll;
        rect(x + (width - field) / 2.0, y, field, 48.0)
    }

    /// The two lists, and whether they are next to each other.
    fn private_lists(&self) -> ([(&'static str, [&'static str; 3]); 2], bool) {
        let text = strings();
        let lists = [
            (text.private_does, text.private_does_list),
            (text.private_does_not, text.private_does_not_list),
        ];
        (lists, self.private_column().1 > 560.0)
    }

    fn list_width(&self) -> f32 {
        let (width, beside) = (self.private_column().1, self.private_lists().1);
        if beside { (width - 16.0) / 2.0 } else { width }
    }

    fn list_height(&self, sentences: &[&str]) -> f32 {
        let room = self.list_width() - 2.0 * PADDING - 16.0;
        let lines = sentences.iter().map(|part| self.wrap(part, room).len());
        let lines = lines.sum::<usize>() as f32 * LINE;
        2.0 * PADDING + HEADING + lines + (sentences.len() as f32 - 1.0) * GAP
    }

    pub fn private_height(&self) -> f32 {
        let (lists, beside) = self.private_lists();
        let [a, b] = lists.map(|(_, sentences)| self.list_height(&sentences));
        let lists = if beside { a.max(b) } else { a + 16.0 + b };
        TOP + SIGN + 64.0 + 48.0 + 32.0 + lists + 32.0
    }

    pub fn private_panel<'a>(&'a self, page: &'a StartPage, panel: &mut Panel<'a>) {
        let text = strings();
        let (x, width) = self.private_column();
        let top = TOP - self.tabs.current().scroll;
        let middle = x + width / 2.0;
        let circle = rect(middle - SIGN / 2.0, top, SIGN, SIGN);
        panel.add(circle, Look::Sign(icons::PRIVATE, CIRCLE), None);
        let wide = text_width(&self.fonts, Type::Title, text.private_title).ceil() + 1.0;
        let wide = wide.min(width);
        let title = rect(middle - wide / 2.0, top + SIGN + 16.0, wide, 28.0);
        panel.text(title, text.private_title, Type::Title);

        let field = self.private_field();
        let engine = self.omnibox.engine_name().filter(|_| self.is_typing());
        let hint = engine.unwrap_or(text.search_web);
        panel.field(field, &page.search, hint, Focus::Search, self.focus);
        let button = rect(field.x + field.width - 42.0, field.y + 8.0, 32.0, 32.0);
        panel.icon(button, icons::SEARCH, 0, Action::StartSearch);

        let (lists, beside) = self.private_lists();
        let wide = self.list_width();
        let heights = lists.map(|(_, sentences)| self.list_height(&sentences));
        let (mut left, mut y) = (x, field.y + 48.0 + 32.0);
        for ((heading, sentences), height) in lists.into_iter().zip(heights) {
            let height = if beside {
                heights[0].max(heights[1])
            } else {
                height
            };
            panel.add(rect(left, y, wide, height), Look::Shade(CARD), None);
            let (inside, room) = (left + PADDING, wide - 2.0 * PADDING);
            let area = rect(inside, y + PADDING - 4.0, room, 24.0);
            panel.text(area, heading, Type::Heading);
            let mut line = y + PADDING + HEADING;
            for sentence in sentences {
                let dot = rect(inside, line + LINE / 2.0 - 2.5, 5.0, 5.0);
                panel.add(dot, Look::Shade(Color::rgb(0xa78bfa)), None);
                for part in self.wrap(sentence, room - 16.0) {
                    let area = rect(inside + 16.0, line, room - 16.0, LINE);
                    panel.text(area, part, Type::Small);
                    line += LINE;
                }
                line += GAP;
            }
            if beside {
                left += wide + 16.0;
            } else {
                y += height + 16.0;
            }
        }
    }
}
