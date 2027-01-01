use crate::{Error, Image, Limits, Rows, broken};
use zune_core::bytestream::ZCursor;
use zune_core::colorspace::ColorSpace;
use zune_core::options::DecoderOptions;
use zune_jpeg::{JpegDecoder, ScanlineReadStatus};

type Decoder<'a> = JpegDecoder<ZCursor<&'a [u8]>>;

/// Rows asked for at once. The decoder works in stripes of 8 or 16 rows anyway.
const ROWS: usize = 16;

/// Reads the headers. This reserves nothing for pixels, so the size is checked by the callers.
fn open(bytes: &[u8]) -> Result<Decoder<'_>, Error> {
    let options = DecoderOptions::default()
        .set_strict_mode(false)
        .set_max_width(usize::from(u16::MAX))
        .set_max_height(usize::from(u16::MAX))
        .jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder.decode_headers().map_err(broken)?;
    Ok(decoder)
}

fn stored_size(decoder: &Decoder) -> Result<(u32, u32), Error> {
    let (width, height) = decoder
        .dimensions()
        .ok_or_else(|| broken("JPEG has no size"))?;
    // JPEG sizes are 16-bit, so this never cuts anything off.
    Ok((width as u32, height as u32))
}

pub fn size(bytes: &[u8]) -> Result<(u32, u32), Error> {
    let decoder = open(bytes)?;
    let (width, height) = stored_size(&decoder)?;
    Ok(match orientation(&decoder) {
        5..=8 => (height, width),
        _ => (width, height),
    })
}

pub fn decode(bytes: &[u8], target: Option<(u32, u32)>, limits: &Limits) -> Result<Image, Error> {
    let mut decoder = open(bytes)?;
    let size = stored_size(&decoder)?;
    let orientation = orientation(&decoder);
    let target = match target {
        Some((width, height)) if orientation >= 5 => Some((height, width)),
        other => other,
    };
    let mut rows = Rows::new(size, target, limits)?;
    let progressive = decoder.buffers_all_coefficients() == Some(true);
    if progressive && coefficient_bytes(&mut decoder, size) > limits.max_bytes as u64 {
        return Err(Error::TooLarge);
    }

    let stride = size.0 as usize * 3;
    let mut stripe = vec![0; stride * ROWS];
    let mut taken = 0;
    let mut session = decoder.scanline_output();
    while let Ok(ScanlineReadStatus::RowsProcessed { rows: count @ 1.. }) =
        session.read_scanlines(&mut stripe, stride)
    {
        for row in stripe.chunks_exact(stride).take(count) {
            rows.push(row, 3)?;
        }
        taken += count;
    }
    drop(session);
    if taken > 0 || !progressive {
        return Ok(rotate(rows.finish()?, orientation));
    }

    // A progressive image that was cut off gives no final rows. Take what there is.
    let mut decoder = open(bytes)?;
    let mut buffer = limits.buffer(size, 3)?;
    decoder.decode_into(&mut buffer).map_err(broken)?;
    for row in buffer.chunks_exact(stride) {
        rows.push(row, 3)?;
    }
    let mut image = rows.finish()?;
    image.complete = false;
    Ok(rotate(image, orientation))
}

/// A photo that other programs can show as it is.
pub struct Photo {
    pub width: u32,
    pub height: u32,
    /// One channel instead of three.
    pub gray: bool,
    pub bytes: Vec<u8>,
}

/// The file without everything that does not belong to the pixels, such as the place where a
/// photo was taken. `None` if it is no whole and upright JPEG file of a common kind.
pub fn photo(bytes: &[u8]) -> Option<Photo> {
    let turned = open(bytes).ok().map(|decoder| orientation(&decoder))?;
    if turned != 1 || !bytes.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut out = Photo {
        width: 0,
        height: 0,
        gray: false,
        bytes: vec![0xff, 0xd8],
    };
    let mut at = 2;
    loop {
        // Any number of these may stand before a marker.
        while *bytes.get(at)? == 0xff && *bytes.get(at + 1)? == 0xff {
            at += 1;
        }
        let kind = match bytes.get(at..at + 2)? {
            [0xff, 0xd9] => break,
            [0xff, kind @ (0xc0..=0xcf | 0xda..=0xfe)] => *kind,
            _ => return None,
        };
        let length = usize::from(u16::from_be_bytes(*bytes.get(at + 2..)?.first_chunk()?));
        let part = bytes.get(at..at + 2 + length.max(2))?;
        at += part.len();
        match kind {
            0xc0..=0xc2 if out.width == 0 => {
                let [8, high, low, left, right, channels @ (1 | 3)] = *part.get(4..10)? else {
                    return None;
                };
                out.height = u16::from_be_bytes([high, low]).into();
                out.width = u16::from_be_bytes([left, right]).into();
                out.gray = channels == 1;
            }
            // Tables.
            0xc4 | 0xdb | 0xda | 0xdd => {}
            // How the colours are stored.
            0xee if part.get(4..9) == Some(b"Adobe") => {}
            0xe0..=0xef | 0xfe => continue,
            _ => return None,
        }
        out.bytes.extend_from_slice(part);
        if kind == 0xda {
            let is_end = |two: &[u8]| two[0] == 0xff && !matches!(two[1], 0 | 0xd0..=0xd7);
            let count = bytes[at..].windows(2).position(is_end)?;
            out.bytes.extend_from_slice(&bytes[at..at + count]);
            at += count;
        }
    }
    out.bytes.extend([0xff, 0xd9]);
    (out.width > 0 && out.height > 0).then_some(out)
}

/// Memory for the 16-bit values that a progressive image keeps until its last scan.
fn coefficient_bytes(decoder: &mut Decoder, (width, height): (u32, u32)) -> u64 {
    match decoder.raw_output().layout() {
        Some(planes) => planes.iter().map(|plane| plane.byte_size as u64 * 2).sum(),
        None => u64::from(width) * u64::from(height) * 8,
    }
}

/// The rotation that cameras store beside the pixels, from 1 (none) to 8.
fn orientation(decoder: &Decoder) -> u16 {
    decoder
        .exif()
        .and_then(|exif| exif_orientation(exif))
        .filter(|value| (1..=8).contains(value))
        .unwrap_or(1)
}

fn exif_orientation(exif: &[u8]) -> Option<u16> {
    const ORIENTATION: u16 = 0x0112;
    let little = match exif.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let short = |at: usize| {
        let bytes = exif.get(at..)?.first_chunk()?;
        Some(if little {
            u16::from_le_bytes(*bytes)
        } else {
            u16::from_be_bytes(*bytes)
        })
    };
    let bytes = exif.get(4..)?.first_chunk()?;
    let list = if little {
        u32::from_le_bytes(*bytes)
    } else {
        u32::from_be_bytes(*bytes)
    } as usize;
    let entries = usize::from(short(list)?);
    (0..entries)
        .map(|index| list + 2 + index * 12)
        .take_while(|entry| *entry < exif.len())
        .find(|entry| short(*entry) == Some(ORIENTATION))
        .and_then(|entry| short(entry + 8))
}

fn rotate(image: Image, orientation: u16) -> Image {
    if orientation <= 1 {
        return image;
    }
    let (width, height) = (image.width as usize, image.height as usize);
    let (new_width, new_height) = if orientation >= 5 {
        (height, width)
    } else {
        (width, height)
    };
    let mut pixels = Vec::with_capacity(image.pixels.len());
    for y in 0..new_height {
        for x in 0..new_width {
            // Where the pixel at x, y of the turned image comes from.
            let (from_x, from_y) = match orientation {
                2 => (width - 1 - x, y),
                3 => (width - 1 - x, height - 1 - y),
                4 => (x, height - 1 - y),
                5 => (y, x),
                6 => (y, height - 1 - x),
                7 => (width - 1 - y, height - 1 - x),
                _ => (width - 1 - y, x),
            };
            let at = (from_y * width + from_x) * 4;
            pixels.extend_from_slice(&image.pixels[at..at + 4]);
        }
    }
    Image {
        width: new_width as u32,
        height: new_height as u32,
        pixels,
        complete: image.complete,
    }
}
