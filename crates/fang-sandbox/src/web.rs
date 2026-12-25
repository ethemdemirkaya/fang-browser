//! What scripts ask the web for, and what sites keep in the browser.

use crate::wire::{Broken, Reader, Result, Writer};

/// Everything that one request sends.
pub const MAX_ASK: usize = 33 << 20;
const MAX_HEADERS: usize = 100;
const MAX_HEADER: usize = 16 << 10;
const MAX_METHOD: usize = 64;
/// What one origin can keep in `localStorage`, and also in `sessionStorage`, in bytes.
pub const MAX_AREA: usize = 5 << 20;
/// More at once does not come from an honest page, because it only has this much.
const MAX_CHANGES: usize = 1 << 17;

/// How far the answer may come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    SameOrigin,
    /// The page learns nothing about the answer.
    NoCors,
    Cors,
}

/// With whom cookies are exchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Credentials {
    Omit,
    SameOrigin,
    Include,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Redirects {
    Follow,
    Refuse,
    Manual,
}

/// How much the cache may help.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freshness {
    Default,
    /// Ask the server in any case.
    Reload,
    /// Keep nothing either.
    Nothing,
}

#[derive(Clone, PartialEq, Eq)]
pub enum Part {
    Bytes(Vec<u8>),
    /// A file that the person chose on this page, by its number: from this byte, so many.
    File {
        number: u32,
        start: u64,
        length: u64,
    },
}

/// No text of a body, because there can be passwords in it.
impl std::fmt::Debug for Part {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Bytes(bytes) => write!(f, "{} bytes", bytes.len()),
            Self::File { number, .. } => write!(f, "file {number}"),
        }
    }
}

/// A request of a script. The browser process knows for which page it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<Part>,
    pub mode: Mode,
    pub credentials: Credentials,
    pub redirects: Redirects,
    pub freshness: Freshness,
}

/// How much of an answer the page gets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shape {
    #[default]
    Basic,
    /// Another origin shares it.
    Shared,
    /// It is there, and that is all.
    Opaque,
    /// A redirect that was not followed.
    Moved,
}

/// The start of an answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Head {
    pub status: u16,
    /// After redirects.
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub shape: Shape,
}

/// What a page process hears about a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum News {
    Head(Head),
    Piece(Vec<u8>),
    /// That was all, or it failed. The text is for developers.
    End(std::result::Result<(), String>),
}

/// A change of what a site keeps. Names and values are texts of scripts, which can have halves
/// of signs, so they are bytes for everybody else.
#[derive(Clone, PartialEq, Eq)]
pub enum Change {
    /// Everything goes.
    Clear,
    Set(Vec<u8>, Vec<u8>),
    Remove(Vec<u8>),
}

impl std::fmt::Debug for Change {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Self::Clear => "Clear",
            Self::Set(..) => "Set",
            Self::Remove(_) => "Remove",
        })
    }
}

/// The names and values of a site.
pub type Pairs = Vec<(Vec<u8>, Vec<u8>)>;

fn choice<T: Copy>(from: &mut Reader, all: &[T]) -> Result<T> {
    let at = from.u8()? as usize;
    all.get(at).copied().ok_or(Broken::Value)
}

fn write_headers(out: &mut Writer, headers: &[(String, String)]) {
    out.u32(headers.len() as u32);
    for (name, value) in headers {
        out.text(name);
        out.text(value);
    }
}

/// The count is not used to reserve memory, because it can be a lie.
fn read_headers(from: &mut Reader, max: usize) -> Result<Vec<(String, String)>> {
    let count = from.u32()?;
    if count as usize > max {
        return Err(Broken::TooLarge);
    }
    (0..count)
        .map(|_| Ok((from.text(MAX_METHOD * 4)?, from.text(MAX_HEADER * 4)?)))
        .collect()
}

fn write_bytes(out: &mut Writer, bytes: &[u8]) {
    out.u32(bytes.len() as u32);
    out.0.extend(bytes);
}

fn read_bytes(from: &mut Reader, max: usize) -> Result<Vec<u8>> {
    let length = from.u32()? as usize;
    if length > max {
        return Err(Broken::TooLarge);
    }
    Ok(from.bytes(length)?.to_vec())
}

impl Ask {
    /// Whether it fits into a message.
    pub fn fits(&self, max_url: usize) -> bool {
        let size = |part: &Part| match part {
            Part::Bytes(bytes) => bytes.len() + 8,
            Part::File { .. } => 32,
        };
        self.url.len() <= max_url
            && self.method.len() <= MAX_METHOD
            && self.headers.len() <= MAX_HEADERS
            && (self.headers.iter())
                .all(|(name, value)| name.len() <= MAX_METHOD * 4 && value.len() <= MAX_HEADER)
            && self.body.iter().map(size).sum::<usize>() <= MAX_ASK - (3 << 20)
    }

    pub(crate) fn write(&self, out: &mut Writer) {
        out.text(&self.method);
        out.text(&self.url);
        write_headers(out, &self.headers);
        out.u8(self.mode as u8);
        out.u8(self.credentials as u8);
        out.u8(self.redirects as u8);
        out.u8(self.freshness as u8);
        out.u32(self.body.len() as u32);
        for part in &self.body {
            match part {
                Part::Bytes(bytes) => {
                    out.u8(0);
                    write_bytes(out, bytes);
                }
                Part::File {
                    number,
                    start,
                    length,
                } => {
                    out.u8(1);
                    out.u32(*number);
                    out.u64(*start);
                    out.u64(*length);
                }
            }
        }
    }

    pub(crate) fn read(from: &mut Reader, max_url: usize) -> Result<Self> {
        Ok(Self {
            method: from.text(MAX_METHOD)?,
            url: from.text(max_url)?,
            headers: read_headers(from, MAX_HEADERS)?,
            mode: choice(from, &[Mode::SameOrigin, Mode::NoCors, Mode::Cors])?,
            credentials: choice(
                from,
                &[
                    Credentials::Omit,
                    Credentials::SameOrigin,
                    Credentials::Include,
                ],
            )?,
            redirects: choice(
                from,
                &[Redirects::Follow, Redirects::Refuse, Redirects::Manual],
            )?,
            freshness: choice(
                from,
                &[Freshness::Default, Freshness::Reload, Freshness::Nothing],
            )?,
            body: (0..from.u32()?)
                .map(|_| {
                    Ok(match from.u8()? {
                        0 => Part::Bytes(read_bytes(from, MAX_ASK)?),
                        1 => Part::File {
                            number: from.u32()?,
                            start: from.u64()?,
                            length: from.u64()?,
                        },
                        _ => return Err(Broken::Value),
                    })
                })
                .collect::<Result<_>>()?,
        })
    }
}

impl News {
    /// Writes everything but the bytes of a piece, which it gives back.
    pub(crate) fn write(&self, out: &mut Writer) -> &[u8] {
        match self {
            Self::Head(head) => {
                out.u8(0);
                out.u32(head.status.into());
                out.text(&head.url);
                write_headers(out, &head.headers);
                out.u8(head.shape as u8);
            }
            Self::Piece(bytes) => {
                out.u8(1);
                return bytes;
            }
            Self::End(result) => {
                out.u8(2);
                out.u8(result.is_err().into());
                if let Err(error) = result {
                    out.text(error);
                }
            }
        }
        &[]
    }

    pub(crate) fn read(from: &mut Reader) -> Result<Self> {
        Ok(match from.u8()? {
            0 => Self::Head(Head {
                status: from.u32()?.try_into().map_err(|_| Broken::Value)?,
                url: from.text(MAX_ASK)?,
                headers: read_headers(from, usize::MAX)?,
                shape: choice(
                    from,
                    &[Shape::Basic, Shape::Shared, Shape::Opaque, Shape::Moved],
                )?,
            }),
            1 => Self::Piece(std::mem::take(&mut from.0).to_vec()),
            2 => Self::End(match from.bool()? {
                true => Err(from.text(MAX_ASK)?),
                false => Ok(()),
            }),
            _ => return Err(Broken::Value),
        })
    }
}

pub(crate) fn write_pairs(out: &mut Writer, pairs: &Pairs) {
    out.u32(pairs.len() as u32);
    for (name, value) in pairs {
        write_bytes(out, name);
        write_bytes(out, value);
    }
}

pub(crate) fn read_pairs(from: &mut Reader) -> Result<Pairs> {
    (0..from.u32()?)
        .map(|_| Ok((read_bytes(from, MAX_AREA)?, read_bytes(from, MAX_AREA)?)))
        .collect()
}

pub(crate) fn write_changes(out: &mut Writer, changes: &[Change]) {
    out.u32(changes.len() as u32);
    for change in changes {
        match change {
            Change::Clear => out.u8(0),
            Change::Set(name, value) => {
                out.u8(1);
                write_bytes(out, name);
                write_bytes(out, value);
            }
            Change::Remove(name) => {
                out.u8(2);
                write_bytes(out, name);
            }
        }
    }
}

pub(crate) fn read_changes(from: &mut Reader) -> Result<Vec<Change>> {
    let count = from.u32()?;
    if count as usize > MAX_CHANGES {
        return Err(Broken::TooLarge);
    }
    (0..count)
        .map(|_| {
            Ok(match from.u8()? {
                0 => Change::Clear,
                1 => Change::Set(read_bytes(from, MAX_AREA)?, read_bytes(from, MAX_AREA)?),
                2 => Change::Remove(read_bytes(from, MAX_AREA)?),
                _ => return Err(Broken::Value),
            })
        })
        .collect()
}
