//! Messages about using a page: what the person does with it, and what forms want in return.

use crate::message::MAX_URL;
use crate::target::{MAX_SAVE, put as put_text, take as take_text};
use crate::wire::{Broken, Reader, Result, Writer};
use fang_forms::{Encoding, Entry, File, Value};
use std::fmt;

/// Text that a person types or pastes at once.
pub const MAX_TEXT: usize = 1 << 20;
/// What a form can send, without the contents of files.
pub const MAX_SUBMISSION: usize = 16 << 20;
/// More fields than any real form has. Each one costs more RAM than it has bytes.
const MAX_ENTRIES: u32 = 100_000;
pub const MAX_FILES: usize = 1000;
const MAX_NAME: usize = 4 << 10;
const MAX_ACCEPT: usize = 4 << 10;
/// Longer user names and passwords are neither saved nor filled in.
pub const MAX_LOGIN: usize = 4 << 10;

/// Text that may be a password, so it never gets into messages about errors.
#[derive(Clone, PartialEq, Eq)]
pub struct Private(pub String);

impl fmt::Debug for Private {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Private({} bytes)", self.0.len())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Enter,
    Space,
    Escape,
    Tab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    SelectAll,
    Copy,
    Cut,
    Undo,
    Redo,
}

const KEYS: [Key; 19] = [
    Key::Enter,
    Key::Space,
    Key::Escape,
    Key::Tab,
    Key::Backspace,
    Key::Delete,
    Key::Left,
    Key::Right,
    Key::Up,
    Key::Down,
    Key::Home,
    Key::End,
    Key::PageUp,
    Key::PageDown,
    Key::SelectAll,
    Key::Copy,
    Key::Cut,
    Key::Undo,
    Key::Redo,
];

/// What the person does. Places are in CSS pixels from the top left of the visible part.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// The left mouse button went down, for the second or third time in a row.
    Press {
        x: f32,
        y: f32,
        clicks: u8,
        shift: bool,
    },
    /// The mouse moved with the button down.
    Drag {
        x: f32,
        y: f32,
    },
    Release {
        x: f32,
        y: f32,
        control: bool,
    },
    Key {
        key: Key,
        shift: bool,
        control: bool,
    },
    Text(Private),
    /// The wheel turned over something that scrolls, by so many CSS pixels.
    Wheel {
        x: f32,
        y: f32,
        by: f32,
    },
    /// The right mouse button went down. Answered with
    /// [`crate::message::FromPage::Target`] and the same number.
    Menu {
        number: u32,
        x: f32,
        y: f32,
    },
    /// Whether keys go to the page now, and not to the interface.
    Active(bool),
    /// The answer to [`crate::message::FromPage::Pick`].
    Files(Vec<File>),
    /// The person chose an account for the form with the focus. It is only sent to a page of
    /// the site that the account belongs to.
    Login(Fill),
}

/// What to fill in. What the form has no field for is `None`.
#[derive(Clone, Debug, PartialEq)]
pub struct Fill {
    pub user: Option<Private>,
    pub password: Option<Private>,
    /// The password goes into the fields for a new one.
    pub new: bool,
}

/// Which keys the page wants for the element with the focus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wants {
    #[default]
    Nothing,
    /// Enter and Space, for buttons and links.
    Press,
    /// Also the arrows, for lists and radio buttons.
    Arrows,
    /// Everything, for text.
    Text,
}

/// The field with the focus belongs to a form for an account.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoginField {
    /// Left, top, width and height in the window, in CSS pixels.
    pub area: [f32; 4],
    /// It is for a new password.
    pub new: bool,
    /// The form asks for a password, and not only for the name.
    pub password: bool,
    /// How many letters fit into the field.
    pub longest: u32,
}

/// Sent with every answer to a request to paint.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Status {
    pub wants: Wants,
    /// A list or a message is open, which Escape closes.
    pub open: bool,
    /// There is text to edit or to select under the pointer.
    pub text: bool,
    /// What is under the pointer can be scrolled up and down on its own.
    pub up: bool,
    pub down: bool,
    /// The person entered something that would be lost with the page.
    pub filled: bool,
    /// Scripts may handle clicks on links, so the page opens them itself.
    pub clicks: bool,
    /// Scripts listen to all keys.
    pub keys: bool,
    pub login: Option<LoginField>,
}

/// A form that wants to be sent. The browser process builds the request itself, so a page
/// cannot write headers.
#[derive(Clone, PartialEq)]
pub struct Submission {
    pub url: String,
    pub post: bool,
    pub encoding: Encoding,
    /// `None` if a link was opened with the keyboard.
    pub entries: Option<Vec<Entry>>,
    pub new_tab: bool,
    /// There is a password in it.
    pub secret: bool,
    /// The link is meant for saving, with this name if there is one.
    pub save: Option<String>,
    /// The account in the form, if there is one.
    pub login: Option<Login>,
}

/// An account that is sent to a site. The page finds it in its form, so it can be wrong, but
/// only for the site of the page itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Login {
    pub user: Private,
    pub password: Private,
    /// The password that was replaced, if it was asked for.
    pub old: Private,
}

impl fmt::Debug for Submission {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let fields = self.entries.as_ref().map(Vec::len);
        f.debug_struct("Submission")
            .field("url", &self.url)
            .field("post", &self.post)
            .field("fields", &fields)
            .finish_non_exhaustive()
    }
}

/// A page asks the person for files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pick {
    pub multiple: bool,
    /// `accept` of the field.
    pub accept: String,
}

fn put(out: &mut Writer, bytes: &[u8]) {
    out.u32(bytes.len() as u32);
    out.0.extend(bytes);
}

fn take(from: &mut Reader) -> Result<Vec<u8>> {
    let length = from.u32()? as usize;
    // Never more than what is there.
    Ok(from.bytes(length)?.to_vec())
}

impl Input {
    pub(crate) fn write(&self, out: &mut Writer) {
        match self {
            Self::Press {
                x,
                y,
                clicks,
                shift,
            } => {
                out.u8(0);
                out.f32(*x);
                out.f32(*y);
                out.u8(*clicks);
                out.u8((*shift).into());
            }
            Self::Drag { x, y } => {
                out.u8(1);
                out.f32(*x);
                out.f32(*y);
            }
            Self::Release { x, y, control } => {
                out.u8(2);
                out.f32(*x);
                out.f32(*y);
                out.u8((*control).into());
            }
            Self::Key {
                key,
                shift,
                control,
            } => {
                out.u8(3);
                let at = KEYS.iter().position(|other| other == key);
                out.u8(at.unwrap_or_default() as u8);
                out.u8((*shift).into());
                out.u8((*control).into());
            }
            Self::Text(text) => {
                out.u8(4);
                out.text(&text.0);
            }
            Self::Wheel { x, y, by } => {
                out.u8(5);
                out.f32(*x);
                out.f32(*y);
                out.f32(*by);
            }
            Self::Active(active) => {
                out.u8(6);
                out.u8((*active).into());
            }
            Self::Menu { number, x, y } => {
                out.u8(8);
                out.u32(*number);
                out.f32(*x);
                out.f32(*y);
            }
            Self::Login(fill) => {
                out.u8(9);
                put_text(out, fill.user.as_ref().map(|user| &*user.0), MAX_LOGIN);
                let password = fill.password.as_ref();
                put_text(out, password.map(|password| &*password.0), MAX_LOGIN);
                out.u8(fill.new.into());
            }
            Self::Files(files) => {
                out.u8(7);
                out.u32(files.len() as u32);
                for file in files {
                    out.u32(file.number);
                    out.text(&file.name);
                    out.u64(file.size);
                }
            }
        }
    }

    pub(crate) fn read(from: &mut Reader) -> Result<Self> {
        Ok(match from.u8()? {
            0 => Self::Press {
                x: from.f32()?,
                y: from.f32()?,
                clicks: from.u8()?,
                shift: from.bool()?,
            },
            1 => Self::Drag {
                x: from.f32()?,
                y: from.f32()?,
            },
            2 => Self::Release {
                x: from.f32()?,
                y: from.f32()?,
                control: from.bool()?,
            },
            3 => Self::Key {
                key: *KEYS.get(from.u8()? as usize).ok_or(Broken::Value)?,
                shift: from.bool()?,
                control: from.bool()?,
            },
            4 => Self::Text(Private(from.text(MAX_TEXT)?)),
            5 => Self::Wheel {
                x: from.f32()?,
                y: from.f32()?,
                by: from.f32()?,
            },
            6 => Self::Active(from.bool()?),
            7 => {
                let count = from.u32()?;
                if count as usize > MAX_FILES {
                    return Err(Broken::TooLarge);
                }
                let file = |_| {
                    Ok(File {
                        number: from.u32()?,
                        name: from.text(MAX_NAME)?,
                        size: from.u64()?,
                    })
                };
                Self::Files((0..count).map(file).collect::<Result<_>>()?)
            }
            8 => Self::Menu {
                number: from.u32()?,
                x: from.f32()?,
                y: from.f32()?,
            },
            9 => Self::Login(Fill {
                user: take_text(from, MAX_LOGIN)?.map(Private),
                password: take_text(from, MAX_LOGIN)?.map(Private),
                new: from.bool()?,
            }),
            _ => return Err(Broken::Value),
        })
    }
}

impl Status {
    pub(crate) fn write(&self, out: &mut Writer) {
        out.u8(match self.wants {
            Wants::Nothing => 0,
            Wants::Press => 1,
            Wants::Arrows => 2,
            Wants::Text => 3,
        });
        for flag in [
            self.open,
            self.text,
            self.up,
            self.down,
            self.filled,
            self.clicks,
            self.keys,
        ] {
            out.u8(flag.into());
        }
        out.u8(self.login.is_some().into());
        if let Some(login) = &self.login {
            for side in login.area {
                out.f32(side);
            }
            out.u8(login.new.into());
            out.u8(login.password.into());
            out.u32(login.longest);
        }
    }

    pub(crate) fn read(from: &mut Reader) -> Result<Self> {
        Ok(Self {
            wants: match from.u8()? {
                0 => Wants::Nothing,
                1 => Wants::Press,
                2 => Wants::Arrows,
                3 => Wants::Text,
                _ => return Err(Broken::Value),
            },
            open: from.bool()?,
            text: from.bool()?,
            up: from.bool()?,
            down: from.bool()?,
            filled: from.bool()?,
            clicks: from.bool()?,
            keys: from.bool()?,
            login: match from.bool()? {
                true => Some(LoginField {
                    area: [from.f32()?, from.f32()?, from.f32()?, from.f32()?],
                    new: from.bool()?,
                    password: from.bool()?,
                    longest: from.u32()?,
                }),
                false => None,
            },
        })
    }
}

impl Login {
    /// `None` if something is longer than in any real account.
    pub fn new(user: String, password: String, old: String) -> Option<Self> {
        let all = [&user, &password, &old];
        let fits = all.iter().all(|text| text.len() <= MAX_LOGIN);
        fits.then_some(Self {
            user: Private(user),
            password: Private(password),
            old: Private(old),
        })
    }
}

impl Submission {
    /// Whether the message about it is small enough to be accepted.
    pub fn fits(&self) -> bool {
        let entries = self.entries.as_deref().unwrap_or_default();
        let size = |entry: &Entry| {
            let value = match &entry.value {
                Value::Text(text) => text.len(),
                Value::File(_) => 0,
            };
            entry.name.len() + value + 9
        };
        let total: usize = entries.iter().map(size).sum();
        self.url.len() <= MAX_URL
            && entries.len() <= MAX_ENTRIES as usize
            && total + self.url.len() + MAX_SAVE + 3 * MAX_LOGIN + 64 <= MAX_SUBMISSION
    }

    pub(crate) fn write(&self, out: &mut Writer) {
        out.text(&self.url);
        out.u8(self.post.into());
        out.u8(match self.encoding {
            Encoding::Url => 0,
            Encoding::Multipart => 1,
            Encoding::Plain => 2,
        });
        out.u8(self.new_tab.into());
        out.u8(self.secret.into());
        put_text(out, self.save.as_deref(), MAX_SAVE);
        out.u8(self.login.is_some().into());
        if let Some(login) = &self.login {
            for text in [&login.user, &login.password, &login.old] {
                out.text(&text.0);
            }
        }
        out.u8(self.entries.is_some().into());
        let Some(entries) = &self.entries else { return };
        out.u32(entries.len() as u32);
        for entry in entries {
            put(out, &entry.name);
            match &entry.value {
                Value::Text(text) => {
                    out.u8(0);
                    put(out, text);
                }
                Value::File(number) => {
                    out.u8(1);
                    out.u32(*number);
                }
            }
        }
    }

    pub(crate) fn read(from: &mut Reader) -> Result<Self> {
        Ok(Self {
            url: from.text(MAX_URL)?,
            post: from.bool()?,
            encoding: match from.u8()? {
                0 => Encoding::Url,
                1 => Encoding::Multipart,
                2 => Encoding::Plain,
                _ => return Err(Broken::Value),
            },
            new_tab: from.bool()?,
            secret: from.bool()?,
            save: take_text(from, MAX_SAVE)?,
            login: match from.bool()? {
                true => Some(Login {
                    user: Private(from.text(MAX_LOGIN)?),
                    password: Private(from.text(MAX_LOGIN)?),
                    old: Private(from.text(MAX_LOGIN)?),
                }),
                false => None,
            },
            entries: if from.bool()? {
                let count = from.u32()?;
                if count > MAX_ENTRIES {
                    return Err(Broken::TooLarge);
                }
                let entry = |_| {
                    Ok(Entry {
                        name: take(from)?,
                        value: match from.u8()? {
                            0 => Value::Text(take(from)?),
                            1 => Value::File(from.u32()?),
                            _ => return Err(Broken::Value),
                        },
                    })
                };
                Some((0..count).map(entry).collect::<Result<_>>()?)
            } else {
                None
            },
        })
    }
}

impl Pick {
    pub(crate) fn write(&self, out: &mut Writer) {
        out.u8(self.multiple.into());
        out.text(&self.accept[..self.accept.floor_char_boundary(MAX_ACCEPT)]);
    }

    pub(crate) fn read(from: &mut Reader) -> Result<Self> {
        Ok(Self {
            multiple: from.bool()?,
            accept: from.text(MAX_ACCEPT)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_what_was_typed() {
        let text = Input::Text(Private("geheim".into()));
        assert!(!format!("{text:?}").contains("geheim"));
        let submission = Submission {
            url: "https://a.test/".into(),
            post: true,
            encoding: Encoding::Url,
            entries: Some(vec![Entry {
                name: b"p".into(),
                value: Value::Text(b"geheim".into()),
            }]),
            new_tab: false,
            secret: true,
            save: None,
            login: None,
        };
        assert!(!format!("{submission:?}").contains("geheim"));
        assert!(submission.fits());
    }

    #[test]
    fn refuses_too_many_entries() {
        let mut out = Writer::default();
        out.text("https://a.test/");
        for flag in [1, 0, 0, 0, 0, 0, 1] {
            out.u8(flag);
        }
        out.u32(MAX_ENTRIES + 1);
        assert_eq!(Submission::read(&mut Reader(&out.0)), Err(Broken::TooLarge));
        assert_eq!(
            Input::read(&mut Reader(&[7, 0xff, 0xff, 0, 0])),
            Err(Broken::TooLarge)
        );
        assert_eq!(Input::read(&mut Reader(&[3, 19, 0, 0])), Err(Broken::Value));
    }
}
