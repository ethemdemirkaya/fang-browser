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
