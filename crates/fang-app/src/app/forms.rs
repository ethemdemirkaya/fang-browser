//! What the person does with a page, and what forms want in return. A page can lie in every
//! message, so it only gets something shortly after a click or a key that went to it, and
//! only once.

use super::view::{Panel, rect};
use super::{App, Event, Focus, Overlay};
use crate::notice::{font, wrap};
use crate::page::{Going, Reload};
use crate::post::{Post, endings};
use crate::strings::strings;
use crate::tabs::is_web;
use fang_forms::query;
use fang_net::Url;
use fang_sandbox::forms::{Input, Key as PageKey, MAX_TEXT, Pick, Private, Submission, Wants};
use fang_ui::Type;
use fang_ui::motion::KEY_SCROLL;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use winit::keyboard::{Key, NamedKey};

/// How long after a click or key a page may ask for something. Large pages need a while.
const GRANT: Duration = Duration::from_secs(5);
/// How long a key waits for a busy page to tell which keys it wants.
const KEY_TIME: Duration = Duration::from_millis(50);
/// A dialog that has just opened does not take an Enter that was meant for the page.
const SETTLE: Duration = Duration::from_millis(600);

/// A form on its way, as far as the browser process has made it.
pub struct Outgoing {
    url: Url,
    post: Option<Post>,
    secret: bool,
    from: Url,
    new_tab: bool,
}

/// What the current page may still ask for.
#[derive(Default)]
pub struct Grants {
    /// The last click or key that went to the page.
    touched: Option<Instant>,
    /// The person wants to copy something.
    copying: Option<Instant>,
    /// The page that a file dialog is open for.
    picking: Option<u64>,
    /// When a dialog about a form opened.
    asked: Option<Instant>,
}

/// How a script leaves its page.
enum Move {
    /// To an address, and whether the person has just used the page.
    Script(Going, bool),
    /// With a form, or a link that it clicked, without the person.
    Form(Submission),
}

/// Only addresses of the web can be opened by a page.
fn web_address(text: &str) -> Option<Url> {
    Url::parse(text).ok().filter(is_web)
}

pub fn take_fresh(at: &mut Option<Instant>) -> bool {
    at.take().is_some_and(|at| at.elapsed() < GRANT)
}

impl App {
    /// Passes on what the person does. The page may answer with a wish.
    fn use_page(&mut self, input: Input) {
        if let Some(loaded) = &mut self.tabs.current_mut().loaded {
            loaded.input(input);
            self.grants.touched = Some(Instant::now());
        }
    }

    pub fn press_page(&mut self, clicks: u8) {
        let (x, y) = self.page_mouse();
        let shift = self.modifiers.shift_key();
        self.use_page(Input::Press {
            x,
            y,
            clicks,
            shift,
        });
        self.redraw();
    }

    pub fn drag_page(&mut self) {
        let (x, y) = self.page_mouse();
        self.use_page(Input::Drag { x, y });
        // Text goes on above and below the window. A field scrolls itself.
        let status = self.tabs.current().loaded.as_ref().map(|page| page.status);
        if status.is_some_and(|status| status.wants != Wants::Text) {
            let below = (y - self.viewport().height).max(0.0);
            let way = below + y.min(0.0);
            if way != 0.0 {
                self.glide(2.0 * way, KEY_SCROLL);
            }
        }
    }

    pub fn release_page(&mut self) {
        let (x, y) = self.page_mouse();
        let control = self.modifiers.control_key();
        self.use_page(Input::Release { x, y, control });
    }

    /// Scrolls what is under the mouse, if that is not the page itself.
    pub fn wheel_page(&mut self, by: f32) -> bool {
        let Some((x, y)) = self.pointer() else {
            return false;
        };
        let Some(loaded) = &mut self.tabs.current_mut().loaded else {
            return false;
        };
        let can = if by > 0.0 {
            loaded.status.down
        } else {
            loaded.status.up
        };
        if can {
            loaded.input(Input::Wheel { x, y, by });
            self.redraw();
        }
        can
    }

    /// Text from an input method for a field of the page.
    pub fn type_into_page(&mut self, text: &str) {
        self.show_page(KEY_TIME);
        let loaded = self.tabs.current().loaded.as_ref();
        if self.focus == Focus::Page
            && matches!(self.overlay, Overlay::None)
            && loaded.is_some_and(|loaded| loaded.status.wants == Wants::Text)
        {
            self.send_text(text);
        }
    }

    fn send_text(&mut self, text: &str) {
        let text = text[..text.floor_char_boundary(MAX_TEXT)].to_owned();
        self.use_page(Input::Text(Private(text)));
        self.redraw();
    }

    /// Gives a key to the page, if the element with the focus wants it.
    pub fn page_key(&mut self, key: &Key, text: Option<&str>, control: bool) -> bool {
        // The last key may have moved the focus.
        self.show_page(KEY_TIME);
        let Some(loaded) = self.tabs.current().loaded.as_ref() else {
            return false;
        };
        if loaded.problem.is_some() {
            return false;
        }
        let status = loaded.status;
        let (typing, arrows) = (
            status.wants == Wants::Text,
            status.wants == Wants::Arrows || status.open,
        );
        let pressing = status.wants != Wants::Nothing;
        let named = match key.as_ref() {
            Key::Named(key) => key,
            Key::Character(letter) if control => {
                let letter = letter.to_lowercase();
                // Text of the page can be selected and copied without a field.
                if !typing && !matches!(&*letter, "a" | "c") {
                    return false;
                }
                let key = match &*letter {
                    "a" => PageKey::SelectAll,
                    "z" if self.modifiers.shift_key() => PageKey::Redo,
                    "z" => PageKey::Undo,
                    "y" => PageKey::Redo,
                    "c" => PageKey::Copy,
                    "x" => PageKey::Cut,
                    "v" => {
                        self.paste_into_page();
                        return true;
                    }
                    _ => return false,
                };
                self.edit_page(key);
                return true;
            }
            _ => {
                let text = text.filter(|text| !text.contains(char::is_control));
                if let Some(text) = text.filter(|_| typing || arrows || status.keys) {
                    self.send_text(text);
                }
                return text.is_some() && (typing || arrows);
            }
        };
        let (key, wanted) = match named {
            NamedKey::Tab if !control => (PageKey::Tab, true),
            NamedKey::Space if typing => {
                self.send_text(" ");
                return true;
            }
            NamedKey::Escape => (PageKey::Escape, status.open),
            NamedKey::Enter => (PageKey::Enter, pressing),
            NamedKey::Space => (PageKey::Space, pressing),
            NamedKey::ArrowUp => (PageKey::Up, typing || arrows),
            NamedKey::ArrowDown => (PageKey::Down, typing || arrows),
            NamedKey::ArrowLeft => (PageKey::Left, typing || arrows),
            NamedKey::ArrowRight => (PageKey::Right, typing || arrows),
            NamedKey::Home => (PageKey::Home, typing || arrows),
            NamedKey::End => (PageKey::End, typing || arrows),
            NamedKey::PageUp => (PageKey::PageUp, typing || status.open),
            NamedKey::PageDown => (PageKey::PageDown, typing || status.open),
            NamedKey::Backspace => (PageKey::Backspace, typing),
            NamedKey::Delete => (PageKey::Delete, typing),
            _ => return false,
        };
        // Scripts hear of the others too, but the browser still uses them.
        if wanted || status.keys {
            self.send_key(key, control);
        }
        wanted
    }

    pub fn paste_into_page(&mut self) {
        if let Some(text) = self.paste_text() {
            self.send_text(&text);
        }
    }

    /// Lets the page do this with its field, or with the selected text.
    pub fn edit_page(&mut self, key: PageKey) {
        if matches!(key, PageKey::Copy | PageKey::Cut) {
            self.grants.copying = Some(Instant::now());
        }
        self.send_key(key, true);
    }

    fn send_key(&mut self, key: PageKey, control: bool) {
        let shift = self.modifiers.shift_key();
        self.use_page(Input::Key {
            key,
            shift,
            control,
        });
        self.redraw();
    }

    /// Nothing that the page asked for before counts any more.
    pub fn forget_wishes(&mut self) {
        (self.grants.touched, self.grants.copying) = (None, None);
        self.forget_menu();
        if let Some(loaded) = &mut self.tabs.current_mut().loaded {
            loaded.take_wishes();
        }
    }

    /// Does what the current page wants, if the person has just used it.
    pub fn follow_wishes(&mut self) {
        let Some(loaded) = &mut self.tabs.current_mut().loaded else {
            return;
        };
        let has_scripts = loaded.scripts;
        let wishes = loaded.take_wishes();
        let shown = self.tabs.current().shown;
        if let Some((y, height)) = wishes.reveal {
            let view = self.viewport().height;
            let scroll = self.tabs.current().scroll;
            if y < scroll || height > view {
                self.scroll_to(y);
            } else if y + height > scroll + view {
                self.scroll_to(y + height - view);
            }
        }
        if let Some(text) = wishes.copy
            && take_fresh(&mut self.grants.copying)
        {
            self.copy_text(&text);
        }
        if let Some((number, target)) = wishes.target
            && matches!(self.overlay, Overlay::None)
        {
            self.menu_answered(number, target);
        }
        if let Some(pick) = wishes.pick
            && self.grants.picking.is_none()
            && let Some(page) = shown
            && take_fresh(&mut self.grants.touched)
        {
            self.grants.picking = Some(page);
            self.ask_for_files(&pick);
        }
        if let Some(y) = wishes.scroll {
            self.scroll_to(y);
        }
        let touched = self.grants.touched;
        if let Some(submission) = wishes.submit {
            if matches!(self.overlay, Overlay::None) && take_fresh(&mut self.grants.touched) {
                return self.submit(submission);
            } else if has_scripts {
                return self.move_on(self.tabs.active(), Move::Form(submission));
            }
        }
        if let Some(by) = wishes.go {
            let touched = touched.is_some_and(|at| at.elapsed() < GRANT);
            return self.travel_for_script(self.tabs.active(), by, touched);
        }
        if let Some(going) = wishes.going {
            if !going.new_tab {
                let touched = touched.is_some_and(|at| at.elapsed() < GRANT);
                self.move_on(self.tabs.active(), Move::Script(going, touched));
            } else if matches!(self.overlay, Overlay::None)
                && take_fresh(&mut self.grants.touched)
                && let Some(url) = web_address(&going.url)
            {
                let from = self.tabs.current().url().cloned();
                self.open(url, from, true);
            }
        }
    }

    /// Scripts of a tab in the background may only go to another page in it.
    pub fn follow_hidden(&mut self, index: usize) {
        let tab = self.tabs.get_mut(index);
        let Some(loaded) = tab.and_then(|tab| tab.loaded.as_mut()) else {
            return;
        };
        let has_scripts = loaded.scripts;
        let wishes = loaded.take_wishes();
        if let Some(submission) = wishes.submit
            && has_scripts
        {
            self.move_on(index, Move::Form(submission));
        } else if let Some(going) = wishes.going
            && !going.new_tab
        {
            self.move_on(index, Move::Script(going, false));
        } else if let Some(by) = wishes.go {
            self.travel_for_script(index, by, false);
        } else if let Some(y) = wishes.scroll
            && let Some(tab) = self.tabs.get_mut(index)
        {
            tab.scroll = y;
        }
    }

    /// A script goes back or forward. Without the person this only works a few times in a row.
    fn travel_for_script(&mut self, index: usize, by: i32, touched: bool) {
        let is_active = index == self.tabs.active();
        if let Some(tab) = self.tabs.get_mut(index)
            && (touched || tab.may_move())
        {
            if !touched {
                tab.limit_files(is_active);
            }
            self.travel_by(index, by);
        }
    }

    /// A script takes its own tab to another page. Without the person this only works a few
    /// times in a row, opens no window and leaves no step in the history, so that the way back
    /// is not blocked.
    fn move_on(&mut self, index: usize, to: Move) {
        let is_active = index == self.tabs.active();
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        let Some(loaded) = tab
            .loaded
            .as_ref()
            .filter(|loaded| loaded.problem.is_none())
        else {
            return;
        };
        let from = loaded.url.clone();
        let mut replace = false;
        let (url, post, secret, touched) = match to {
            Move::Script(going, touched) => {
                let Some(url) = web_address(&going.url) else {
                    return;
                };
                replace = going.replace;
                (url, None, false, touched)
            }
            Move::Form(submission) => {
                let Some(mut url) = web_address(&submission.url) else {
                    return;
                };
                // The person is only asked about forms that they sent.
                let insecure = from.scheme() == "https" && url.scheme() == "http";
                let has_entries = submission.entries.is_some();
                if submission.new_tab || insecure && has_entries {
                    return;
                }
                let mut post = None;
                if let Some(entries) = submission.entries {
                    if submission.post {
                        let (encoding, secret) = (submission.encoding, submission.secret);
                        post = Some(Post::new(encoding, &entries, &loaded.files, secret));
                    } else {
                        url.set_query(Some(&query(&entries)));
                    }
                }
                (url, post, submission.secret, false)
            }
        };
        if !touched && !tab.may_move() {
            return;
        }
        let reload = if post.is_none() && url == from {
            Reload::Page
        } else {
            Reload::Nothing
        };
        if !touched {
            tab.limit_files(is_active);
        }
        let step = tab.step();
        tab.from = Some(from);
        tab.submit(url, post, secret);
        if replace || !touched {
            tab.forget_step(step);
        }
        if is_active {
            self.end_find();
        }
        self.load(index, Some(false), reload);
        self.changed();
    }

    fn submit(&mut self, submission: Submission) {
        let (Ok(mut url), Some(loaded)) = (
            Url::parse(&submission.url),
            self.tabs.current().loaded.as_ref(),
        ) else {
            return;
        };
        if !is_web(&url) {
            return;
        }
        let from = loaded.url.clone();
        let Some(entries) = submission.entries else {
            if let Some(name) = submission.save
                && !submission.new_tab
                && url.origin() == from.origin()
            {
                return self.save_link(url, Some(name), false, false);
            }
            return self.open(url, Some(from), submission.new_tab);
        };
        let secret = submission.secret;
        let post = if submission.post {
            let encoding = submission.encoding;
            Some(Post::new(encoding, &entries, &loaded.files, secret))
        } else {
            url.set_query(Some(&query(&entries)));
            None
        };
        let insecure = from.scheme() == "https" && url.scheme() == "http";
        let outgoing = Outgoing {
            url,
            post,
            secret,
            from,
            new_tab: submission.new_tab,
        };
        if insecure {
            self.ask_about_form(Overlay::Insecure(Box::new(outgoing)));
        } else {
            self.send_form(outgoing);
        }
    }

    pub fn send_form(&mut self, form: Outgoing) {
        if form.new_tab {
            self.tabs.open(None, false);
        }
        self.end_find();
        let tab = self.tabs.current_mut();
        tab.from = Some(form.from);
        tab.submit(form.url, form.post, form.secret);
        self.load(
            self.tabs.active(),
            Some(false),
            crate::page::Reload::Nothing,
        );
        if form.new_tab {
            self.shown_tab_changed();
        }
        self.focus = Focus::Page;
        self.changed();
    }

    /// Loads a page again, after asking if that sends a form again.
    pub fn reload(&mut self, index: usize, reload: crate::page::Reload) {
        let tab = self.tabs.list().get(index);
        if tab.is_some_and(crate::tabs::Tab::would_send) {
            if index != self.tabs.active() {
                self.select_tab(index);
            }
            self.ask_about_form(Overlay::Resend);
        } else {
            self.load(index, None, reload);
        }
    }

    /// The button on the page that is shown instead of the answer to a form.
    pub fn send_again(&mut self) {
        self.tabs.current_mut().allow_sending();
        self.load(self.tabs.active(), None, crate::page::Reload::Page);
    }

    fn ask_about_form(&mut self, overlay: Overlay) {
        self.overlay = overlay;
        self.focus = Focus::Page;
        self.grants.asked = Some(Instant::now());
        self.redraw();
    }

    #[cfg(test)]
    pub fn grants_asked_now(&mut self) {
        self.grants.asked = Some(Instant::now());
    }

    /// Whether a dialog opened only just now, so that Enter may have been meant for the page.
    pub fn is_dialog_new(&self) -> bool {
        matches!(self.overlay, Overlay::Resend | Overlay::Insecure(_))
            && self.grants.asked.is_some_and(|at| at.elapsed() < SETTLE)
    }

    /// Opens the dialog of Windows on its own thread.
    fn ask_for_files(&mut self, pick: &Pick) {
        let Some(window) = &self.window else { return };
        let mut dialog = rfd::FileDialog::new().set_parent(window);
        let endings = endings(&pick.accept);
        if !endings.is_empty() {
            let text = strings();
            dialog = dialog.add_filter(text.accepted_files, &endings);
            dialog = dialog.add_filter(text.all_files, &["*"]);
        }
        let (send, multiple) = (self.send.clone(), pick.multiple);
        std::thread::spawn(move || {
            let paths = if multiple {
                dialog.pick_files()
            } else {
                dialog.pick_file().map(|path| vec![path])
            };
            let answer = move |app: &mut Self| app.files_chosen(paths.unwrap_or_default());
            send(Event::Answer(Box::new(answer)));
        });
    }

    /// The page may be gone by now. Without files, everything stays as it was.
    pub fn files_chosen(&mut self, paths: Vec<PathBuf>) {
        let Some(page) = self.grants.picking.take() else {
            return;
        };
        let index = self.tabs.by_page(page);
        if !paths.is_empty()
            && let Some(tab) = index.and_then(|index| self.tabs.get_mut(index))
            && let Some(loaded) = &mut tab.loaded
        {
            loaded.give_files(paths);
        }
    }

    pub fn resend_panel(&self, panel: &mut Panel) {
        let text = strings();
        self.form_panel(text.resend, text.resend_detail, text.send_again, panel);
    }

    pub fn insecure_panel(&self, panel: &mut Panel) {
        let text = strings();
        let detail = text.insecure_form_detail;
        self.form_panel(text.insecure_form, detail, text.send_anyway, panel);
    }

    fn form_panel(
        &self,
        title: &'static str,
        detail: &str,
        confirm: &'static str,
        panel: &mut Panel,
    ) {
        let width = 440.0_f32.min(self.size.0 - 16.0);
        let lines = wrap(&self.fonts, font(13.0, false), detail, width - 56.0);
        let height = 126.0 + 20.0 * lines.len() as f32;
        let inside = self.dialog_box(width, height, panel);
        let area = rect(inside.x, inside.y, inside.width, 28.0);
        panel.text(area, title, Type::Title);
        let mut y = inside.y + 38.0;
        for line in lines {
            panel.dim(rect(inside.x, y, inside.width, 20.0), line);
            y += 20.0;
        }
        self.dialog_buttons(inside, confirm, panel);
    }
}
