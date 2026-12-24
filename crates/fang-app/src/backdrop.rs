//! The drawings of the browser itself: backgrounds of the new tab page and the logo.

use fang_css::Color;
use fang_paint::Flat;

/// Few colors and indexed, so all of them together are small.
const PICTURES: [&[u8]; 5] = [
    include_bytes!("../../../assets/start/1.png"),
    include_bytes!("../../../assets/start/2.png"),
    include_bytes!("../../../assets/start/3.png"),
    include_bytes!("../../../assets/start/4.png"),
    include_bytes!("../../../assets/start/5.png"),
];
pub const COUNT: usize = PICTURES.len();
const LOGO: &[u8] = include_bytes!("../../../assets/brand/icon.png");

struct Pixels {
    width: usize,
    height: usize,
    /// Index into `palette` for every pixel.
    indexes: Vec<u8>,
    palette: Vec<[u8; 3]>,
}

fn read(file: &[u8]) -> Option<Pixels> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(file));
    decoder.set_transformations(png::Transformations::IDENTITY);
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    let palette = info.palette.as_ref()?.as_chunks::<3>().0.iter();
    let palette = palette.copied().collect();
    let bits = info.bit_depth as usize;
    let (width, height) = (info.width as usize, info.height as usize);
    let mut data = vec![0; reader.output_buffer_size()?];
    let line = reader.next_frame(&mut data).ok()?.line_size;
    let mut indexes = Vec::with_capacity(width * height);
    for row in data.chunks_exact(line).take(height) {
        indexes.extend((0..width).map(|x| {
            let shift = 8 - bits - (x * bits) % 8;
            let mask = ((1u16 << bits) - 1) as u8;
            (row[x * bits / 8] >> shift) & mask
        }));
    }
    Some(Pixels {
        width,
        height,
        indexes,
        palette,
    })
}

/// A background that covers this size. The ground of the drawings is at their lower edge, so
/// if something has to be cut off, it is the sky.
pub fn background(number: usize, width: usize, height: usize) -> Flat {
    let Some(pixels) = PICTURES.get(number).and_then(|file| read(file)) else {
        return Flat::default();
    };
    if width == 0 || height == 0 {
        return Flat::default();
    }
    let step = (pixels.width as f32 / width as f32).min(pixels.height as f32 / height as f32);
    let left = (pixels.width as f32 - step * width as f32) / 2.0;
    let top = pixels.height as f32 - step * height as f32;
    // Every pixel is the mean of a grid of samples, which gives smooth edges.
    let grid = (step.ceil() as usize + 1).clamp(2, 14);
    let places = |start: f32, count: usize, end: usize| -> Vec<usize> {
        (0..count * grid)
            .map(|at| start + step * (at as f32 + 0.5) / grid as f32)
            .map(|at| (at.max(0.0) as usize).min(end - 1))
            .collect()
    };
    let columns = places(left, width, pixels.width);
    let rows = places(top, height, pixels.height);
    let rgb = |index: u8| pixels.palette.get(usize::from(index)).copied();
    Flat::new(width, height, |x, y| {
        let columns = &columns[x * grid..][..grid];
        let mut sum = [0; 3];
        let first = pixels.indexes[rows[y * grid] * pixels.width + columns[0]];
        let mut same = true;
        for row in &rows[y * grid..][..grid] {
            for column in columns {
                let index = pixels.indexes[row * pixels.width + column];
                same &= index == first;
                for (sum, part) in sum.iter_mut().zip(rgb(index).unwrap_or_default()) {
                    *sum += u32::from(part);
                }
            }
        }
        if same {
            return pack(rgb(first).unwrap_or_default());
        }
        pack(sum.map(|sum| (sum / (grid * grid) as u32) as u8))
    })
}

fn pack([r, g, b]: [u8; 3]) -> u32 {
    u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
}

/// The logo in this size on a plain ground.
pub fn logo(size: usize, ground: Color) -> Flat {
    let image = fang_image::decode(
        LOGO,
        Some((size as u32, size as u32)),
        &fang_image::Limits::default(),
    );
    let Ok(image) = image else {
        return Flat::default();
    };
    let ground = [ground.r, ground.g, ground.b];
    Flat::new(image.width as usize, image.height as usize, |x, y| {
        let at = (y * image.width as usize + x) * 4;
        let Some([r, g, b, a]) = image.pixels.get(at..at + 4) else {
            return pack(ground);
        };
        let mix = |new: u8, old: u8| {
            // The new color is already multiplied with its opacity.
            let rest = u32::from(old) * (255 - u32::from(*a)) / 255;
            (u32::from(new) + rest).min(255) as u8
        };
        pack([mix(*r, ground[0]), mix(*g, ground[1]), mix(*b, ground[2])])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fang_paint::Canvas;

    #[test]
    fn covers_every_size_with_little_memory() {
        for number in 0..COUNT {
            for (width, height) in [(1, 1), (152, 86), (300, 900), (1920, 1000)] {
                let flat = background(number, width, height);
                assert_eq!(flat.size(), (width, height));
                assert!(flat.bytes() < 700 << 10, "{number}: {}", flat.bytes());
            }
        }
        assert_eq!(background(COUNT, 10, 10), Flat::default());
        assert_eq!(background(0, 0, 10), Flat::default());
    }

    #[test]
    fn keeps_the_ground_of_the_drawing() {
        let (width, height) = (400, 100);
        let mut pixels = vec![0; width * height];
        let mut canvas = Canvas {
            pixels: &mut pixels,
            width,
            height,
        };
        canvas.flat(&background(0, width, height), 0, 0);
        // The red hill of the first drawing.
        assert_eq!(pixels[width * height - width / 2], 0xe5_432d);
    }
}
