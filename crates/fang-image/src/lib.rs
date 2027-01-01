//! Decodes images from bytes, within strict limits, to 8-bit **premultiplied RGBA**.
//!
//! The format is found by content, never by name. Images can be decoded straight to a smaller
//! size, so a large photo shown small does not take the RAM of the large one.
//!
//! Embedded colour profiles are ignored: every image is treated as sRGB.

mod animation;
mod cache;
mod ico;
mod jpeg;
mod png;
mod rows;
#[cfg(feature = "svg")]
mod svg;
mod webp;

pub use animation::{Animation, Frame, is_animated};
pub use cache::ImageCache;
pub use jpeg::{Photo, photo};

use rows::Rows;
use std::fmt;

/// Limits that are checked against the image header, before memory is reserved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_width: u32,
    pub max_height: u32,
    /// Total pixels in the file. Bounds the time spent, also when the result is small.
    pub max_pixels: u64,
    /// Largest single pixel buffer in bytes, either the result or a working buffer.
    pub max_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_width: 32_767,
            max_height: 32_767,
            max_pixels: 100_000_000,
            max_bytes: 128 << 20,
        }
    }
}

impl Limits {
    fn check_size(&self, (width, height): (u32, u32)) -> Result<(), Error> {
        if width == 0 || height == 0 {
            return Err(Error::Broken("image has no pixels".into()));
        }
        let pixels = u64::from(width) * u64::from(height);
        if width > self.max_width || height > self.max_height || pixels > self.max_pixels {
            return Err(Error::TooLarge);
        }
        Ok(())
    }

    /// A zeroed buffer for `width * height` pixels, or an error when it is over the limit.
    fn buffer(&self, (width, height): (u32, u32), channels: usize) -> Result<Vec<u8>, Error> {
        let bytes = u64::from(width) * u64::from(height) * channels as u64;
        if bytes > self.max_bytes as u64 {
            return Err(Error::TooLarge);
        }
        Ok(vec![0; bytes as usize])
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The bytes are not an image format we know.
    UnknownFormat,
    /// The image is over one of the [`Limits`].
    TooLarge,
    Broken(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::UnknownFormat => write!(f, "unknown image format"),
            Self::TooLarge => write!(f, "image is too large"),
            Self::Broken(reason) => write!(f, "broken image: {reason}"),
        }
    }
}

impl std::error::Error for Error {}

fn broken(error: impl fmt::Display) -> Error {
    Error::Broken(error.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
    Gif,
    WebP,
    Ico,
    Bmp,
    /// Only with the cargo feature `svg`.
    #[cfg(feature = "svg")]
    Svg,
}

/// Finds the format from the first bytes.
pub fn sniff(bytes: &[u8]) -> Option<Format> {
    Some(match bytes {
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Format::Png,
        [0xff, 0xd8, 0xff, ..] => Format::Jpeg,
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Format::Gif,
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Format::WebP,
        [0, 0, 1, 0, ..] => Format::Ico,
        [b'B', b'M', ..] => Format::Bmp,
        #[cfg(feature = "svg")]
        _ if svg::is_svg(bytes) => Format::Svg,
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageInfo {
    pub format: Format,
    /// Natural size in pixels, after the rotation stored in the photo.
    pub width: u32,
    pub height: u32,
}

/// Decoded pixels: premultiplied RGBA, 4 bytes each, rows from top to bottom without gaps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    /// False when the file ended early or is damaged; the missing part is transparent or blank.
    pub complete: bool,
}

/// Reads the size from the headers, without decoding pixels.
pub fn read_info(bytes: &[u8], limits: &Limits) -> Result<ImageInfo, Error> {
    let format = sniff(bytes).ok_or(Error::UnknownFormat)?;
    let (width, height) = match format {
        Format::Png => png::size(bytes)?,
        Format::Jpeg => jpeg::size(bytes)?,
        Format::Gif => animation::gif_size(bytes)?,
        Format::WebP => webp::size(bytes)?,
        Format::Ico => ico::size(bytes)?,
        Format::Bmp => ico::bmp_size(bytes)?,
        #[cfg(feature = "svg")]
        Format::Svg => svg::size(bytes)?,
    };
    limits.check_size((width, height))?;
    Ok(ImageInfo {
        format,
        width,
        height,
    })
}

/// Decodes an image, or the first frame of an animation.
///
/// `target` is the size it will be drawn at, in device pixels. Each side of the result is the
/// smaller of the target and the natural size: images are never enlarged here, except SVG, which
/// is always drawn at the target size. For an icon file
/// the target also picks the best of the icons inside.
///
/// PNG, and JPEG that is not progressive, are shrunk row by row. The other formats need a
/// full size buffer while they are being decoded.
pub fn decode(bytes: &[u8], target: Option<(u32, u32)>, limits: &Limits) -> Result<Image, Error> {
    match sniff(bytes).ok_or(Error::UnknownFormat)? {
        Format::Png => png::decode(bytes, target, limits),
        Format::Jpeg => jpeg::decode(bytes, target, limits),
        Format::Gif => animation::gif_first_frame(bytes, target, limits),
        Format::WebP => webp::decode(bytes, target, limits),
        Format::Ico => ico::decode(bytes, target, limits),
        Format::Bmp => ico::decode_bmp(bytes, target, limits),
        #[cfg(feature = "svg")]
        Format::Svg => svg::decode(bytes, target, limits),
    }
}
