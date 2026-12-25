//! The bubble under the sign in the address bar: whether the connection is secure, whose
//! certificate the site has, and what is stored for it.

use super::history::date;
use super::view::{Panel, rect};
use super::{Action, App, Overlay};
use crate::loader::Loader;
use crate::place::Place;
use crate::strings::strings;
use fang_net::{Certificate, Url};
use fang_ui::{Button, Hit, Look, Type, text_width};

const WIDTH: f32 = 340.0;
const PADDING: f32 = 18.0;
const LINE: f32 = 20.0;
const LABEL: f32 = 84.0;
const BUTTON: f32 = 28.0;

pub struct SiteBubble {
    url: Url,
    secure: bool,
    certificate: Option<Certificate>,
    cookies: usize,
    /// Scripts keep something here.
    stored: bool,
}

impl App {
    pub fn open_site_bubble(&mut self) {
        let Some(url) = self.tabs.current().url().cloned() else {
            return;
        };
        let loader = Loader::shared();
        self.overlay = Overlay::Site(SiteBubble {
            secure: url.scheme() == "https",
            certificate: loader.certificate(&url),
            cookies: loader.count_cookies(&url),
            stored: loader.has_storage(&url),
            url,
        });
        self.redraw();
    }

    /// The tab may show another page by now.
    pub fn close_old_bubble(&mut self) {
        if let Overlay::Site(bubble) = &self.overlay
            && self.tabs.current().url() != Some(&bubble.url)
        {
            self.overlay = Overlay::None;
        }
    }

    pub fn forget_cookies(&mut self) {
        let Overlay::Site(bubble) = &mut self.overlay else {
            return;
        };
        let loader = Loader::shared();
        loader.forget_cookies(&bubble.url);
        bubble.cookies = loader.count_cookies(&bubble.url);
        bubble.stored = loader.has_storage(&bubble.url);
        self.worker.run(|store| Loader::shared().save(store));
    }

    /// Splits text into lines that fit.
    pub fn wrap<'a>(&self, text: &'a str, width: f32) -> Vec<&'a str> {
        let (mut lines, mut start, mut end) = (Vec::new(), 0, 0);
        for (at, _) in text.match_indices(' ').chain([(text.len(), "")]) {
            if end > start && text_width(&self.fonts, Type::Small, &text[start..at]) > width {
                lines.push(&text[start..end]);
                start = end + 1;
            }
            end = at;
        }
        lines.push(&text[start..]);
        lines
    }

    pub fn site_panel<'a>(&'a self, bubble: &'a SiteBubble, panel: &mut Panel<'a>) {
        let text = strings();
        let sign = self
            .chrome_area(Hit::Site)
            .or(self.chrome_area(Hit::Address));
        let sign = sign.unwrap_or_default();
        let left = sign.x.min(self.size.0 - WIDTH - 8.0).max(8.0);
        let top = sign.y + sign.height + 6.0;
        let (x, width) = (left + PADDING, WIDTH - 2.0 * PADDING);
        let mut y = top + PADDING;
        let mut inside = Panel::default();
        let line = |inside: &mut Panel, y: f32| {
            inside.add(rect(left, y, WIDTH, 1.0), Look::Line, None);
        };

        let host = bubble.url.host_str().unwrap_or_default();
        inside.text(rect(x, y, width, 24.0), host, Type::Heading);
        y += 30.0;
        let (title, note) = match bubble.secure {
            true => (text.secure, text.secure_note),
            false => (text.not_secure_title, text.not_secure_note),
        };
        inside.text(rect(x, y, width, LINE), title, Type::Normal);
        y += LINE + 4.0;
        for part in self.wrap(note, width) {
            inside.dim(rect(x, y, width, 18.0), part);
            y += 18.0;
        }
        y += 12.0;

        if bubble.secure {
            line(&mut inside, y);
            y += 12.0;
            inside.text(rect(x, y, width, LINE), text.certificate, Type::Normal);
            y += LINE + 4.0;
            if let Some(found) = &bubble.certificate {
                // A simple certificate names nobody but the host it was asked for.
                let subject = match found.subject.as_str() {
                    "" => host,
                    subject => subject,
                };
                let expires = found.expires as i64 * 1000;
                for (label, value) in [
                    (text.issued_to, subject.to_owned()),
                    (text.issued_by, found.issuer.clone()),
                    (text.valid_until, date(expires, text)),
                ] {
                    inside.dim(rect(x, y, LABEL, LINE), label);
                    let area = rect(x + LABEL, y, width - LABEL, LINE);
                    inside.text(area, value, Type::Small);
                    y += LINE;
                }
            } else {
                inside.dim(rect(x, y, width, LINE), text.no_certificate);
                y += LINE;
            }
            y += 12.0;
        }

        line(&mut inside, y);
        y += 10.0;
        let mut end = x + width;
        if bubble.cookies > 0 || bubble.stored {
            let button = self.button_width(text.delete);
            end -= button;
            let area = rect(end, y, button, BUTTON);
            inside.button(area, text.delete, Button::Plain, Action::ForgetCookies);
        }
        let label = match bubble.stored {
            true => text.cookies_and_data,
            false => text.cookies_of_site,
        };
        let label = label.replace("{}", &bubble.cookies.to_string());
        inside.text(rect(x, y, end - x - 8.0, BUTTON), label, Type::Small);
        y += BUTTON + 8.0;

        let percent = self.zoom_percent();
        let mut end = x + width;
        for (label, action) in [("+", Action::ZoomIn), ("−", Action::ZoomOut)] {
            end -= BUTTON;
            inside.button(rect(end, y, BUTTON, BUTTON), label, Button::Plain, action);
            if label == "+" {
                end -= 48.0;
                let shown = text.percent.replace("{}", &percent.to_string());
                let space = (48.0 - text_width(&self.fonts, Type::Small, &shown)) / 2.0;
                let area = rect(end + space, y, 48.0 - space, BUTTON);
                inside.text(area, shown, Type::Small);
            }
        }
        if percent != self.settings.zoom {
            let button = self.button_width(text.reset);
            end -= button + 6.0;
            let area = rect(end, y, button, BUTTON);
            inside.button(area, text.reset, Button::Plain, Action::ZoomReset);
        }
        inside.text(
            rect(x, y, end - x - 8.0, BUTTON),
            text.site_zoom,
            Type::Small,
        );
        y += BUTTON + 10.0;

        line(&mut inside, y);
        y += 10.0;
        let area = rect(x, y, self.button_width(text.settings), BUTTON);
        let settings = Action::Show(Place::Settings);
        inside.button(area, text.settings, Button::Plain, settings);
        y += BUTTON + 14.0;

        panel.add(rect(left, top, WIDTH, y - top), Look::Box, None);
        panel.elements.append(&mut inside.elements);
    }
}

#[cfg(test)]
impl SiteBubble {
    /// As if the page had come over a secure connection.
    pub fn with_certificate(url: Url, certificate: Option<Certificate>) -> Self {
        Self {
            url,
            secure: true,
            certificate,
            cookies: 0,
            stored: false,
        }
    }
}
