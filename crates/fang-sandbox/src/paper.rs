//! What both sides tell each other about printing.
//!
//! The page process lays the page out, paints the sheets and makes the parts of a PDF file.
//! The browser process puts these together, so the file never has anything active in it, such
//! as scripts, even if the page process was taken over.

use crate::wire::{Broken, Reader, Result, Writer};

/// Sides of paper in CSS pixels.
pub const MIN_PAPER: f32 = 48.0;
pub const MAX_PAPER: f32 = 20_000.0;
pub const MAX_SHEETS: u32 = 2000;
/// One part of a PDF file.
pub const MAX_PART: usize = 48 << 20;
pub const MAX_LINE: usize = 4 << 10;
/// Fonts and pictures of one file.
pub const MAX_NUMBER: u32 = 100_000;
const MAX_LINK: usize = 8 << 10;
const MAX_GLYPHS: u32 = 65_535;
/// Text that one glyph can stand for.
const MAX_LETTER: usize = 1 << 10;
const MAX_NAME: usize = 64;

/// How a page is put on paper. All lengths are in CSS pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    pub number: u32,
    /// The sheet as the person chose it. The page may want another one.
    pub width: f32,
    pub height: f32,
    /// Top, right, bottom and left. `None` leaves them to the page.
    pub margins: Option<[f32; 4]>,
    pub scale: f32,
    pub backgrounds: bool,
    /// The date and the address of the page for the lines above and below it.
    pub lines: Option<(String, String)>,
}

/// The answer to a [`Setup`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sheets {
    pub number: u32,
    pub count: u32,
    /// The paper that is really used.
    pub width: f32,
    pub height: f32,
    /// The page has chosen this size.
    pub own_size: bool,
}

/// A part of a PDF file.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Picture(Picture),
    /// Comes after the pictures that it shows, and before its fonts.
    Sheet(Sheet),
    Font(Font),
    /// That was all.
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pixels {
    /// One or three bytes per pixel, compressed with deflate.
    Gray,
    Color,
    /// A JPEG file with as many channels.
    GrayPhoto,
    ColorPhoto,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub pixels: Pixels,
    pub data: Vec<u8>,
    /// One byte per pixel, compressed with deflate, if anything can be seen through it.
    pub alpha: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    /// In CSS pixels.
    pub width: f32,
    pub height: f32,
    /// Drawing instructions, compressed with deflate. Fonts are called F, pictures I, and
    /// opacities from 0 to 255 G, each with its number.
    pub content: Vec<u8>,
    pub fonts: Vec<u32>,
    pub pictures: Vec<u32>,
    pub alphas: Vec<u8>,
    /// Left, top, right and bottom of links, from the upper left corner, and their address.
    pub links: Vec<([f32; 4], String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Glyphs {
    /// A TrueType file compressed with deflate, and its size before. Letters are its glyphs
    /// from 1 on, as numbers with two bytes.
    File(Vec<u8>, u32),
    /// Drawing instructions for up to 256 letters, which are numbers with one byte.
    Drawn(Vec<Vec<u8>>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Font {
    pub id: u32,
    pub name: String,
    pub glyphs: Glyphs,
    /// Width in thousandths of an em, and text of each letter.
    pub letters: Vec<(u32, String)>,
    /// In thousandths of an em.
    pub ascent: u32,
    pub descent: u32,
}

fn put(out: &mut Writer, bytes: &[u8]) {
    out.u32(bytes.len() as u32);
    out.0.extend(bytes);
}

fn take(from: &mut Reader) -> Result<Vec<u8>> {
    let count = from.u32()? as usize;
    Ok(from.bytes(count)?.to_vec())
}

fn number(from: &mut Reader, max: u32) -> Result<u32> {
    let value = from.u32()?;
    if value > max {
        Err(Broken::TooLarge)
    } else {
        Ok(value)
    }
}

/// Reads as many values as announced. The count is not used to reserve memory.
fn list<T>(
    from: &mut Reader,
    max: u32,
    mut read: impl FnMut(&mut Reader) -> Result<T>,
) -> Result<Vec<T>> {
    (0..number(from, max)?).map(|_| read(from)).collect()
}

fn paper(from: &mut Reader) -> Result<(f32, f32)> {
    let sides = (from.f32()?, from.f32()?);
    let fits = |side: f32| (MIN_PAPER..=MAX_PAPER).contains(&side);
    if fits(sides.0) && fits(sides.1) {
        Ok(sides)
    } else {
        Err(Broken::Value)
    }
}

impl Setup {
    pub(crate) fn write(&self, out: &mut Writer) {
        out.u32(self.number);
        out.f32(self.width);
        out.f32(self.height);
        out.u8(self.margins.is_some().into());
        self.margins
            .iter()
            .flatten()
            .for_each(|side| out.f32(*side));
        out.f32(self.scale);
        out.u8(self.backgrounds.into());
        out.u8(self.lines.is_some().into());
        if let Some((date, address)) = &self.lines {
            out.text(date);
            out.text(address);
        }
    }

    pub(crate) fn read(from: &mut Reader) -> Result<Self> {
        let number = from.u32()?;
        let (width, height) = paper(from)?;
        Ok(Self {
            number,
            width,
            height,
            margins: match from.bool()? {
                true => Some([from.f32()?, from.f32()?, from.f32()?, from.f32()?]),
                false => None,
            },
            scale: from.f32()?,
            backgrounds: from.bool()?,
            lines: match from.bool()? {
                true => Some((from.text(MAX_LINE)?, from.text(MAX_LINE)?)),
                false => None,
            },
        })
    }
}

impl Sheets {
    pub(crate) fn write(&self, out: &mut Writer) {
        out.u32(self.number);
        out.u32(self.count);
        out.f32(self.width);
        out.f32(self.height);
        out.u8(self.own_size.into());
    }

    pub(crate) fn read(from: &mut Reader) -> Result<Self> {
        let (number, count) = (from.u32()?, self::number(from, MAX_SHEETS)?);
        let (width, height) = paper(from)?;
        if count == 0 {
            return Err(Broken::Value);
        }
        Ok(Self {
            number,
            count,
            width,
            height,
            own_size: from.bool()?,
        })
    }
}

impl Part {
    pub(crate) fn write(&self, out: &mut Writer) {
        match self {
            Self::Picture(picture) => {
                out.u8(0);
                out.u32(picture.id);
                out.u32(picture.width);
                out.u32(picture.height);
                out.u8(match picture.pixels {
                    Pixels::Gray => 0,
                    Pixels::Color => 1,
                    Pixels::GrayPhoto => 2,
                    Pixels::ColorPhoto => 3,
                });
                put(out, &picture.data);
                out.u8(picture.alpha.is_some().into());
                if let Some(alpha) = &picture.alpha {
                    put(out, alpha);
                }
            }
            Self::Sheet(sheet) => {
                out.u8(1);
                out.f32(sheet.width);
                out.f32(sheet.height);
                put(out, &sheet.content);
                for numbers in [&sheet.fonts, &sheet.pictures] {
                    out.u32(numbers.len() as u32);
                    numbers.iter().for_each(|number| out.u32(*number));
                }
                put(out, &sheet.alphas);
                out.u32(sheet.links.len() as u32);
                for (area, address) in &sheet.links {
                    area.iter().for_each(|side| out.f32(*side));
                    out.text(address);
                }
            }
            Self::Font(font) => {
                out.u8(2);
                out.u32(font.id);
                out.text(&font.name);
                match &font.glyphs {
                    Glyphs::File(data, size) => {
                        out.u8(0);
                        put(out, data);
                        out.u32(*size);
                    }
                    Glyphs::Drawn(glyphs) => {
                        out.u8(1);
                        out.u32(glyphs.len() as u32);
                        glyphs.iter().for_each(|glyph| put(out, glyph));
                    }
                }
                out.u32(font.letters.len() as u32);
                for (width, text) in &font.letters {
                    out.u32(*width);
                    out.text(text);
                }
                out.u32(font.ascent);
                out.u32(font.descent);
            }
            Self::End => out.u8(3),
        }
    }

    pub(crate) fn read(from: &mut Reader) -> Result<Self> {
        const SIDE: u32 = 65_535;
        Ok(match from.u8()? {
            0 => {
                let id = number(from, MAX_NUMBER)?;
                let (width, height) = (number(from, SIDE)?, number(from, SIDE)?);
                if width == 0 || height == 0 {
                    return Err(Broken::Value);
                }
                Self::Picture(Picture {
                    id,
                    width,
                    height,
                    pixels: match from.u8()? {
                        0 => Pixels::Gray,
                        1 => Pixels::Color,
                        2 => Pixels::GrayPhoto,
                        3 => Pixels::ColorPhoto,
                        _ => return Err(Broken::Value),
                    },
                    data: take(from)?,
                    alpha: match from.bool()? {
                        true => Some(take(from)?),
                        false => None,
                    },
                })
            }
            1 => {
                let (width, height) = paper(from)?;
                Self::Sheet(Sheet {
                    width,
                    height,
                    content: take(from)?,
                    fonts: list(from, MAX_NUMBER, |from| number(from, MAX_NUMBER))?,
                    pictures: list(from, MAX_NUMBER, |from| number(from, MAX_NUMBER))?,
                    alphas: take(from)?,
                    links: list(from, MAX_NUMBER, |from| {
                        let area = [from.f32()?, from.f32()?, from.f32()?, from.f32()?];
                        Ok((area, from.text(MAX_LINK)?))
                    })?,
                })
            }
            2 => {
                let id = number(from, MAX_NUMBER)?;
                let name = from.text(MAX_NAME)?;
                // It becomes a part of the file as it is.
                let plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
                if name.is_empty() || !name.bytes().all(plain) {
                    return Err(Broken::Value);
                }
                let glyphs = match from.u8()? {
                    0 => Glyphs::File(take(from)?, from.u32()?),
                    1 => Glyphs::Drawn(list(from, 256, take)?),
                    _ => return Err(Broken::Value),
                };
                let letters = list(from, MAX_GLYPHS, |from| {
                    Ok((number(from, 100_000)?, from.text(MAX_LETTER)?))
                })?;
                if matches!(&glyphs, Glyphs::Drawn(glyphs) if glyphs.len() != letters.len()) {
                    return Err(Broken::Value);
                }
                Self::Font(Font {
                    id,
                    name,
                    glyphs,
                    letters,
                    ascent: number(from, 10_000)?,
                    descent: number(from, 10_000)?,
                })
            }
            3 => Self::End,
            _ => return Err(Broken::Value),
        })
    }
}
