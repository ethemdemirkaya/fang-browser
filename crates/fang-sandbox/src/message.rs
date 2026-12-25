//! The messages between the browser process and a page process.
//!
//! Each one is a length (4 bytes), a tag (1 byte) and the values. Everything from the page
//! process is treated as hostile: it may have been taken over by the page.

use crate::forms::{Input, MAX_SUBMISSION, Pick, Private, Status, Submission};
use crate::target::{MAX_SAVE, Target, put, take};
use crate::web::{
    Ask, Change, MAX_AREA, MAX_ASK, News, Pairs, read_changes, read_pairs, write_changes,
    write_pairs,
};
use crate::wire::{Broken, Reader, Result, Writer};
use std::io::{self, Read, Write};

/// Changes with every change of the messages. The program file can be replaced by an update
/// while the browser is running, and then both sides would not understand each other.
pub const VERSION: u32 = 7;

/// Files are up to 32 MB, see `Kind::max_body` in fang-net.
const MAX_TO_PAGE: usize = 33 << 20;
/// A page only sends short messages, so it cannot fill the RAM of the browser process.
pub const MAX_FROM_PAGE: usize = 1 << 20;
pub const MAX_URL: usize = 64 << 10;
pub const MAX_TITLE: usize = 4 << 10;
const MAX_KIND: usize = 1 << 10;
/// The tags of the messages from a page that may be longer.
const SUBMIT: u8 = 7;
const COPY: u8 = 9;
const FETCH: u8 = 19;
const KEEP: u8 = 22;
/// Text that is copied at once. A whole book fits.
pub const MAX_COPY: usize = 16 << 20;
/// Text to find in the page.
pub const MAX_FIND: usize = 4 << 10;
/// Name of an installed font.
pub const MAX_FONT_NAME: usize = 256;
/// What a script can write into `document.cookie` at once, and lines for developers.
pub const MAX_COOKIE: usize = 8 << 10;
pub const MAX_LOG: usize = 8 << 10;
/// What a script can keep with a step of the history.
pub const MAX_STATE: usize = 512 << 10;
/// Larger windows than any screen are refused. This also limits the shared memory.
pub const MAX_SIDE: u32 = 16_384;

/// Width and height of the picture of a site, at most.
pub const ICON_SIDE: u32 = 32;

/// What part of the page to show, and how.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// The page area in CSS pixels.
    pub width: f32,
    pub height: f32,
    pub scroll: f32,
    /// Screen pixels per CSS pixel.
    pub scale: f32,
    /// The mouse in CSS pixels from the top left of the visible part.
    pub pointer: Option<(f32, f32)>,
}

/// Shared memory for the pixels. The handle already belongs to the page process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameHandle {
    pub handle: u64,
    pub width: u32,
    pub height: u32,
}

/// A file as shared memory. The handle already belongs to the page process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileHandle {
    pub handle: u64,
    pub length: u64,
}

/// An installed font.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FontHandle {
    pub file: FileHandle,
    /// Place in a file with several fonts.
    pub index: u32,
    /// The same for the same font.
    pub number: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wanted {
    Style,
    Image,
    /// The small picture of the site.
    Icon,
    Font,
    Script,
    /// A script of the newer kind. Another site has to allow it, and gets no cookies.
    Module,
}

/// The picture of a site as pixels: red, green, blue, alpha, premultiplied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Icon {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Which match to go to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Go {
    /// The first one from this height on, or else the first of all.
    From(f32),
    To(u32),
}

/// What was found in the page.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Found {
    pub count: u32,
    /// The current match. It is 0 if there are none.
    pub at: u32,
    /// Top and height of the current match in CSS pixels.
    pub place: Option<(f32, f32)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ToPage {
    /// The one document of this process begins to arrive. Comes again if the download has to
    /// start again; then all of the body so far is wrong.
    Open {
        url: String,
        /// The `Content-Type`.
        kind: String,
        look: Look,
        /// The page with the link that led here, for scripts. Empty if there was none.
        from: String,
        /// Scripts may run.
        scripts: bool,
        /// Somebody reads [`FromPage::Log`].
        log: bool,
        /// How many steps the history of the tab has, and what a script kept with this one.
        steps: u32,
        state: Option<String>,
    },
    /// The next piece of the document.
    Body(Vec<u8>),
    /// No more pieces come, because that was all or because the connection broke.
    End,
    /// The answer to [`FromPage::Ask`]. No body: the file is not available, for any reason.
    File {
        id: u32,
        kind: String,
        body: Option<Vec<u8>>,
    },
    /// The answer to [`FromPage::Names`]: a style sheet that hides empty ad places.
    Hiding(String),
    /// Paint. Answered with [`FromPage::Shown`] and the same number.
    Show {
        number: u32,
        look: Look,
        /// Paint here from now on. The old memory is not used any more.
        frame: Option<FrameHandle>,
    },
    /// The tab went to the background: free what can be made again, and find nothing any more.
    Rest,
    /// Mark this text from now on. Answered with [`FromPage::Found`] and the same number, and
    /// again whenever the page changes. Without text, nothing is marked.
    Find {
        number: u32,
        text: String,
        match_case: bool,
        go: Go,
    },
    /// The answer to [`FromPage::Font`]. `None` if there is no such font.
    Font(Option<FontHandle>),
    /// The answer to [`FromPage::Cookies`].
    Cookies(String),
    /// The person does something with the page.
    Input(Input),
    /// The next part of the answer to [`FromPage::Fetch`] with this number.
    News(u32, News),
    /// The answer to [`FromPage::Area`]. `None`: this page may keep nothing.
    Area(Option<Pairs>),
    /// Another page of the same origin changed `localStorage`. The address is that of the page.
    Kept(Vec<Change>, String),
    /// The person or a script went to another step of the history that has the same page.
    Travel { url: String, state: Option<String> },
}

#[derive(Clone, Debug, PartialEq)]
pub enum FromPage {
    /// The restrictions are active. Nothing is sent to a page process before this.
    Hello {
        version: u32,
    },
    /// Asks for a file. The browser process decides whether the page gets it.
    Ask {
        id: u32,
        kind: Wanted,
        url: String,
    },
    /// Names in the document that ad blocking rules can refer to.
    Names {
        classes: Vec<String>,
        ids: Vec<String>,
    },
    /// The document, or the part of it that has arrived, can be shown.
    Loaded {
        title: String,
        complete: bool,
        /// Height of the whole page in CSS pixels.
        height: f32,
    },
    /// New pictures changed the page. It should be shown again.
    Changed,
    Shown {
        number: u32,
        /// The pixels are new.
        painted: bool,
        height: f32,
        /// Files that were asked for and are not used yet.
        waiting: u32,
        /// The address of the link under the pointer.
        link: Option<String>,
        /// The link is meant for saving, with this name if there is one.
        save: Option<String>,
        status: Status,
    },
    Found {
        number: u32,
        found: Found,
    },
    /// The picture of the site, or `None` if it has none that can be shown. Comes once, after
    /// the whole document.
    Icon(Option<Icon>),
    /// Asks for an installed font. The page waits for the answer, so there is only one
    /// question at a time.
    Font {
        /// In lower case. Never a file.
        name: String,
        /// Weight and italic if it is the name of a family, and not of a single font.
        style: Option<(u16, bool)>,
    },
    /// A form should be sent, or a link opened. The browser process decides about it.
    Submit(Submission),
    Pick(Pick),
    /// Text for the clipboard. Only an answer to the keys for that is accepted.
    Copy(Private),
    /// This part of the page, with its top and height, should be visible.
    Reveal {
        y: f32,
        height: f32,
    },
    /// The answer to [`Input::Menu`] with the same number.
    Target {
        number: u32,
        target: Target,
    },
    /// Asks for the cookies that scripts of the page may see. The browser process knows which
    /// page this is. The page waits for the answer.
    Cookies,
    /// A script wrote this into `document.cookie`.
    SetCookie(String),
    /// A script wants to go to another address. The browser process decides about it.
    Navigate {
        url: String,
        /// This page does not stay in the history.
        replace: bool,
        new_tab: bool,
    },
    /// A script scrolls the page to this height.
    Scroll(f32),
    /// A line for developers.
    Log(String),
    /// A script asks for something. Answered with [`ToPage::News`] and the same number.
    Fetch(u32, Ask),
    /// Asks for a part of a file that the person chose on this page. Answered with
    /// [`ToPage::News`] too.
    Read {
        id: u32,
        file: u32,
        start: u64,
        length: u64,
    },
    /// The answer to this number is not wanted any more.
    Abort(u32),
    /// Asks for everything that the origin keeps, for this tab or for always. The page waits
    /// for the answer.
    Area {
        always: bool,
    },
    /// Changes what the origin keeps.
    Keep {
        always: bool,
        changes: Vec<Change>,
    },
    /// The page has another address now, without having been loaded again. It must be of the
    /// same origin.
    Step {
        url: String,
        state: Option<String>,
        /// It takes the place of the current step.
        replace: bool,
    },
    /// A script wants to go so many steps back or forward.
    Go(i32),
}

impl Look {
    fn write(&self, out: &mut Writer) {
        for value in [self.width, self.height, self.scroll, self.scale] {
            out.f32(value);
        }
        out.u8(self.pointer.is_some().into());
        if let Some((x, y)) = self.pointer {
            out.f32(x);
            out.f32(y);
        }
    }

    fn read(from: &mut Reader) -> Result<Self> {
        Ok(Self {
            width: from.f32()?,
            height: from.f32()?,
            scroll: from.f32()?,
            scale: from.f32()?,
            pointer: if from.bool()? {
                Some((from.f32()?, from.f32()?))
            } else {
                None
            },
        })
    }
}

fn send(to: &mut impl Write, head: Writer, body: &[u8]) -> io::Result<()> {
    let length =
        u32::try_from(head.0.len() + body.len()).map_err(|_| io::Error::other(Broken::TooLarge))?;
    let mut start = length.to_le_bytes().to_vec();
    start.extend(head.0);
    to.write_all(&start)?;
    // Separate, because copying a large file would need its size in RAM once more.
    to.write_all(body)
}

/// Reads one message, whose length may depend on its tag. The memory grows with the bytes that
/// really arrive.
fn receive(from: &mut impl Read, max: impl Fn(u8) -> usize) -> io::Result<Vec<u8>> {
    let mut length = [0; 4];
    from.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    let mut bytes = vec![0];
    from.read_exact(&mut bytes)?;
    if length == 0 || length > max(bytes[0]) {
        return Err(io::Error::other(Broken::TooLarge));
    }
    from.take(length as u64 - 1).read_to_end(&mut bytes)?;
    if bytes.len() < length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(bytes)
}

impl ToPage {
    pub fn send(&self, to: &mut impl Write) -> io::Result<()> {
        let mut out = Writer::default();
        let mut rest: &[u8] = &[];
        match self {
            Self::Open {
                url,
                kind,
                look,
                from,
                scripts,
                log,
                steps,
                state,
            } => {
                out.u8(0);
                out.text(url);
                out.text(kind);
                look.write(&mut out);
                out.text(from);
                out.u8((*scripts).into());
                out.u8((*log).into());
                out.u32(*steps);
                write_state(&mut out, state.as_deref());
            }
            Self::Body(bytes) => {
                out.u8(5);
                rest = bytes;
            }
            Self::End => out.u8(6),
            Self::File { id, kind, body } => {
                out.u8(1);
                out.u32(*id);
                out.text(kind);
                out.u8(body.is_some().into());
                rest = body.as_deref().unwrap_or(&[]);
            }
            Self::Hiding(css) => {
                out.u8(2);
                rest = css.as_bytes();
            }
            Self::Show {
                number,
                look,
                frame,
            } => {
                out.u8(3);
                out.u32(*number);
                look.write(&mut out);
                out.u8(frame.is_some().into());
                if let Some(frame) = frame {
                    out.u64(frame.handle);
                    out.u32(frame.width);
                    out.u32(frame.height);
                }
            }
            Self::Rest => out.u8(4),
            Self::Find {
                number,
                text,
                match_case,
                go,
            } => {
                out.u8(7);
                out.u32(*number);
                out.text(text);
                out.u8((*match_case).into());
                match go {
                    Go::From(height) => {
                        out.u8(0);
                        out.f32(*height);
                    }
                    Go::To(at) => {
                        out.u8(1);
                        out.u32(*at);
                    }
                }
            }
            Self::Font(font) => {
                out.u8(8);
                out.u8(font.is_some().into());
                if let Some(font) = font {
                    out.u64(font.file.handle);
                    out.u64(font.file.length);
                    out.u32(font.index);
                    out.u32(font.number);
                }
            }
            Self::Cookies(text) => {
                out.u8(10);
                rest = text.as_bytes();
            }
            Self::Input(input) => {
                out.u8(9);
                input.write(&mut out);
            }
            Self::News(id, news) => {
                out.u8(11);
                out.u32(*id);
                rest = news.write(&mut out);
            }
            Self::Area(pairs) => {
                out.u8(12);
                out.u8(pairs.is_some().into());
                if let Some(pairs) = pairs {
                    write_pairs(&mut out, pairs);
                }
            }
            Self::Kept(changes, url) => {
                out.u8(13);
                write_changes(&mut out, changes);
                out.text(url);
            }
            Self::Travel { url, state } => {
                out.u8(14);
                out.text(url);
                write_state(&mut out, state.as_deref());
            }
        }
        send(to, out, rest)
    }

    pub fn receive(from: &mut impl Read) -> io::Result<Self> {
        Self::parse(&receive(from, |_| MAX_TO_PAGE)?).map_err(io::Error::other)
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut from = Reader(bytes);
        let message = match from.u8()? {
            0 => Self::Open {
                url: from.text(MAX_URL)?,
                kind: from.text(MAX_KIND)?,
                look: Look::read(&mut from)?,
                from: from.text(MAX_URL)?,
                scripts: from.bool()?,
                log: from.bool()?,
                steps: from.u32()?,
                state: read_state(&mut from)?,
            },
            1 => Self::File {
                id: from.u32()?,
                kind: from.text(MAX_KIND)?,
                body: from.bool()?.then(|| std::mem::take(&mut from.0).to_vec()),
            },
            2 => {
                let css = std::mem::take(&mut from.0).to_vec();
                Self::Hiding(String::from_utf8(css).map_err(|_| Broken::Value)?)
            }
            3 => Self::Show {
                number: from.u32()?,
                look: Look::read(&mut from)?,
                frame: if from.bool()? {
                    Some(FrameHandle {
                        handle: from.u64()?,
                        width: from.u32()?,
                        height: from.u32()?,
                    })
                } else {
                    None
                },
            },
            4 => Self::Rest,
            5 => Self::Body(std::mem::take(&mut from.0).to_vec()),
            6 => Self::End,
            7 => Self::Find {
                number: from.u32()?,
                text: from.text(MAX_FIND)?,
                match_case: from.bool()?,
                go: match from.u8()? {
                    0 => Go::From(from.f32()?),
                    1 => Go::To(from.u32()?),
                    _ => return Err(Broken::Value),
                },
            },
            8 => Self::Font(if from.bool()? {
                Some(FontHandle {
                    file: FileHandle {
                        handle: from.u64()?,
                        length: from.u64()?,
                    },
                    index: from.u32()?,
                    number: from.u32()?,
                })
            } else {
                None
            }),
            9 => Self::Input(Input::read(&mut from)?),
            10 => {
                let text = std::mem::take(&mut from.0).to_vec();
                Self::Cookies(String::from_utf8(text).map_err(|_| Broken::Value)?)
            }
            11 => Self::News(from.u32()?, News::read(&mut from)?),
            12 => Self::Area(match from.bool()? {
                true => Some(read_pairs(&mut from)?),
                false => None,
            }),
            13 => Self::Kept(read_changes(&mut from)?, from.text(MAX_URL)?),
            14 => Self::Travel {
                url: from.text(MAX_URL)?,
                state: read_state(&mut from)?,
            },
            _ => return Err(Broken::Value),
        };
        from.end()?;
        Ok(message)
    }
}

fn write_state(out: &mut Writer, state: Option<&str>) {
    out.u8(state.is_some().into());
    if let Some(state) = state {
        out.text(state);
    }
}

fn read_state(from: &mut Reader) -> Result<Option<String>> {
    from.bool()?.then(|| from.text(MAX_STATE)).transpose()
}

/// As many names as fit into the message. The rest only means that some empty ad places stay.
fn write_names(out: &mut Writer, names: &[String], end: usize) {
    let at = out.0.len();
    out.u32(0);
    let mut count = 0u32;
    for name in names {
        if out.0.len() + 4 + name.len() > end {
            break;
        }
        out.text(name);
        count += 1;
    }
    out.0[at..at + 4].copy_from_slice(&count.to_le_bytes());
}

fn read_names(from: &mut Reader) -> Result<Vec<String>> {
    // The count is not used to reserve memory, because it can be a lie.
    (0..from.u32()?).map(|_| from.text(MAX_FROM_PAGE)).collect()
}

fn read_found(from: &mut Reader) -> Result<Found> {
    let found = Found {
        count: from.u32()?,
        at: from.u32()?,
        place: if from.bool()? {
            Some((read_height(from)?, read_height(from)?))
        } else {
            None
        },
    };
    if found.at < found.count.max(1) {
        Ok(found)
    } else {
        Err(Broken::Value)
    }
}

fn read_icon(from: &mut Reader) -> Result<Icon> {
    let (width, height) = (from.u32()?, from.u32()?);
    let sides = 1..=ICON_SIDE;
    if !sides.contains(&width) || !sides.contains(&height) {
        return Err(Broken::TooLarge);
    }
    let pixels = from.bytes((width * height * 4) as usize)?.to_vec();
    Ok(Icon {
        width,
        height,
        pixels,
    })
}

fn read_height(from: &mut Reader) -> Result<f32> {
    let height = from.f32()?;
    if height >= 0.0 {
        Ok(height)
    } else {
        Err(Broken::Value)
    }
}

impl FromPage {
    pub fn send(&self, to: &mut impl Write) -> io::Result<()> {
        let mut out = Writer::default();
        match self {
            Self::Hello { version } => {
                out.u8(0);
                out.u32(*version);
            }
            Self::Ask { id, kind, url } => {
                out.u8(1);
                out.u32(*id);
                out.u8(match kind {
                    Wanted::Style => 0,
                    Wanted::Image => 1,
                    Wanted::Icon => 2,
                    Wanted::Font => 3,
                    Wanted::Script => 4,
                    Wanted::Module => 5,
                });
                out.text(url);
            }
            Self::Names { classes, ids } => {
                out.u8(2);
                write_names(&mut out, classes, MAX_FROM_PAGE / 2);
                write_names(&mut out, ids, MAX_FROM_PAGE);
            }
            Self::Loaded {
                title,
                complete,
                height,
            } => {
                out.u8(3);
                out.text(title);
                out.u8((*complete).into());
                out.f32(*height);
            }
            Self::Changed => out.u8(4),
            Self::Shown {
                number,
                painted,
                height,
                waiting,
                link,
                save,
                status,
            } => {
                out.u8(5);
                out.u32(*number);
                out.u8((*painted).into());
                out.f32(*height);
                out.u32(*waiting);
                out.u8(link.is_some().into());
                if let Some(link) = link {
                    out.text(link);
                }
                put(&mut out, save.as_deref(), MAX_SAVE);
                status.write(&mut out);
            }
            Self::Found { number, found } => {
                out.u8(6);
                out.u32(*number);
                out.u32(found.count);
                out.u32(found.at);
                out.u8(found.place.is_some().into());
                if let Some((y, height)) = found.place {
                    out.f32(y);
                    out.f32(height);
                }
            }
            Self::Icon(icon) => {
                out.u8(11);
                out.u8(icon.is_some().into());
                if let Some(icon) = icon {
                    out.u32(icon.width);
                    out.u32(icon.height);
                    out.0.extend(&icon.pixels);
                }
            }
            Self::Font { name, style } => {
                out.u8(12);
                out.text(name);
                out.u8(style.is_some().into());
                if let Some((weight, italic)) = style {
                    out.u32((*weight).into());
                    out.u8((*italic).into());
                }
            }
            Self::Submit(submission) => {
                out.u8(SUBMIT);
                submission.write(&mut out);
            }
            Self::Pick(pick) => {
                out.u8(8);
                pick.write(&mut out);
            }
            Self::Copy(text) => {
                out.u8(COPY);
                out.text(&text.0);
            }
            Self::Reveal { y, height } => {
                out.u8(10);
                out.f32(*y);
                out.f32(*height);
            }
            Self::Target { number, target } => {
                out.u8(13);
                out.u32(*number);
                target.write(&mut out);
            }
            Self::Cookies => out.u8(14),
            Self::SetCookie(text) => {
                out.u8(15);
                out.text(text);
            }
            Self::Navigate {
                url,
                replace,
                new_tab,
            } => {
                out.u8(16);
                out.text(url);
                out.u8((*replace).into());
                out.u8((*new_tab).into());
            }
            Self::Scroll(y) => {
                out.u8(17);
                out.f32(*y);
            }
            Self::Log(text) => {
                out.u8(18);
                out.text(text);
            }
            Self::Fetch(id, ask) => {
                out.u8(FETCH);
                out.u32(*id);
                ask.write(&mut out);
            }
            Self::Abort(id) => {
                out.u8(20);
                out.u32(*id);
            }
            Self::Area { always } => {
                out.u8(21);
                out.u8((*always).into());
            }
            Self::Keep { always, changes } => {
                out.u8(KEEP);
                out.u8((*always).into());
                write_changes(&mut out, changes);
            }
            Self::Step {
                url,
                state,
                replace,
            } => {
                out.u8(23);
                out.text(url);
                write_state(&mut out, state.as_deref());
                out.u8((*replace).into());
            }
            Self::Go(by) => {
                out.u8(24);
                out.u32(by.cast_unsigned());
            }
            Self::Read {
                id,
                file,
                start,
                length,
            } => {
                out.u8(25);
                out.u32(*id);
                out.u32(*file);
                out.u64(*start);
                out.u64(*length);
            }
        }
        send(to, out, &[])
    }

    pub fn receive(from: &mut impl Read) -> io::Result<Self> {
        let max = |tag| match tag {
            SUBMIT => MAX_SUBMISSION,
            COPY => MAX_COPY + 5,
            FETCH => MAX_ASK,
            KEEP => 2 * MAX_AREA,
            _ => MAX_FROM_PAGE,
        };
        Self::parse(&receive(from, max)?).map_err(io::Error::other)
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut from = Reader(bytes);
        let message = match from.u8()? {
            0 => Self::Hello {
                version: from.u32()?,
            },
            1 => Self::Ask {
                id: from.u32()?,
                kind: match from.u8()? {
                    0 => Wanted::Style,
                    1 => Wanted::Image,
                    2 => Wanted::Icon,
                    3 => Wanted::Font,
                    4 => Wanted::Script,
                    5 => Wanted::Module,
                    _ => return Err(Broken::Value),
                },
                url: from.text(MAX_URL)?,
            },
            2 => Self::Names {
                classes: read_names(&mut from)?,
                ids: read_names(&mut from)?,
            },
            3 => Self::Loaded {
                title: from.text(MAX_TITLE)?,
                complete: from.bool()?,
                height: read_height(&mut from)?,
            },
            4 => Self::Changed,
            5 => Self::Shown {
                number: from.u32()?,
                painted: from.bool()?,
                height: read_height(&mut from)?,
                waiting: from.u32()?,
                link: if from.bool()? {
                    Some(from.text(MAX_URL)?)
                } else {
                    None
                },
                save: take(&mut from, MAX_SAVE)?,
                status: Status::read(&mut from)?,
            },
            6 => Self::Found {
                number: from.u32()?,
                found: read_found(&mut from)?,
            },
            SUBMIT => Self::Submit(Submission::read(&mut from)?),
            8 => Self::Pick(Pick::read(&mut from)?),
            9 => Self::Copy(Private(from.text(MAX_COPY)?)),
            10 => Self::Reveal {
                y: read_height(&mut from)?,
                height: read_height(&mut from)?,
            },
            13 => Self::Target {
                number: from.u32()?,
                target: Target::read(&mut from)?,
            },
            11 => Self::Icon(if from.bool()? {
                Some(read_icon(&mut from)?)
            } else {
                None
            }),
            12 => Self::Font {
                name: from.text(MAX_FONT_NAME)?,
                style: if from.bool()? {
                    let weight = from.u32()?;
                    let weight = u16::try_from(weight).map_err(|_| Broken::Value)?;
                    if !(1..=1000).contains(&weight) {
                        return Err(Broken::Value);
                    }
                    Some((weight, from.bool()?))
                } else {
                    None
                },
            },
            14 => Self::Cookies,
            15 => Self::SetCookie(from.text(MAX_COOKIE)?),
            16 => Self::Navigate {
                url: from.text(MAX_URL)?,
                replace: from.bool()?,
                new_tab: from.bool()?,
            },
            17 => Self::Scroll(read_height(&mut from)?),
            18 => Self::Log(from.text(MAX_LOG)?),
            FETCH => Self::Fetch(from.u32()?, Ask::read(&mut from, MAX_URL)?),
            20 => Self::Abort(from.u32()?),
            21 => Self::Area {
                always: from.bool()?,
            },
            KEEP => Self::Keep {
                always: from.bool()?,
                changes: read_changes(&mut from)?,
            },
            23 => Self::Step {
                url: from.text(MAX_URL)?,
                state: read_state(&mut from)?,
                replace: from.bool()?,
            },
            24 => Self::Go(from.u32()?.cast_signed()),
            25 => Self::Read {
                id: from.u32()?,
                file: from.u32()?,
                start: from.u64()?,
                length: from.u64()?,
            },
            _ => return Err(Broken::Value),
        };
        from.end()?;
        Ok(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forms::{Key, Wants};
    use crate::target::Field;
    use crate::web::{Credentials, Freshness, Head, Mode, Part, Redirects, Shape};
    use fang_forms::{Encoding, Entry, File, Value};

    const LOOK: Look = Look {
        width: 800.0,
        height: 600.5,
        scroll: 1e6,
        scale: 1.25,
        pointer: Some((3.0, -4.0)),
    };

    fn to_page() -> Vec<ToPage> {
        vec![
            ToPage::Open {
                url: "https://a.test/ı".into(),
                kind: "text/html".into(),
                look: LOOK,
                from: "https://b.test/".into(),
                scripts: true,
                log: false,
                steps: 3,
                state: Some("{ı}".into()),
            },
            ToPage::News(
                4,
                News::Head(Head {
                    status: 404,
                    url: "https://a.test/ı".into(),
                    headers: vec![("X-A".into(), "ü".into())],
                    shape: Shape::Shared,
                }),
            ),
            ToPage::News(4, News::Piece(b"\xff\0".into())),
            ToPage::News(4, News::End(Ok(()))),
            ToPage::News(5, News::End(Err("no".into()))),
            ToPage::Area(None),
            ToPage::Area(Some(vec![(b"a".into(), b"\xed\xa0\x80".into())])),
            ToPage::Kept(vec![Change::Clear], "https://a.test/".into()),
            ToPage::Travel {
                url: "https://a.test/x".into(),
                state: None,
            },
            ToPage::Cookies("a=ı; b=".into()),
            ToPage::Body(b"<p>\xff\0".into()),
            ToPage::End,
            ToPage::File {
                id: 7,
                kind: String::new(),
                body: Some(Vec::new()),
            },
            ToPage::File {
                id: u32::MAX,
                kind: "x".into(),
                body: None,
            },
            ToPage::Hiding(".ad{}".into()),
            ToPage::Show {
                number: 3,
                look: Look {
                    pointer: None,
                    ..LOOK
                },
                frame: Some(FrameHandle {
                    handle: 0x44,
                    width: 1,
                    height: 2,
                }),
            },
            ToPage::Rest,
            ToPage::Find {
                number: 4,
                text: "ışık".into(),
                match_case: true,
                go: Go::From(-1.5),
            },
            ToPage::Find {
                number: 5,
                text: String::new(),
                match_case: false,
                go: Go::To(7),
            },
            ToPage::Font(None),
            ToPage::Font(Some(FontHandle {
                file: FileHandle {
                    handle: 0x48,
                    length: 5 << 32,
                },
                index: 3,
                number: 9,
            })),
            ToPage::Input(Input::Press {
                x: 1.0,
                y: 2.5,
                clicks: 2,
                shift: true,
            }),
            ToPage::Input(Input::Drag { x: -5.0, y: 1.0 }),
            ToPage::Input(Input::Release {
                x: 0.0,
                y: 1.0,
                control: false,
            }),
            ToPage::Input(Input::Key {
                key: Key::Redo,
                shift: true,
                control: false,
            }),
            ToPage::Input(Input::Text(Private("ış".into()))),
            ToPage::Input(Input::Wheel {
                x: 0.0,
                y: 1.0,
                by: -100.0,
            }),
            ToPage::Input(Input::Menu {
                number: 6,
                x: 1.0,
                y: 2.0,
            }),
            ToPage::Input(Input::Active(true)),
            ToPage::Input(Input::Files(vec![File {
                number: 3,
                name: "ö.txt".into(),
                size: 1 << 40,
            }])),
        ]
    }

    fn from_page() -> Vec<FromPage> {
        vec![
            FromPage::Hello { version: VERSION },
            FromPage::Ask {
                id: 1,
                kind: Wanted::Image,
                url: "https://a.test/x.png".into(),
            },
            FromPage::Names {
                classes: vec!["a".into(), "şı".into()],
                ids: vec![],
            },
            FromPage::Loaded {
                title: "Işık".into(),
                complete: false,
                height: 0.0,
            },
            FromPage::Changed,
            FromPage::Shown {
                number: 9,
                painted: true,
                height: 1234.5,
                waiting: 2,
                link: Some("https://b.test/".into()),
                save: Some("ı.txt".into()),
                status: Status {
                    wants: Wants::Arrows,
                    open: true,
                    ..Status::default()
                },
            },
            FromPage::Submit(Submission {
                url: "https://a.test/ı".into(),
                post: true,
                encoding: Encoding::Multipart,
                entries: Some(vec![
                    Entry {
                        name: b"a\xff".into(),
                        value: Value::Text(b"\0\r\n".into()),
                    },
                    Entry {
                        name: Vec::new(),
                        value: Value::File(7),
                    },
                ]),
                new_tab: true,
                secret: false,
                save: None,
            }),
            FromPage::Pick(Pick {
                multiple: true,
                accept: "image/*,.pdf".into(),
            }),
            FromPage::Copy(Private("copied".into())),
            FromPage::Reveal {
                y: 10.0,
                height: 20.0,
            },
            FromPage::Target {
                number: 6,
                target: Target {
                    link: Some("https://a.test/b".into()),
                    save: None,
                    picture: Some("https://a.test/c.png".into()),
                    selected: Private("seçilen".into()),
                    field: Some(Field {
                        editable: true,
                        filled: false,
                        selected: true,
                        secret: false,
                    }),
                },
            },
            FromPage::Target {
                number: 7,
                target: Target::default(),
            },
            FromPage::Found {
                number: 4,
                found: Found {
                    count: 3,
                    at: 2,
                    place: Some((99.5, 20.0)),
                },
            },
            FromPage::Ask {
                id: 2,
                kind: Wanted::Icon,
                url: "https://a.test/favicon.ico".into(),
            },
            FromPage::Icon(None),
            FromPage::Icon(Some(Icon {
                width: 2,
                height: 1,
                pixels: vec![1, 2, 3, 4, 5, 6, 7, 8],
            })),
            FromPage::Ask {
                id: 3,
                kind: Wanted::Font,
                url: "https://a.test/x.woff2".into(),
            },
            FromPage::Font {
                name: "メイリオ".into(),
                style: Some((350, true)),
            },
            FromPage::Font {
                name: "arial bold".into(),
                style: None,
            },
            FromPage::Ask {
                id: 4,
                kind: Wanted::Module,
                url: "https://a.test/x.mjs".into(),
            },
            FromPage::Cookies,
            FromPage::SetCookie("a=ı; Path=/".into()),
            FromPage::Navigate {
                url: "https://b.test/".into(),
                replace: true,
                new_tab: false,
            },
            FromPage::Scroll(12.5),
            FromPage::Log("Uncaught ı".into()),
            FromPage::Fetch(
                8,
                Ask {
                    method: "PUT".into(),
                    url: "https://a.test/ı".into(),
                    headers: vec![("X-A".into(), "b".into())],
                    body: vec![
                        Part::Bytes(b"\0\xff".into()),
                        Part::File {
                            number: 2,
                            start: 5,
                            length: 1 << 40,
                        },
                    ],
                    mode: Mode::NoCors,
                    credentials: Credentials::Include,
                    redirects: Redirects::Manual,
                    freshness: Freshness::Nothing,
                },
            ),
            FromPage::Read {
                id: 9,
                file: 1,
                start: 7,
                length: 1 << 40,
            },
            FromPage::Abort(8),
            FromPage::Area { always: true },
            FromPage::Keep {
                always: false,
                changes: vec![
                    Change::Clear,
                    Change::Set(b"a".into(), b"b".into()),
                    Change::Remove(b"a".into()),
                ],
            },
            FromPage::Step {
                url: "https://a.test/y".into(),
                state: Some(String::new()),
                replace: true,
            },
            FromPage::Go(-2),
        ]
    }

    #[test]
    fn arrives_unchanged() {
        let mut bytes = Vec::new();
        to_page().iter().for_each(|m| m.send(&mut bytes).unwrap());
        let mut from = &bytes[..];
        for message in to_page() {
            assert_eq!(ToPage::receive(&mut from).unwrap(), message);
        }
        assert!(ToPage::receive(&mut from).is_err());

        let mut bytes = Vec::new();
        from_page().iter().for_each(|m| m.send(&mut bytes).unwrap());
        let mut from = &bytes[..];
        for message in from_page() {
            assert_eq!(FromPage::receive(&mut from).unwrap(), message);
        }
    }

    #[test]
    fn takes_only_small_icons_with_all_their_pixels() {
        let icon = |width: u32, height: u32, bytes: usize| {
            let mut out = Writer::default();
            out.u8(11);
            out.u8(1);
            out.u32(width);
            out.u32(height);
            out.0.resize(out.0.len() + bytes, 0);
            FromPage::parse(&out.0).err()
        };
        assert_eq!(icon(32, 32, 4096), None);
        assert_eq!(icon(32, 32, 4095), Some(Broken::Short));
        assert_eq!(icon(32, 32, 4097), Some(Broken::Long));
        assert_eq!(icon(33, 1, 132), Some(Broken::TooLarge));
        assert_eq!(icon(0, 1, 0), Some(Broken::TooLarge));
        // Would be 0 bytes if the product was cut to 32 bits.
        assert_eq!(icon(1 << 31, 2, 0), Some(Broken::TooLarge));
    }

    #[test]
    fn refuses_lies() {
        // A length over the limit is refused before anything is read or reserved.
        let mut from = &[0xff, 0xff, 0xff, 0xff, 0, 0][..];
        assert!(FromPage::receive(&mut from).is_err());
        assert_eq!(from.len(), 1);
        // Only forms and copied text may be longer than other messages.
        let long = |tag| [&[0, 0, 0x20, 0, tag][..], &vec![0; 0x20_0000 - 1]].concat();
        let kind = |tag| {
            let error = FromPage::receive(&mut &long(tag)[..]).unwrap_err();
            error.to_string()
        };
        assert_eq!(kind(4), Broken::TooLarge.to_string());
        assert_eq!(kind(7), Broken::Long.to_string());
        assert_eq!(kind(9), Broken::Long.to_string());
        assert!(FromPage::receive(&mut &[0, 0, 0, 0, 4][..]).is_err());
        // A length that is not there does not reserve memory.
        assert!(FromPage::receive(&mut &[0xff, 0xff, 0x0f, 0, 4][..]).is_err());

        let shown = |height: f32| {
            let mut out = Writer::default();
            out.u8(5);
            out.u32(1);
            out.u8(1);
            out.f32(height);
            out.u32(0);
            out.u8(0);
            out.u8(0);
            Status::default().write(&mut out);
            FromPage::parse(&out.0)
        };
        assert!(shown(5.0).is_ok());
        for height in [-1.0, f32::NAN, f32::INFINITY, 1e30] {
            assert_eq!(shown(height), Err(Broken::Value), "{height}");
        }
        for (count, at, fits) in [(0, 0, true), (2, 1, true), (0, 1, false), (2, 2, false)] {
            let mut out = Writer::default();
            out.u8(6);
            for value in [1, count, at] {
                out.u32(value);
            }
            out.u8(0);
            assert_eq!(FromPage::parse(&out.0).is_ok(), fits, "{at} of {count}");
        }
        let font = |length: usize, weight| {
            let mut bytes = Vec::new();
            let name = "x".repeat(length);
            let style = Some((weight, false));
            FromPage::Font { name, style }.send(&mut bytes).unwrap();
            FromPage::receive(&mut &bytes[..]).is_ok()
        };
        assert!(font(MAX_FONT_NAME, 1000) && font(0, 1));
        assert!(!font(MAX_FONT_NAME + 1, 400) && !font(1, 0) && !font(1, 1001));
        // Four billion names in a few bytes.
        assert_eq!(
            FromPage::parse(&[2, 0xff, 0xff, 0xff, 0xff]),
            Err(Broken::Short)
        );
        assert_eq!(FromPage::parse(&[4, 0]), Err(Broken::Long));
        assert_eq!(FromPage::parse(&[99]), Err(Broken::Value));
        assert_eq!(FromPage::parse(&[]), Err(Broken::Short));
        assert_eq!(
            FromPage::parse(&[3, 1, 0, 0, 0, 0xff]),
            Err(Broken::Value),
            "not UTF-8"
        );
        let mut long = Vec::new();
        let title = "x".repeat(MAX_TITLE + 1);
        let message = FromPage::Loaded {
            title,
            complete: true,
            height: 1.0,
        };
        message.send(&mut long).unwrap();
        assert!(FromPage::receive(&mut &long[..]).is_err());
    }

    #[test]
    fn many_names_still_fit() {
        let names = |letter: &str| vec![letter.repeat(1000); 2000];
        let mut bytes = Vec::new();
        let message = FromPage::Names {
            classes: names("a"),
            ids: names("b"),
        };
        message.send(&mut bytes).unwrap();
        let FromPage::Names { classes, ids } = FromPage::receive(&mut &bytes[..]).unwrap() else {
            panic!("another message");
        };
        assert!(classes.len() > 500 && ids.len() > 500);
    }

    /// Damages valid messages in many ways. Nothing may panic, and what is accepted must
    /// keep the promises of the types.
    #[test]
    fn survives_damaged_messages() {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut random = move |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % below.max(1) as u64) as usize
        };
        let mut seeds: Vec<Vec<u8>> = Vec::new();
        for message in from_page() {
            let mut bytes = Vec::new();
            message.send(&mut bytes).unwrap();
            seeds.push(bytes.split_off(4));
        }
        for message in to_page() {
            let mut bytes = Vec::new();
            message.send(&mut bytes).unwrap();
            seeds.push(bytes.split_off(4));
        }
        let mut accepted = 0;
        for _ in 0..200_000 {
            let mut bytes = seeds[random(seeds.len())].clone();
            for _ in 0..=random(4) {
                let at = random(bytes.len());
                match random(5) {
                    0 => bytes.truncate(at),
                    1 => bytes.insert(at, random(256) as u8),
                    2 => bytes.extend_from_within(at..),
                    3 if !bytes.is_empty() => bytes[at] = [0, 1, 0x7f, 0x80, 0xff][random(5)],
                    _ if !bytes.is_empty() => bytes[at] ^= 1 << random(8),
                    _ => {}
                }
            }
            let _ = ToPage::parse(&bytes);
            if let Ok(message) = FromPage::parse(&bytes) {
                accepted += 1;
                match message {
                    FromPage::Shown { height, .. } => {
                        assert!(height.is_finite() && height >= 0.0);
                    }
                    FromPage::Found { found, .. } => assert!(found.at < found.count.max(1)),
                    FromPage::Font { name, style } => {
                        assert!(name.len() <= MAX_FONT_NAME);
                        assert!(style.is_none_or(|style| (1..=1000).contains(&style.0)));
                    }
                    _ => {}
                }
            }
            let _ = FromPage::receive(&mut &bytes[..]);
        }
        assert!(accepted > 1000);
    }
}
