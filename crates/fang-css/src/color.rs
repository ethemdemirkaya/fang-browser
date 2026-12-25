//! Colours in other colour spaces, such as `oklch()`, and `color-mix()`.

use crate::parser::split;
use crate::style::words;
use crate::value::{Color, number};

/// `name` and the text inside its brackets, in small letters.
pub(crate) fn parse(name: &str, args: &str) -> Option<Color> {
    if name == "color-mix" {
        return mix(args);
    }
    let (channels, alpha) = args.split_once('/').unwrap_or((args, "1"));
    let mut channels = words(channels);
    let space = if name == "color" {
        (!channels.is_empty()).then(|| channels.remove(0))?
    } else {
        name
    };
    let [a, b, c] = channels[..] else {
        return None;
    };
    // `full` is what 100% means.
    let value = |text: &str, full: f32| match text.strip_suffix('%') {
        _ if text == "none" => Some(0.0),
        Some(percent) => Some(number(percent)? / 100.0 * full),
        None => number(text),
    };
    let polar = |chroma: f32, hue: &str| {
        let (sin, cos) = value(hue.trim_end_matches("deg"), 360.0)?
            .to_radians()
            .sin_cos();
        Some((chroma * cos, chroma * sin))
    };
    let linear = match space {
        "oklab" => oklab(value(a, 1.0)?, value(b, 0.4)?, value(c, 0.4)?),
        "oklch" => {
            let (x, y) = polar(value(b, 0.4)?, c)?;
            oklab(value(a, 1.0)?, x, y)
        }
        "lab" => lab(value(a, 100.0)?, value(b, 125.0)?, value(c, 125.0)?),
        "lch" => {
            let (x, y) = polar(value(b, 150.0)?, c)?;
            lab(value(a, 100.0)?, x, y)
        }
        "hwb" => {
            let (white, black) = (value(b, 1.0)?, value(c, 1.0)?);
            let pure = Color::parse(&format!("hsl({a} 100% 50%)"))?;
            let sum = (white + black).max(1.0);
            let part = |channel: u8| {
                let rest = 1.0 - (white + black) / sum;
                f32::from(channel) / 255.0 * rest + white / sum
            };
            return Some(color(
                [pure.r, pure.g, pure.b].map(part),
                value(alpha.trim(), 1.0)?,
            ));
        }
        "srgb" | "display-p3" => {
            let channels = [value(a, 1.0)?, value(b, 1.0)?, value(c, 1.0)?];
            return Some(color(channels, value(alpha.trim(), 1.0)?));
        }
        "srgb-linear" => [value(a, 1.0)?, value(b, 1.0)?, value(c, 1.0)?],
        _ => return None,
    };
    let bright = |part: f32| {
        if part <= 0.003_130_8 {
            part * 12.92
        } else {
            1.055 * part.powf(1.0 / 2.4) - 0.055
        }
    };
    Some(color(linear.map(bright), value(alpha.trim(), 1.0)?))
}

/// From parts between 0 and 1.
fn color([r, g, b]: [f32; 3], alpha: f32) -> Color {
    let byte = |part: f32| (part * 255.0).round() as u8;
    Color {
        r: byte(r),
        g: byte(g),
        b: byte(b),
        a: byte(alpha),
    }
}

/// Light of the three screen colours.
fn oklab(light: f32, a: f32, b: f32) -> [f32; 3] {
    let l = (light + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m = (light - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s = (light - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    [
        4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
        -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s,
        -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
    ]
}

fn lab(light: f32, a: f32, b: f32) -> [f32; 3] {
    let y = (light + 16.0) / 116.0;
    let open = |part: f32| {
        if part > 6.0 / 29.0 {
            part.powi(3)
        } else {
            (116.0 * part - 16.0) / 903.3
        }
    };
    // The white of D50.
    let (x, y, z) = (
        0.964_22 * open(y + a / 500.0),
        open(y),
        0.825_21 * open(y - b / 200.0),
    );
    [
        3.133_856 * x - 1.616_866_7 * y - 0.490_614_6 * z,
        -0.978_768_4 * x + 1.916_141_5 * y + 0.033_454 * z,
        0.071_945_3 * x - 0.228_991_4 * y + 1.405_242_7 * z,
    ]
}

/// `in srgb, red 30%, blue`. The colour space is ignored.
fn mix(args: &str) -> Option<Color> {
    let parts = split(args, b',');
    let [space, first, second] = parts[..] else {
        return None;
    };
    if !space.trim_start().starts_with("in ") {
        return None;
    }
    let part = |text: &str| {
        let words = words(text);
        let share = words
            .iter()
            .find_map(|word| number(word.strip_suffix('%')?));
        let color = words.iter().find_map(|word| Color::parse(word))?;
        Some((color, share.map(|share| (share / 100.0).clamp(0.0, 1.0))))
    };
    let ((first, a), (second, b)) = (part(first)?, part(second)?);
    let (a, b) = match (a, b) {
        (None, None) => (0.5, 0.5),
        (Some(a), None) => (a, 1.0 - a),
        (None, Some(b)) => (1.0 - b, b),
        (Some(a), Some(b)) => (a, b),
    };
    let sum = a + b;
    if sum <= 0.0 {
        return None;
    }
    let alphas = (f32::from(first.a) * a / sum, f32::from(second.a) * b / sum);
    let alpha = alphas.0 + alphas.1;
    let channel = |one: u8, two: u8| {
        let light = f32::from(one) * alphas.0 + f32::from(two) * alphas.1;
        light / alpha.max(f32::EPSILON) / 255.0
    };
    Some(color(
        [
            channel(first.r, second.r),
            channel(first.g, second.g),
            channel(first.b, second.b),
        ],
        // Shares below 100% leave the rest transparent.
        alpha * sum.min(1.0) / 255.0,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_other_colour_spaces() {
        let near = |text: &str, wanted: u32| {
            let (found, wanted) = (Color::parse(text).unwrap(), Color::rgb(wanted));
            let close = |a: u8, b: u8| a.abs_diff(b) <= 2;
            let same = close(found.r, wanted.r) && close(found.g, wanted.g);
            assert!(same && close(found.b, wanted.b), "{text}: {found:?}");
        };
        near("oklch(62.8% 0.2577 29.23deg)", 0xff0000);
        near("oklab(1 0 0)", 0xffffff);
        near("lab(54.29% 80.8 69.89)", 0xff0000);
        near("lch(100% 0 none)", 0xffffff);
        near("color(srgb 1 0.5 0)", 0xff8000);
        near("hwb(120 0% 0%)", 0xff00);
        near("color-mix(in srgb, red, blue)", 0x800080);
        near(
            "color-mix(in oklab, #fff 25%, color-mix(in srgb, #000, #000))",
            0x404040,
        );
        let half = Color::parse("color-mix(in oklab, red 50%, transparent)").unwrap();
        assert_eq!((half.r, half.a), (255, 128));
        assert_eq!(Color::parse("oklch(0 0 0 / 50%)").unwrap().a, 128);
        for bad in [
            "oklch()",
            "color()",
            "color(x 1 1 1)",
            "color-mix(red, blue)",
            "lab(ğ 1 1)",
        ] {
            assert_eq!(Color::parse(bad), None, "{bad}");
        }
        let deep = "color-mix(in srgb, red, ".repeat(5000);
        assert_eq!(
            Color::parse(&format!("{deep}red{}", ")".repeat(5000))),
            None
        );
    }
}
