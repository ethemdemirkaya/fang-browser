//! Names of colours, and the newer ways to write them.

use crate::parser::split;
use crate::value::{Color, number};

/// All names, sorted.
const NAMED: [(&str, u32); 148] = [
    ("aliceblue", 0xf0f8ff),
    ("antiquewhite", 0xfaebd7),
    ("aqua", 0x00ffff),
    ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff),
    ("beige", 0xf5f5dc),
    ("bisque", 0xffe4c4),
    ("black", 0x000000),
    ("blanchedalmond", 0xffebcd),
    ("blue", 0x0000ff),
    ("blueviolet", 0x8a2be2),
    ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887),
    ("cadetblue", 0x5f9ea0),
    ("chartreuse", 0x7fff00),
    ("chocolate", 0xd2691e),
    ("coral", 0xff7f50),
    ("cornflowerblue", 0x6495ed),
    ("cornsilk", 0xfff8dc),
    ("crimson", 0xdc143c),
    ("cyan", 0x00ffff),
    ("darkblue", 0x00008b),
    ("darkcyan", 0x008b8b),
    ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9),
    ("darkgreen", 0x006400),
    ("darkgrey", 0xa9a9a9),
    ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b),
    ("darkolivegreen", 0x556b2f),
    ("darkorange", 0xff8c00),
    ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000),
    ("darksalmon", 0xe9967a),
    ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f),
    ("darkslategrey", 0x2f4f4f),
    ("darkturquoise", 0x00ced1),
    ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493),
    ("deepskyblue", 0x00bfff),
    ("dimgray", 0x696969),
    ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff),
    ("firebrick", 0xb22222),
    ("floralwhite", 0xfffaf0),
    ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff),
    ("gainsboro", 0xdcdcdc),
    ("ghostwhite", 0xf8f8ff),
    ("gold", 0xffd700),
    ("goldenrod", 0xdaa520),
    ("gray", 0x808080),
    ("green", 0x008000),
    ("greenyellow", 0xadff2f),
    ("grey", 0x808080),
    ("honeydew", 0xf0fff0),
    ("hotpink", 0xff69b4),
    ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082),
    ("ivory", 0xfffff0),
    ("khaki", 0xf0e68c),
    ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00),
    ("lemonchiffon", 0xfffacd),
    ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080),
    ("lightcyan", 0xe0ffff),
    ("lightgoldenrodyellow", 0xfafad2),
    ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90),
    ("lightgrey", 0xd3d3d3),
    ("lightpink", 0xffb6c1),
    ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa),
    ("lightskyblue", 0x87cefa),
    ("lightslategray", 0x778899),
    ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de),
    ("lightyellow", 0xffffe0),
    ("lime", 0x00ff00),
    ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6),
    ("magenta", 0xff00ff),
    ("maroon", 0x800000),
    ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd),
    ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db),
    ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee),
    ("mediumspringgreen", 0x00fa9a),
    ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970),
    ("mintcream", 0xf5fffa),
    ("mistyrose", 0xffe4e1),
    ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead),
    ("navy", 0x000080),
    ("oldlace", 0xfdf5e6),
    ("olive", 0x808000),
    ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500),
    ("orangered", 0xff4500),
    ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa),
    ("palegreen", 0x98fb98),
    ("paleturquoise", 0xafeeee),
    ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5),
    ("peachpuff", 0xffdab9),
    ("peru", 0xcd853f),
    ("pink", 0xffc0cb),
    ("plum", 0xdda0dd),
    ("powderblue", 0xb0e0e6),
    ("purple", 0x800080),
    ("rebeccapurple", 0x663399),
    ("red", 0xff0000),
    ("rosybrown", 0xbc8f8f),
    ("royalblue", 0x4169e1),
    ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072),
    ("sandybrown", 0xf4a460),
    ("seagreen", 0x2e8b57),
    ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d),
    ("silver", 0xc0c0c0),
    ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd),
    ("slategray", 0x708090),
    ("slategrey", 0x708090),
    ("snow", 0xfffafa),
    ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4),
    ("tan", 0xd2b48c),
    ("teal", 0x008080),
    ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347),
    ("turquoise", 0x40e0d0),
    ("violet", 0xee82ee),
    ("wheat", 0xf5deb3),
    ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5),
    ("yellow", 0xffff00),
    ("yellowgreen", 0x9acd32),
];

pub(crate) fn named(name: &str) -> Option<Color> {
    let at = NAMED.binary_search_by_key(&name, |(name, _)| name).ok()?;
    Some(Color::rgb(NAMED[at].1))
}

type Three = [f32; 3];

/// A number, or a percentage of `whole`. `none` counts as 0.
fn part(text: &str, whole: f32) -> Option<f32> {
    match text.strip_suffix('%') {
        _ if text == "none" => Some(0.0),
        Some(percent) => Some(number(percent)? / 100.0 * whole),
        None => number(text),
    }
}

/// An angle in degrees.
fn angle(text: &str) -> Option<f32> {
    let units = [
        ("deg", 1.0),
        ("grad", 0.9),
        ("rad", 57.295_78),
        ("turn", 360.0),
    ];
    let found = units
        .iter()
        .find_map(|(unit, scale)| Some(number(text.strip_suffix(unit)?)? * scale));
    found.or_else(|| part(text, 0.0))
}

fn times(matrix: [Three; 3], v: Three) -> Three {
    matrix.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

/// From light to the numbers in a file.
fn encode(light: Three) -> Three {
    light.map(|x| {
        if x.abs() <= 0.003_130_8 {
            x * 12.92
        } else {
            (1.055 * x.abs().powf(1.0 / 2.4) - 0.055).copysign(x)
        }
    })
}

fn decode(rgb: Three) -> Three {
    rgb.map(|x| {
        if x.abs() <= 0.040_45 {
            x / 12.92
        } else {
            ((x.abs() + 0.055) / 1.055).powf(2.4).copysign(x)
        }
    })
}

fn from_oklab([l, a, b]: Three) -> Three {
    let l = l.clamp(0.0, 1.0);
    let cones = times(
        [
            [1.0, 0.396_337_78, 0.215_803_76],
            [1.0, -0.105_561_346, -0.063_854_17],
            [1.0, -0.089_484_18, -1.291_485_5],
        ],
        [l, a, b],
    );
    encode(times(
        [
            [4.076_741_7, -3.307_711_6, 0.230_969_94],
            [-1.268_438, 2.609_757_4, -0.341_319_4],
            [-0.004_196_086, -0.703_418_6, 1.707_614_7],
        ],
        cones.map(|x| x * x * x),
    ))
}

fn to_oklab(rgb: Three) -> Three {
    let cones = times(
        [
            [0.412_221_46, 0.536_332_55, 0.051_445_995],
            [0.211_903_5, 0.680_699_5, 0.107_396_96],
            [0.088_302_46, 0.281_718_85, 0.629_978_7],
        ],
        decode(rgb),
    );
    times(
        [
            [0.210_454_26, 0.793_617_8, -0.004_072_047],
            [1.977_998_5, -2.428_592_2, 0.450_593_7],
            [0.025_904_037, 0.782_771_77, -0.808_675_77],
        ],
        cones.map(f32::cbrt),
    )
}

fn from_lab([l, a, b]: Three) -> Three {
    let l = l.clamp(0.0, 100.0);
    let y = (l + 16.0) / 116.0;
    let back = |x: f32| {
        if x > 6.0 / 29.0 {
            x * x * x
        } else {
            (116.0 * x - 16.0) / 903.3
        }
    };
    let white = [0.964_3, 1.0, 0.825_1];
    let xyz = [y + a / 500.0, y, y - b / 200.0].map(back);
    encode(times(
        [
            [3.133_856, -1.616_866_7, -0.490_614_6],
            [-0.978_768_4, 1.916_141_5, 0.033_454],
            [0.071_945_3, -0.228_991_4, 1.405_242_7],
        ],
        [0, 1, 2].map(|at| xyz[at] * white[at]),
    ))
}

/// Turns a strength and an angle into the two axes of a colour space.
fn polar([l, strength, hue]: Three) -> Three {
    let (sin, cos) = hue.to_radians().sin_cos();
    [l, strength.max(0.0) * cos, strength.max(0.0) * sin]
}

fn from_hwb([hue, white, black]: Three) -> Three {
    let sum = white + black;
    if sum >= 1.0 {
        return [white / sum; 3];
    }
    [0.0, 8.0, 4.0].map(|offset| {
        let k = (offset + hue.rem_euclid(360.0) / 30.0) % 12.0;
        let pure = 0.5 - 0.5 * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        pure * (1.0 - sum) + white
    })
}

fn from_space(space: &str, v: Three) -> Option<Three> {
    Some(match space {
        "srgb" => v,
        "srgb-linear" => encode(v),
        "display-p3" => encode(times(
            [
                [1.224_940_2, -0.224_940_4, 0.0],
                [-0.042_056_9, 1.042_057_1, 0.0],
                [-0.019_637_6, -0.078_636_1, 1.098_273_5],
            ],
            decode(v),
        )),
        _ => return None,
    })
}

fn finish(rgb: Three, alpha: f32) -> Option<Color> {
    let byte = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    let known = rgb.iter().all(|x| x.is_finite()) && alpha.is_finite();
    known.then(|| Color {
        r: byte(rgb[0]),
        g: byte(rgb[1]),
        b: byte(rgb[2]),
        a: byte(alpha),
    })
}

/// Functions such as `oklch()`. Colours outside of what a screen shows are cut off.
pub(crate) fn function(name: &str, args: &str) -> Option<Color> {
    if name == "color-mix" {
        return mix(args);
    }
    let (args, alpha) = args.split_once('/').unwrap_or((args, "1"));
    let mut words = args.split_ascii_whitespace();
    let space = if name == "color" { words.next()? } else { "" };
    let words: Vec<&str> = words.collect();
    let [x, y, z] = words[..] else {
        return None;
    };
    let rgb = match name {
        "hwb" => from_hwb([angle(x)?, part(y, 1.0)?, part(z, 1.0)?]),
        "lab" => from_lab([part(x, 100.0)?, part(y, 125.0)?, part(z, 125.0)?]),
        "lch" => from_lab(polar([part(x, 100.0)?, part(y, 150.0)?, angle(z)?])),
        "oklab" => from_oklab([part(x, 1.0)?, part(y, 0.4)?, part(z, 0.4)?]),
        "oklch" => from_oklab(polar([part(x, 1.0)?, part(y, 0.4)?, angle(z)?])),
        "color" => from_space(space, [part(x, 1.0)?, part(y, 1.0)?, part(z, 1.0)?])?,
        _ => return None,
    };
    finish(rgb, part(alpha.trim(), 1.0)?)
}

/// `color-mix(in oklab, red 20%, blue)`. Spaces with angles are mixed like `oklab`.
fn mix(args: &str) -> Option<Color> {
    let parts = split(args, b',');
    let [space, first, second] = parts[..] else {
        return None;
    };
    let plain = space.trim().strip_prefix("in ")?.trim() == "srgb";
    let read = |text: &str| -> Option<(Color, Option<f32>)> {
        let text = text.trim();
        let share = |word: &str| Some(number(word.strip_suffix('%')?)? / 100.0);
        if let Some((color, last)) = text.rsplit_once(char::is_whitespace)
            && let Some(share) = share(last)
        {
            return Some((Color::parse(color)?, Some(share)));
        }
        if let Some((first, color)) = text.split_once(char::is_whitespace)
            && let Some(share) = share(first)
        {
            return Some((Color::parse(color)?, Some(share)));
        }
        Some((Color::parse(text)?, None))
    };
    let ((a, share_a), (b, share_b)) = (read(first)?, read(second)?);
    let (p, q) = match (share_a, share_b) {
        (None, None) => (0.5, 0.5),
        (Some(p), None) => (p, 1.0 - p),
        (None, Some(q)) => (1.0 - q, q),
        (Some(p), Some(q)) => (p, q),
    };
    let sum = p + q;
    if p < 0.0 || q < 0.0 || sum <= 0.0 {
        return None;
    }
    let (p, q) = (p / sum, q / sum);
    let open = |color: Color| {
        let rgb = [color.r, color.g, color.b].map(|x| f32::from(x) / 255.0);
        let place = if plain { rgb } else { to_oklab(rgb) };
        (place, f32::from(color.a) / 255.0)
    };
    let ((x, alpha_x), (y, alpha_y)) = (open(a), open(b));
    let alpha = alpha_x * p + alpha_y * q;
    if alpha <= 0.0 {
        return Some(Color::TRANSPARENT);
    }
    let both = [0, 1, 2].map(|at| (x[at] * alpha_x * p + y[at] * alpha_y * q) / alpha);
    let rgb = if plain { both } else { from_oklab(both) };
    finish(rgb, alpha * sum.min(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_sorted() {
        assert!(NAMED.is_sorted());
        assert_eq!(Color::parse("DarkOrange"), Some(Color::rgb(0xff8c00)));
        assert_eq!(Color::parse("windowtext"), None);
    }

    #[test]
    fn reads_new_functions() {
        let near = |text: &str, hex: u32| {
            let (a, b) = (Color::parse(text).expect(text), Color::rgb(hex));
            let far = |a: u8, b: u8| a.abs_diff(b) > 1;
            assert!(
                !far(a.r, b.r) && !far(a.g, b.g) && !far(a.b, b.b),
                "{text} {a:?}"
            );
            a.a
        };
        near("oklch(62.8% 0.2577 29.23)", 0xff0000);
        near("oklch(0.623 0.214 259.815deg)", 0x2b7fff);
        near("oklab(100% 0 0)", 0xffffff);
        near("lab(46.2775% -47.5621 48.5837)", 0x008000);
        near("lch(46.2775% 67.9892 134.3912)", 0x008000);
        near("lab(150% 0 0)", 0xffffff);
        near("hwb(120 0% 50%)", 0x008000);
        near("hwb(0.5turn 20% 80%)", 0x333333);
        near("color(srgb 1 0.5 none)", 0xff8000);
        near("color(display-p3 1 1 1)", 0xffffff);
        assert_eq!(near("oklch(0 0 0 / 50%)", 0), 128);
        near("color-mix(in srgb, red, blue)", 0x800080);
        near("color-mix(in srgb, white 25%, black)", 0x404040);
        assert_eq!(
            near("color-mix(in oklab, #008000 50%, transparent)", 0x008000),
            128
        );
        assert_eq!(near("color-mix(in srgb, red 20%, 20% red)", 0xff0000), 102);
        for text in [
            "oklch()",
            "lab(1 2)",
            "color(srgb 1 1)",
            "color(nope 1 1 1)",
            "hwb(a b c)",
            "color-mix(red, blue)",
            "color-mix(in srgb, red 0%, blue 0%)",
            "color-mix(in srgb, currentcolor, red)",
            "lab(1 2 3 4)",
            "oklch(from red l c h)",
        ] {
            assert_eq!(Color::parse(text), None, "{text}");
        }
        // Mixes inside mixes end somewhere.
        let deep = "color-mix(in srgb, red, ".repeat(3000);
        assert_eq!(Color::parse(&deep), None);
    }
}
