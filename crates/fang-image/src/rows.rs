//! Collects decoded rows into an image and shrinks them on the way.

use crate::{Error, Image, Limits, broken};

/// Takes source rows from top to bottom. Shrinks by averaging all source pixels that fall in
/// an output pixel, which needs only two output rows of working memory.
pub struct Rows {
    source: (u32, u32),
    size: (u32, u32),
    pixels: Vec<u8>,
    /// Source rows taken so far.
    taken: u32,
    /// Weighted sums of one source row, shrunk sideways.
    line: Vec<u32>,
    /// Weighted sums of the current output row.
    sums: Vec<u64>,
}

impl Rows {
    pub fn new(
        source: (u32, u32),
        target: Option<(u32, u32)>,
        limits: &Limits,
    ) -> Result<Self, Error> {
        limits.check_size(source)?;
        let size = match target {
            Some((width, height)) => (width.clamp(1, source.0), height.clamp(1, source.1)),
            None => source,
        };
        if u64::from(size.0) * u64::from(size.1) * 4 > limits.max_bytes as u64 {
            return Err(Error::TooLarge);
        }
        Ok(Self {
            source,
            size,
            pixels: Vec::new(),
            taken: 0,
            line: Vec::new(),
            sums: Vec::new(),
        })
    }

    /// Adds a row of grey, grey and alpha, RGB or RGBA pixels with plain (not premultiplied) alpha.
    pub fn push(&mut self, row: &[u8], channels: usize) -> Result<(), Error> {
        match channels {
            1 => self.push_pixels(row.iter().map(|&v| [v, v, v, 255])),
            2 => {
                let pixels = row.as_chunks().0.iter();
                self.push_pixels(pixels.map(|&[v, a]| premultiply(v, v, v, a)))
            }
            3 => {
                let pixels = row.as_chunks().0.iter();
                self.push_pixels(pixels.map(|&[r, g, b]| [r, g, b, 255]))
            }
            _ => {
                let pixels = row.as_chunks().0.iter();
                self.push_pixels(pixels.map(|&[r, g, b, a]| premultiply(r, g, b, a)))
            }
        }
    }

    fn push_pixels(&mut self, row: impl ExactSizeIterator<Item = [u8; 4]>) -> Result<(), Error> {
        if row.len() != self.source.0 as usize || self.taken >= self.source.1 {
            return Err(broken("row does not fit the image"));
        }
        // Reserved only now, so that a file with nothing but a large header costs nothing.
        if self.taken == 0 {
            let bytes = self.size.0 as usize * self.size.1 as usize * 4;
            self.pixels
                .try_reserve_exact(bytes)
                .map_err(|_| Error::TooLarge)?;
        }
        if self.size == self.source {
            self.pixels.extend(row.flatten());
            self.taken += 1;
            return Ok(());
        }
        self.shrink_sideways(row);
        self.shrink_down();
        self.taken += 1;
        Ok(())
    }

    /// Measures both sizes in units of `1 / (source * output)`, so that all weights are whole.
    fn shrink_sideways(&mut self, row: impl Iterator<Item = [u8; 4]>) {
        let (step, span) = (self.size.0, self.source.0);
        self.line.clear();
        self.line.resize(step as usize * 4, 0);
        // `room` is what is still missing from the current output pixel.
        let (mut at, mut room) = (0, span);
        for pixel in row {
            let first = step.min(room);
            let rest = step - first;
            for (sum, value) in self.line[at..at + 4].iter_mut().zip(pixel) {
                *sum += u32::from(value) * first;
            }
            room -= first;
            if room == 0 {
                at += 4;
                room = span - rest;
                if rest > 0 {
                    for (sum, value) in self.line[at..at + 4].iter_mut().zip(pixel) {
                        *sum += u32::from(value) * rest;
                    }
                }
            }
        }
    }

    fn shrink_down(&mut self) {
        let (step, span) = (u64::from(self.size.1), u64::from(self.source.1));
        self.sums.resize(self.line.len(), 0);
        let room = span - (u64::from(self.taken) * step) % span;
        let first = step.min(room);
        for (sum, value) in self.sums.iter_mut().zip(&self.line) {
            *sum += u64::from(*value) * first;
        }
        if first == room {
            self.finish_row();
            for (sum, value) in self.sums.iter_mut().zip(&self.line) {
                *sum = u64::from(*value) * (step - first);
            }
        }
    }

    fn finish_row(&mut self) {
        let weight = u64::from(self.source.0) * u64::from(self.source.1);
        let row = self
            .sums
            .iter()
            .map(|sum| ((sum + weight / 2) / weight) as u8);
        self.pixels.extend(row);
    }

    /// Returns the image. Missing rows stay transparent; no rows at all is an error.
    pub fn finish(mut self) -> Result<Image, Error> {
        if self.taken == 0 {
            return Err(broken("image has no pixel data"));
        }
        self.pixels
            .resize(self.size.0 as usize * self.size.1 as usize * 4, 0);
        Ok(Image {
            width: self.size.0,
            height: self.size.1,
            pixels: self.pixels,
            complete: self.taken == self.source.1,
        })
    }
}

fn premultiply(r: u8, g: u8, b: u8, a: u8) -> [u8; 4] {
    let mix = |v: u8| ((u32::from(v) * u32::from(a) + 127) / 255) as u8;
    [mix(r), mix(g), mix(b), a]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shrink(source: (u32, u32), target: (u32, u32), value: impl Fn(u32, u32) -> u8) -> Vec<u8> {
        let mut rows = Rows::new(source, Some(target), &Limits::default()).unwrap();
        for y in 0..source.1 {
            let row: Vec<u8> = (0..source.0).map(|x| value(x, y)).collect();
            rows.push(&row, 1).unwrap();
        }
        let image = rows.finish().unwrap();
        assert_eq!((image.width, image.height), target);
        assert!(image.complete);
        image
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| p[0])
            .collect()
    }

    #[test]
    fn averages_source_pixels() {
        assert_eq!(shrink((4, 2), (2, 1), |x, _| (x * 40) as u8), [20, 100]);
        // Three pixels into two: the middle one is shared.
        assert_eq!(shrink((3, 1), (2, 1), |x, _| (x * 90) as u8), [30, 150]);
        assert_eq!(shrink((1, 3), (1, 2), |_, y| (y * 90) as u8), [30, 150]);
    }

    #[test]
    fn keeps_flat_colour_at_every_size() {
        for size in 1..=23 {
            let pixels = shrink((23, 23), (size, size), |_, _| 255);
            assert!(pixels.iter().all(|v| *v == 255), "{size}");
        }
    }

    #[test]
    fn never_enlarges() {
        let rows = Rows::new((4, 4), Some((100, 2)), &Limits::default()).unwrap();
        assert_eq!(rows.size, (4, 2));
    }
}
