use crate::{Error, Image, Limits, Rows, broken};
use image_webp::WebPDecoder;
use std::io::{BufRead, Cursor, Seek};

pub fn size(bytes: &[u8]) -> Result<(u32, u32), Error> {
    let decoder = WebPDecoder::new(Cursor::new(bytes)).map_err(broken)?;
    Ok(decoder.dimensions())
}

/// Opens the file and checks everything that decides how much memory decoding takes.
pub fn open<T: AsRef<[u8]>>(bytes: T, limits: &Limits) -> Result<WebPDecoder<Cursor<T>>, Error>
where
    Cursor<T>: BufRead + Seek,
{
    let inner = largest_frame(bytes.as_ref());
    let mut decoder = WebPDecoder::new(Cursor::new(bytes)).map_err(broken)?;
    let (width, height) = decoder.dimensions();
    limits.check_size((width, height))?;
    // The decoder reserves memory for the size in the inner frame before comparing it with
    // the size of the whole image, so a file can lie about it.
    if inner.0 > width || inner.1 > height {
        return Err(broken("WebP frame is larger than the image"));
    }
    decoder.set_memory_limit(limits.max_bytes);
    Ok(decoder)
}

pub fn decode(bytes: &[u8], target: Option<(u32, u32)>, limits: &Limits) -> Result<Image, Error> {
    let mut decoder = open(bytes, limits)?;
    let size = decoder.dimensions();
    let mut rows = Rows::new(size, target, limits)?;
    let channels = if decoder.has_alpha() { 4 } else { 3 };
    let mut buffer = limits.buffer(size, channels)?;
    decoder.read_image(&mut buffer).map_err(broken)?;
    drop(decoder);
    for row in buffer.chunks_exact(size.0 as usize * channels) {
        rows.push(row, channels)?;
    }
    rows.finish()
}

/// Largest width and height in the headers of the lossy frames.
fn largest_frame(bytes: &[u8]) -> (u32, u32) {
    let mut largest = (0, 0);
    let mut at = 12;
    while let Some((name, rest)) = bytes.get(at..).and_then(|b| b.split_first_chunk::<4>()) {
        let Some((length, body)) = rest.split_first_chunk::<4>() else {
            break;
        };
        match name {
            // An animation frame: 16 bytes of its own, then chunks like those outside.
            b"ANMF" => {
                at += 8 + 16;
                continue;
            }
            b"VP8 " => {
                if let Some(&[a, b, c, d]) = body.get(6..10) {
                    let width = u32::from(u16::from_le_bytes([a, b]) & 0x3fff);
                    let height = u32::from(u16::from_le_bytes([c, d]) & 0x3fff);
                    largest = (largest.0.max(width), largest.1.max(height));
                }
            }
            _ => {}
        }
        // Chunks are padded to an even length.
        let length = u32::from_le_bytes(*length) as usize;
        at = at
            .saturating_add(8)
            .saturating_add(length)
            .saturating_add(length % 2);
    }
    largest
}
