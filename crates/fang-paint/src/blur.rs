//! Makes pictures less sharp.

/// Three passes with an average of the neighbours look almost like a bell curve. `radius` is the
/// standard deviation in pixels. The time does not depend on it.
pub(crate) fn blur(data: &mut [u8], width: usize, channels: usize, radius: f32) {
    if width == 0 || radius < 0.3 {
        return;
    }
    let height = data.len() / (width * channels);
    let ideal = (12.0 * radius * radius / 3.0 + 1.0).sqrt();
    let side = ((ideal - 1.0) / 2.0).round().max(1.0) as usize;
    let mut line = vec![0; width.max(height)];
    for channel in 0..channels {
        for y in 0..height {
            let start = y * width * channels + channel;
            for _ in 0..3 {
                average(data, &mut line, (start, channels, width), side);
            }
        }
        for x in 0..width {
            let start = x * channels + channel;
            for _ in 0..3 {
                average(data, &mut line, (start, width * channels, height), side);
            }
        }
    }
}

/// Replaces each value by the average of itself and `side` neighbours on both sides. Outside
/// there is nothing.
fn average(
    data: &mut [u8],
    line: &mut [u8],
    (start, step, count): (usize, usize, usize),
    side: usize,
) {
    for (at, value) in line[..count].iter_mut().enumerate() {
        *value = data[start + at * step];
    }
    let line = &line[..count];
    let whole = (2 * side + 1) as u32;
    let mut sum: u32 = line.iter().take(side).map(|value| u32::from(*value)).sum();
    for at in 0..count {
        if let Some(next) = line.get(at + side) {
            sum += u32::from(*next);
        }
        data[start + at * step] = ((sum + whole / 2) / whole) as u8;
        if at >= side {
            sum -= u32::from(line[at - side]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spreads_light_evenly() {
        let mut data = vec![0; 21 * 21];
        data[10 * 21 + 10] = 255;
        data[10 * 21 + 9] = 255;
        let mut wide = vec![255; 8];
        blur(&mut data, 21, 1, 1.0);
        assert!(data[10 * 21 + 10] < 120 && data[10 * 21 + 10] > data[10 * 21 + 12]);
        assert_eq!(data[10 * 21 + 10], data[10 * 21 + 9]);
        assert_eq!(data[0], 0);
        blur(&mut wide, 2, 4, 0.0);
        assert_eq!(wide, [255; 8]);
        blur(&mut wide, 2, 4, 1000.0);
        assert!(wide.iter().all(|value| *value < 10));
        blur(&mut [], 0, 4, 5.0);
    }
}
