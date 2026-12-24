use crate::Canvas;

/// A picture with large areas of one color. Neighbors of the same color are stored together,
/// so a drawing for the whole window needs some kilobytes instead of megabytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Flat {
    width: usize,
    height: usize,
    /// Color and length, row by row. No run continues in the next row.
    runs: Vec<(u32, u16)>,
}

impl Flat {
    /// `color` gives the pixels as `0x00RRGGBB`, row by row.
    pub fn new(width: usize, height: usize, mut color: impl FnMut(usize, usize) -> u32) -> Self {
        let mut runs: Vec<(u32, u16)> = Vec::new();
        for y in 0..height {
            let row = runs.len();
            for x in 0..width {
                let color = color(x, y);
                match runs[row..].last_mut() {
                    Some((last, length)) if *last == color && *length < u16::MAX => *length += 1,
                    _ => runs.push((color, 1)),
                }
            }
        }
        runs.shrink_to_fit();
        Self {
            width,
            height,
            runs,
        }
    }

    pub fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    /// Bytes in memory.
    pub fn bytes(&self) -> usize {
        self.runs.len() * size_of::<(u32, u16)>()
    }
}

impl Canvas<'_> {
    /// Draws a picture with its left upper corner at a position, which may be outside.
    pub fn flat(&mut self, flat: &Flat, left: i32, top: i32) {
        if flat.width == 0 {
            return;
        }
        let (mut x, mut y) = (0, 0);
        for (color, length) in &flat.runs {
            let length = usize::from(*length);
            let row = i64::from(top) + y as i64;
            if row >= self.height as i64 {
                return;
            }
            let inside = |x: usize| (i64::from(left) + x as i64).clamp(0, self.width as i64);
            let (from, to) = (inside(x) as usize, inside(x + length) as usize);
            if row >= 0 {
                let start = row as usize * self.width;
                self.pixels[start + from..start + to].fill(*color);
            }
            x += length;
            if x == flat.width {
                (x, y) = (0, y + 1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_partly_visible_pictures() {
        let flat = Flat::new(3, 2, |x, y| if x == 2 { 9 } else { y as u32 + 1 });
        assert_eq!((flat.size(), flat.runs.len()), ((3, 2), 4));
        let draw = |left, top| {
            let mut pixels = [0; 12];
            let mut canvas = Canvas {
                pixels: &mut pixels,
                width: 4,
                height: 3,
            };
            canvas.flat(&flat, left, top);
            pixels
        };
        assert_eq!(draw(0, 0), [1, 1, 9, 0, 2, 2, 9, 0, 0, 0, 0, 0]);
        assert_eq!(draw(-1, -1), [2, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(draw(2, 2), [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1]);
        assert_eq!(draw(-9, 0), [0; 12]);
        assert_eq!(draw(9, 9), [0; 12]);
    }
}
