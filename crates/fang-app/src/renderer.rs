//! The page process: waits for messages, keeps one page and paints it into shared memory.
//!
//! It has no rights, see `fang-sandbox`. A page that takes it over can send wrong messages,
//! so nothing here protects the person; the checks are in `page.rs`.

use crate::content::{Assembly, Content, Step};
use crate::find::{self, Match};
use crate::fonts::finder;
use crate::forms::Change;
use crate::select;
use crate::strings::strings;
use data_url::DataUrl;
use fang_css::Viewport;
use fang_image::Limits;
use fang_layout::Page;
use fang_net::Url;
use fang_sandbox::forms::{Input, Status};
use fang_sandbox::message::{
    Found, FromPage, Go, ICON_SIDE, Icon, Look, MAX_TITLE, MAX_URL, ToPage, VERSION, Wanted,
};
use fang_sandbox::{Canvas, lock_down, pipes};
use fang_text::{Fonts, unpack};
use std::collections::HashMap;
use std::io::{self, BufReader, Read, Write};
use std::ops::Range;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Pictures and fonts that arrive within this time are shown together, because each new size can
/// move the whole page.
const GATHER: Duration = Duration::from_millis(200);

/// An icon is small, so a large picture in its place is not worth the time.
const ICON_LIMITS: Limits = Limits {
    max_width: 2048,
    max_height: 2048,
    max_pixels: 2048 * 2048,
    max_bytes: 16 << 20,
};

/// Runs as a page process. `read` and `write` are the arguments of `fang_sandbox::start`.
pub fn main(read: &str, write: &str, locked: bool) -> io::Result<()> {
    let (from, to) = pipes(read, write).ok_or(io::ErrorKind::InvalidInput)?;
    // Asks Windows for the language, which is not possible later.
    strings();
    if locked {
        lock_down()?;
    }
    run(from, to)
}

/// Serves until the browser process closes the pipe.
pub fn run(from: impl Read + Send + 'static, to: impl Write + 'static) -> io::Result<()> {
    let (send, messages) = mpsc::channel();
    let (send_font, fonts) = mpsc::channel();
    // Reads all the time, so the browser process never has to wait for a busy page.
    std::thread::spawn(move || {
        let mut from = BufReader::new(from);
        while let Ok(message) = ToPage::receive(&mut from) {
            let sent = match message {
                // The page is waiting for this one in the middle of its work.
                ToPage::Font(font) => send_font.send(font).is_ok(),
                message => send.send(message).is_ok(),
            };
            if !sent {
                return;
            }
        }
    });
    let to = Arc::new(Mutex::new(to));
    let mut page = Renderer {
        fonts: Fonts::asking(finder(to.clone(), fonts)),
        to,
        assembly: None,
        content: None,
        layout: None,
        viewport: Viewport {
            width: 1.0,
            height: 1.0,
        },
        reported: false,
        canvas: None,
        show: None,
        painted: None,
        look: None,
        find: None,
        asked: HashMap::new(),
        next_id: 0,
        files: Vec::new(),
        new_fonts: Vec::new(),
        gather: None,
    };
    page.tell(&FromPage::Hello { version: VERSION })?;
    let mut wake: Option<Instant> = None;
    loop {
        let first = match wake {
            Some(time) => messages.recv_timeout(time.saturating_duration_since(Instant::now())),
            None => messages.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match first {
            Ok(message) => page.take(message)?,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
        while let Ok(message) = messages.try_recv() {
            page.take(message)?;
        }
        wake = page.work()?;
    }
}

struct Renderer<W> {
    to: Arc<Mutex<W>>,
    fonts: Fonts,
    assembly: Option<Assembly>,
    content: Option<Box<Content>>,
    /// The layout. Only a visible page has one, to save memory.
    layout: Option<Page>,
    viewport: Viewport,
    /// The browser process knows that there is something to show.
    reported: bool,
    canvas: Option<Canvas>,
    /// The request to paint that has no answer yet.
    show: Option<(u32, Look)>,
    /// What the canvas shows. `None` if it is out of date.
    painted: Option<Look>,
    /// The last request to paint, which is what the person sees.
    look: Option<Look>,
    /// The text to mark, if any.
    find: Option<Find>,
    /// Files that were asked for, by number.
    asked: HashMap<u32, (Wanted, Url)>,
    next_id: u32,
    /// Pictures and fonts that are not on the page yet, and when they will be. Fonts without
    /// bytes failed.
    files: Vec<(Url, Vec<u8>)>,
    new_fonts: Vec<(Url, Option<Vec<u8>>)>,
    gather: Option<Instant>,
}

struct Find {
    number: u32,
    text: String,
    match_case: bool,
    go: Go,
    matches: Vec<Match>,
    /// The layout or the text is newer than the matches.
    old: bool,
}

fn viewport(look: &Look) -> Viewport {
    Viewport {
        width: look.width.max(1.0),
        height: look.height.max(1.0),
    }
}

impl<W: Write> Renderer<W> {
    fn tell(&mut self, message: &FromPage) -> io::Result<()> {
        message.send(&mut *self.to.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn take(&mut self, message: ToPage) -> io::Result<()> {
        match message {
            ToPage::Open { url, kind, look } => {
                let url = Url::parse(&url).map_err(io::Error::other)?;
                self.viewport = viewport(&look);
                match &mut self.assembly {
                    Some(assembly) => assembly.restart(url, kind),
                    None => self.assembly = Some(Assembly::new(url, kind)),
                }
            }
            ToPage::Body(bytes) => {
                if let Some(assembly) = &mut self.assembly {
                    assembly.add(&bytes);
                }
            }
            ToPage::End => {
                if let Some(assembly) = &mut self.assembly {
                    assembly.end();
                }
            }
            ToPage::Hiding(css) => {
                if let Some(assembly) = &mut self.assembly {
                    assembly.hide(css);
                }
            }
            ToPage::File { id, kind, body } => match self.asked.remove(&id) {
                Some((Wanted::Style, url)) => {
                    if let Some(assembly) = &mut self.assembly {
                        assembly.sheet(url, body.map(|bytes| (bytes, kind)));
                    }
                }
                Some((Wanted::Image, url)) => {
                    self.files.extend(body.map(|bytes| (url, bytes)));
                    self.gather();
                }
                Some((Wanted::Font, url)) => {
                    self.new_fonts.push((url, body.and_then(unpack)));
                    self.gather();
                }
                Some((Wanted::Icon, _)) => {
                    let icon = body.and_then(|bytes| icon(&bytes));
                    self.tell(&FromPage::Icon(icon))?;
                }
                None => {}
            },
            ToPage::Show {
                number,
                look,
                frame,
            } => {
                self.show = Some((number, look));
                if let Some(frame) = frame {
                    self.canvas = Some(Canvas::open(frame)?);
                    self.painted = None;
                }
            }
            ToPage::Find {
                number,
                text,
                match_case,
                go,
            } => {
                self.painted = None;
                self.find = Some(Find {
                    number,
                    text,
                    match_case,
                    go,
                    matches: Vec::new(),
                    old: true,
                });
            }
            // Goes to the finder of the fonts instead.
            ToPage::Font(_) => {}
            ToPage::Input(input) => self.input(input)?,
            ToPage::Rest => {
                self.find = None;
                self.canvas = None;
                self.layout = None;
                self.painted = None;
                self.fonts.rest();
                if let Some(content) = &mut self.content {
                    content.rest();
                }
            }
        }
        Ok(())
    }

    fn input(&mut self, input: Input) -> io::Result<()> {
        let Some(look) = self.look else { return Ok(()) };
        self.lay_out()?;
        if let (Some(content), Some(layout)) = (&mut self.content, &self.layout)
            && let Some(used) = content.input(layout, &self.fonts, look, input)
        {
            self.changed(used.change);
            for message in &used.out {
                self.tell(message)?;
            }
        }
        Ok(())
    }

    fn changed(&mut self, change: Change) {
        if change.layout {
            self.layout = None;
        }
        if change.paint {
            self.painted = None;
        }
    }

    /// Pictures and fonts on their way.
    fn loading(&self) -> usize {
        let on_page = |(kind, _): &&(Wanted, Url)| matches!(kind, Wanted::Image | Wanted::Font);
        self.asked.values().filter(on_page).count()
    }

    fn gather(&mut self) {
        let now = Instant::now();
        if self.loading() == 0 {
            self.gather = Some(now);
        } else {
            self.gather.get_or_insert(now + GATHER);
        }
    }

    /// Does everything that is due, and returns when there is more to do.
    fn work(&mut self) -> io::Result<Option<Instant>> {
        let mut wake = self.assemble()?;
        if let Some(time) = self.gather {
            if time <= Instant::now() {
                self.gather = None;
                if let Some(content) = &mut self.content {
                    content.pictures.add(self.files.drain(..));
                    for (url, font) in self.new_fonts.drain(..) {
                        content.web_fonts.add(url.as_str(), font);
                    }
                }
                self.layout = None;
                self.painted = None;
                if self.reported {
                    self.tell(&FromPage::Changed)?;
                }
            } else {
                wake = Some(wake.map_or(time, |wake| wake.min(time)));
            }
        }
        if self.reported {
            // The answer comes before the pixels, so the window can scroll to the match.
            self.search()?;
            if let Some((number, look)) = self.show.take() {
                self.show(number, look)?;
            }
        }
        Ok(wake)
    }

    fn assemble(&mut self) -> io::Result<Option<Instant>> {
        loop {
            let Some(assembly) = &mut self.assembly else {
                return Ok(None);
            };
            match assembly.next() {
                Step::Load(urls) => {
                    for url in urls {
                        self.ask(Wanted::Style, url)?;
                    }
                }
                Step::Ask(message) => self.tell(&message)?,
                Step::Show(new) => self.replace(new)?,
                Step::Wait(time) => return Ok(time),
            }
        }
    }

    fn replace(&mut self, mut new: Box<Content>) -> io::Result<()> {
        if let Some(old) = self.content.take() {
            new.replace(*old);
        }
        let layout = new.layout(&self.fonts, self.viewport);
        // The page before stays until there is something to see.
        if self.reported || new.complete || !layout.items.is_empty() {
            self.reported = true;
            let end = new.title.floor_char_boundary(MAX_TITLE);
            self.tell(&FromPage::Loaded {
                title: new.title[..end].to_owned(),
                complete: new.complete,
                height: finite(layout.height),
            })?;
        }
        let icon = new.icon.take();
        if new.complete {
            self.assembly = None;
        } else if let Some(assembly) = &mut self.assembly {
            assembly.shown();
        }
        self.content = Some(new);
        self.layout = Some(layout);
        self.painted = None;
        self.find.iter_mut().for_each(|find| find.old = true);
        match icon {
            Some(url) if url.scheme() == "data" => {
                let file = DataUrl::process(url.as_str()).ok();
                let bytes = file.and_then(|file| Some(file.decode_to_vec().ok()?.0));
                let icon = bytes.and_then(|bytes| self::icon(&bytes));
                self.tell(&FromPage::Icon(icon))?;
            }
            Some(url) => self.ask(Wanted::Icon, url)?,
            None => {}
        }
        self.ask_fonts()
    }

    /// Asks for the fonts that the last layout missed. The text is already there in others.
    fn ask_fonts(&mut self) -> io::Result<()> {
        let missing = self.content.as_mut().map(|new| &mut new.missing_fonts);
        for url in missing.map(std::mem::take).unwrap_or_default() {
            self.ask(Wanted::Font, url)?;
        }
        Ok(())
    }

    fn ask(&mut self, kind: Wanted, url: Url) -> io::Result<()> {
        if url.as_str().len() > MAX_URL {
            // Answered here, because the browser process would take it for an attack.
            if let (Wanted::Style, Some(assembly)) = (kind, &mut self.assembly) {
                assembly.sheet(url, None);
            }
            return Ok(());
        }
        let id = self.next_id;
        self.next_id += 1;
        self.tell(&FromPage::Ask {
            id,
            kind,
            url: url.as_str().to_owned(),
        })?;
        self.asked.insert(id, (kind, url));
        Ok(())
    }

    fn lay_out(&mut self) -> io::Result<()> {
        if self.layout.is_none()
            && let Some(content) = &mut self.content
        {
            self.layout = Some(content.layout(&self.fonts, self.viewport));
            self.find.iter_mut().for_each(|find| find.old = true);
        }
        self.ask_fonts()
    }

    /// Looks for the text to mark, if the page or the text changed.
    fn search(&mut self) -> io::Result<()> {
        // A page in the background does not need its layout.
        if self.find.is_none() {
            return Ok(());
        }
        self.lay_out()?;
        let (Some(find), Some(layout), Some(content)) =
            (&mut self.find, &self.layout, &self.content)
        else {
            return Ok(());
        };
        if !std::mem::take(&mut find.old) {
            return Ok(());
        }
        let fonts = &self.fonts.with(&content.web_fonts);
        find.matches = find::search(layout, fonts, &find.text, find.match_case);
        let place = |found: &Match| find::place(layout, fonts, *found);
        let at = match find.go {
            Go::From(height) => {
                let below = |found| place(found).is_some_and(|area| area.y >= height);
                find.matches.iter().position(below).unwrap_or(0)
            }
            // After a change there may be fewer.
            Go::To(at) => (at as usize).min(find.matches.len().saturating_sub(1)),
        };
        find.go = Go::To(at as u32);
        let found = Found {
            count: find.matches.len() as u32,
            at: at as u32,
            place: (find.matches.get(at).and_then(place))
                .map(|area| (finite(area.y), finite(area.height))),
        };
        let number = find.number;
        self.tell(&FromPage::Found { number, found })
    }

    fn show(&mut self, number: u32, look: Look) -> io::Result<()> {
        if viewport(&look) != self.viewport {
            self.viewport = viewport(&look);
            self.layout = None;
            self.painted = None;
        }
        self.look = Some(look);
        self.lay_out()?;
        // What is under the mouse can change the styles.
        if let (Some(content), Some(layout)) = (&mut self.content, &self.layout) {
            let focused = content.autofocus(layout, &self.fonts, look);
            let hovered = content.hover(layout, &self.fonts, look);
            for used in focused.into_iter().chain(hovered) {
                self.changed(used.change);
            }
        }
        self.lay_out()?;
        self.search()?;
        let (Some(content), Some(layout)) = (&mut self.content, &self.layout) else {
            return Ok(());
        };
        let end = (layout.height - look.height).max(0.0);
        let scroll = look.scroll.clamp(0.0, end);
        let first = fang_paint::first_row(scroll, look.scale);
        let place = Look {
            pointer: None,
            scroll: first,
            ..look
        };
        let new = self.painted != Some(place);
        if new && let Some(canvas) = &mut self.canvas {
            let (width, height) = (canvas.width as usize, canvas.height as usize);
            let pixels = canvas.pixels();
            let old = self.painted.filter(|old| {
                let same = Look {
                    scroll: first,
                    ..*old
                };
                same == place && !content.has_popup() && !layout.has_fixed_pictures()
            });
            // Only the rows that come into view are painted.
            let rows = match old {
                Some(old) => move_rows(pixels, width, height, (first - old.scroll) as i64),
                None => 0..height,
            };
            let (fonts, scale) = (&self.fonts.with(&content.web_fonts), look.scale);
            let scroll = (first + rows.start as f32) / scale;
            let mut canvas = fang_paint::Canvas {
                pixels: &mut pixels[rows.start * width..rows.end * width],
                width,
                height: rows.len(),
            };
            content.paint(layout, fonts, scroll, scale, &mut canvas);
            if let Some(find) = &self.find
                && let Go::To(at) = find.go
            {
                let matches = (&find.matches[..], at as usize);
                find::draw(layout, fonts, matches, scroll, scale, &mut canvas);
            }
            let selection = content.selection();
            if !selection.is_empty() {
                select::draw(layout, fonts, selection.range(), scroll, scale, &mut canvas);
            }
            content.paint_above(layout, fonts, scroll, scale, &mut canvas);
            let pictures = &content.pictures;
            pictures.release_hidden(first, height as f32, old.is_some());
            self.painted = Some(place);
        }
        let known = content.status(layout, &self.fonts, look);
        let (link, status) = known.unwrap_or((None, Status::default()));
        let link = link.filter(|(url, _)| url.as_str().len() <= MAX_URL);
        let (link, save) = link.map_or((None, None), |(url, save)| (Some(url.into()), save));
        let height = finite(layout.height);
        for url in content.pictures.wanted(layout, scroll, look.height) {
            self.ask(Wanted::Image, url)?;
        }
        let waiting = self.loading() + usize::from(self.gather.is_some());
        self.tell(&FromPage::Shown {
            number,
            painted: new,
            height,
            waiting: waiting as u32,
            link,
            save,
            status,
        })
    }
}

/// Moves the picture up by `by` rows, or down if that is negative. Returns the rows that have
/// to be painted.
fn move_rows(pixels: &mut [u32], width: usize, height: usize, by: i64) -> Range<usize> {
    let distance = by.unsigned_abs() as usize;
    if distance >= height {
        return 0..height;
    }
    let (kept, all) = ((height - distance) * width, height * width);
    if by >= 0 {
        pixels.copy_within(distance * width..all, 0);
        height - distance..height
    } else {
        pixels.copy_within(..kept, distance * width);
        0..distance
    }
}

/// The picture of a site in the size that the browser process wants.
fn icon(bytes: &[u8]) -> Option<Icon> {
    let image = fang_image::decode(bytes, Some((ICON_SIDE, ICON_SIDE)), &ICON_LIMITS).ok()?;
    Some(Icon {
        width: image.width,
        height: image.height,
        pixels: image.pixels,
    })
}

/// Strange styles can lead to heights that the protocol does not allow.
fn finite(height: f32) -> f32 {
    if height.is_nan() {
        0.0
    } else {
        height.clamp(0.0, 1e9)
    }
}

#[cfg(test)]
mod tests {
    use super::move_rows;

    #[test]
    fn moves_rows() {
        let moved = |by| {
            let mut pixels = [1, 1, 2, 2, 3, 3];
            (move_rows(&mut pixels, 2, 3, by), pixels)
        };
        assert_eq!(moved(1), (2..3, [2, 2, 3, 3, 3, 3]));
        assert_eq!(moved(-2), (0..2, [1, 1, 2, 2, 1, 1]));
        assert_eq!(moved(0), (3..3, [1, 1, 2, 2, 3, 3]));
        for far in [3, -3, i64::MIN, i64::MAX] {
            assert_eq!(moved(far), (0..3, [1, 1, 2, 2, 3, 3]));
        }
    }
}
