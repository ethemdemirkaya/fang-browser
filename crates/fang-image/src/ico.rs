//! BMP files and icon files, which hold several BMP or PNG images.

use crate::{Error, Image, Limits, Rows, broken, png};
use image::codecs::{bmp::BmpDecoder, ico::IcoDecoder};
use image::{DynamicImage, ImageDecoder};
use std::io::Cursor;

pub fn bmp_size(bytes: &[u8]) -> Result<(u32, u32), Error> {
    let decoder = BmpDecoder::new(Cursor::new(bytes)).map_err(broken)?;
    Ok(decoder.dimensions())
}

pub fn decode_bmp(
    bytes: &[u8],
    target: Option<(u32, u32)>,
    limits: &Limits,
) -> Result<Image, Error> {
    let decoder = BmpDecoder::new(Cursor::new(bytes)).map_err(broken)?;
    shrink(decoder, target, limits)
}

fn shrink(
    decoder: impl ImageDecoder,
    target: Option<(u32, u32)>,
    limits: &Limits,
) -> Result<Image, Error> {
    let size = decoder.dimensions();
    let mut rows = Rows::new(size, target, limits)?;
    if decoder.total_bytes() > limits.max_bytes as u64 {
        return Err(Error::TooLarge);
    }
    let image = DynamicImage::from_decoder(decoder).map_err(broken)?;
    let channels = match &image {
        DynamicImage::ImageLuma8(_) => 1,
        DynamicImage::ImageLumaA8(_) => 2,
        DynamicImage::ImageRgb8(_) => 3,
        DynamicImage::ImageRgba8(_) => 4,
        _ => return Err(broken("unexpected pixel format")),
    };
    for row in image.as_bytes().chunks_exact(size.0 as usize * channels) {
        rows.push(row, channels)?;
    }
    rows.finish()
}

struct Icon<'a> {
    width: u32,
    height: u32,
    bits: u16,
    data: &'a [u8],
}

fn icons(bytes: &[u8]) -> Vec<Icon<'_>> {
    let (Some(count), Some(list)) = (bytes.get(4..6), bytes.get(6..)) else {
        return Vec::new();
    };
    let count = usize::from(u16::from_le_bytes([count[0], count[1]]));
    // In the list, 0 stands for 256.
    let side = |v: u8| if v == 0 { 256 } else { u32::from(v) };
    list.as_chunks::<16>()
        .0
        .iter()
        .take(count)
        .filter_map(|entry| {
            let length = u32::from_le_bytes(*entry[8..].first_chunk()?) as usize;
            let start = u32::from_le_bytes(*entry[12..].first_chunk()?) as usize;
            Some(Icon {
                width: side(entry[0]),
                height: side(entry[1]),
                bits: u16::from_le_bytes([entry[6], entry[7]]),
                data: bytes.get(start..start.checked_add(length)?)?,
            })
        })
        .collect()
}

/// Puts the icons that suit `target` best first: the smallest that is large enough, then the
/// largest of those that are too small.
fn sorted(bytes: &[u8], target: Option<(u32, u32)>) -> Vec<Icon<'_>> {
    let (width, height) = target.unwrap_or((u32::MAX, u32::MAX));
    let mut icons = icons(bytes);
    icons.sort_by_key(|icon| {
        let area = i64::from(icon.width * icon.height);
        let small = icon.width < width || icon.height < height;
        let order = if small { -area } else { area };
        (small, order, std::cmp::Reverse(icon.bits))
    });
    icons
}

/// Wraps one icon in a file of its own, because the decoder cannot be told which one to take.
fn single(icon: &Icon) -> Result<Vec<u8>, Error> {
    let side = |at: usize| -> Option<i32> {
        Some(i32::from_le_bytes(*icon.data.get(at..)?.first_chunk()?))
    };
    let (Some(width), Some(height)) = (side(4), side(8)) else {
        return Err(broken("icon is cut off"));
    };
    // The stored height also counts the mask. The list in the file is often wrong about the
    // size and the decoder insists on it, so it is written from the image itself.
    let height = height / 2;
    if !(1..=256).contains(&width) || !(1..=256).contains(&height) {
        return Err(broken("icon has a wrong size"));
    }
    let mut file = vec![0, 0, 1, 0, 1, 0, width as u8, height as u8, 0, 0, 1, 0];
    file.extend_from_slice(&icon.bits.to_le_bytes());
    file.extend_from_slice(&(icon.data.len() as u32).to_le_bytes());
    file.extend_from_slice(&22_u32.to_le_bytes());
    file.extend_from_slice(icon.data);
    Ok(file)
}

/// The size of the largest icon.
pub fn size(bytes: &[u8]) -> Result<(u32, u32), Error> {
    let icons = sorted(bytes, None);
    let icon = icons.first().ok_or_else(|| broken("icon file is empty"))?;
    match crate::sniff(icon.data) {
        Some(crate::Format::Png) => png::size(icon.data),
        _ => Ok((icon.width, icon.height)),
    }
}

pub fn decode(bytes: &[u8], target: Option<(u32, u32)>, limits: &Limits) -> Result<Image, Error> {
    let mut last = broken("icon file is empty");
    // More than a few broken icons in one file means that the file is hostile.
    for icon in sorted(bytes, target).iter().take(8) {
        let result = match crate::sniff(icon.data) {
            Some(crate::Format::Png) => png::decode(icon.data, target, limits),
            _ => single(icon).and_then(|file| {
                let decoder = IcoDecoder::new(Cursor::new(file)).map_err(broken)?;
                shrink(decoder, target, limits)
            }),
        };
        match result {
            Ok(image) => return Ok(image),
            Err(error) => last = error,
        }
    }
    Err(last)
}
