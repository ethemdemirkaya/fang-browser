use crate::{Error, Image, Limits, Rows, broken};
use png::{ColorType, Decoder, Transformations};
use std::io::Cursor;

/// The header is always the first chunk, so the size has a fixed place.
pub fn size(bytes: &[u8]) -> Result<(u32, u32), Error> {
    let Some((b"IHDR", rest)) = bytes.get(12..).and_then(|b| b.split_first_chunk()) else {
        return Err(broken("PNG has no header"));
    };
    match rest {
        [a, b, c, d, e, f, g, h, ..] => Ok((
            u32::from_be_bytes([*a, *b, *c, *d]),
            u32::from_be_bytes([*e, *f, *g, *h]),
        )),
        _ => Err(broken("PNG header is cut off")),
    }
}

/// Decodes the still image. The animation of an APNG file is not played.
pub fn decode(bytes: &[u8], target: Option<(u32, u32)>, limits: &Limits) -> Result<Image, Error> {
    let size = size(bytes)?;
    let mut rows = Rows::new(size, target, limits)?;
    let memory = png::Limits {
        bytes: limits.max_bytes,
    };
    let mut decoder = Decoder::new_with_limits(Cursor::new(bytes), memory);
    decoder.set_transformations(Transformations::normalize_to_color8());
    // Text and colour profiles are not used and can be compressed bombs.
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    let mut reader = decoder.read_info().map_err(broken)?;
    let channels = match reader.output_color_type().0 {
        ColorType::Grayscale => 1,
        ColorType::GrayscaleAlpha => 2,
        ColorType::Rgb => 3,
        ColorType::Rgba => 4,
        ColorType::Indexed => return Err(broken("PNG palette was not expanded")),
    };
    if !reader.info().interlaced {
        // Damaged data ends the image early; the rows before it are still shown.
        while let Ok(Some(row)) = reader.next_row() {
            rows.push(row.data(), channels)?;
        }
        return rows.finish();
    }

    let mut buffer = limits.buffer(size, channels)?;
    if reader.output_buffer_size() != Some(buffer.len()) {
        return Err(broken("PNG has an unexpected size"));
    }
    let result = reader.next_frame(&mut buffer);
    if let Err(error) = &result
        && buffer.iter().all(|byte| *byte == 0)
    {
        return Err(broken(error));
    }
    for row in buffer.chunks_exact(size.0 as usize * channels) {
        rows.push(row, channels)?;
    }
    let mut image = rows.finish()?;
    image.complete = result.is_ok();
    Ok(image)
}
