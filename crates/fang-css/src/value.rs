#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

const NAMED: &[(&str, u32)] = &[
    ("black", 0x000000),
    ("white", 0xffffff),
    ("red", 0xff0000),
    ("green", 0x008000),
    ("blue", 0x0000ff),
    ("gray", 0x808080),
    ("grey", 0x808080),
    ("silver", 0xc0c0c0),
    ("maroon", 0x800000),
    ("yellow", 0xffff00),
    ("olive", 0x808000),
    ("lime", 0x00ff00),
    ("aqua", 0x00ffff),
    ("cyan", 0x00ffff),
    ("teal", 0x008080),
    ("navy", 0x000080),
    ("fuchsia", 0xff00ff),
    ("magenta", 0xff00ff),
    ("purple", 0x800080),
    ("orange", 0xffa500),
    ("pink", 0xffc0cb),
    ("brown", 0xa52a2a),
    ("gold", 0xffd700),
    ("lightgray", 0xd3d3d3),
    ("lightgrey", 0xd3d3d3),
    ("darkgray", 0xa9a9a9),
    ("darkgrey", 0xa9a9a9),
    ("whitesmoke", 0xf5f5f5),
    ("lightblue", 0xadd8e6),
    ("steelblue", 0x4682b4),
    ("tomato", 0xff6347),
    ("rebeccapurple", 0x663399),
];

impl Color {
    pub const BLACK: Self = Self::rgb(0);
    pub const WHITE: Self = Self::rgb(0xffffff);
    pub const TRANSPARENT: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };

    pub const fn rgb(hex: u32) -> Self {
        Self {
            r: (hex >> 16) as u8,
            g: (hex >> 8) as u8,
            b: hex as u8,
            a: 255,
        }
    }

    /// Parses a colour. `currentcolor` and unknown syntax return `None`.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().to_ascii_lowercase();
        if let Some(hex) = text.strip_prefix('#') {
            return Self::hex(hex);
        }
        if text == "transparent" {
            return Some(Self::TRANSPARENT);
        }
        if let Some((name, args)) = text.split_once('(') {
            if name == "light-dark" {
                // There is no dark mode yet, so the first colour always applies.
                let args = args.strip_suffix(')')?;
                let mut depth = 0;
                let mut light = args.split(|c: char| {
                    depth += i32::from(c == '(') - i32::from(c == ')');
                    depth == 0 && c == ','
                });
                return Self::parse(light.next()?);
            }
            if name != "rgb" && name != "rgba" {
                return None;
            }
            return Self::channels(args.strip_suffix(')')?);
        }
        let (_, hex) = NAMED.iter().find(|(name, _)| *name == text)?;
        Some(Self::rgb(*hex))
    }

    fn hex(hex: &str) -> Option<Self> {
        let digits: Vec<u8> = hex
            .chars()
            .map(|c| c.to_digit(16).map(|d| d as u8))
            .collect::<Option<_>>()?;
        let part = |i: usize| match digits.len() {
            3 | 4 => digits.get(i).map(|d| d * 17),
            6 | 8 => Some(digits.get(i * 2)? * 16 + digits.get(i * 2 + 1)?),
            _ => None,
        };
        Some(Self {
            r: part(0)?,
            g: part(1)?,
            b: part(2)?,
            a: part(3).unwrap_or(255),
        })
    }

    fn channels(args: &str) -> Option<Self> {
        let mut parts = args
            .split(|c: char| c == ',' || c == '/' || c.is_ascii_whitespace())
            .filter(|part| !part.is_empty())
            .map(|part| match part.strip_suffix('%') {
                Some(number) => number.parse::<f32>().ok().map(|n| (n / 100.0, true)),
                None => part.parse::<f32>().ok().map(|n| (n, false)),
            });
        let mut channel = || {
            let (value, percent) = parts.next()??;
            Some((if percent { value * 255.0 } else { value }).round() as u8)
        };
        let (r, g, b) = (channel()?, channel()?, channel()?);
        let a = match parts.next() {
            Some(alpha) => (alpha?.0 * 255.0).round() as u8,
            None => 255,
        };
        parts.next().is_none().then_some(Self { r, g, b, a })
    }
}

/// Size of the page area in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    Auto,
    Px(f32),
    /// Fraction of the containing block: `50%` is `0.5`.
    Percent(f32),
}

impl Size {
    pub fn resolve(self, base: f32) -> Option<f32> {
        match self {
            Self::Auto => None,
            Self::Px(px) => Some(px),
            Self::Percent(part) => Some(part * base),
        }
    }
}

/// What relative units refer to.
#[derive(Clone, Copy)]
pub(crate) struct Units {
    pub em: f32,
    pub rem: f32,
    pub viewport: Viewport,
}

/// Parses a length or percentage.
pub(crate) fn length(text: &str, units: Units) -> Option<Size> {
    let text = text.trim();
    let split = text
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+')))
        .unwrap_or(text.len());
    let number: f32 = text[..split].parse().ok()?;
    let px = match text[split..].to_ascii_lowercase().as_str() {
        "" if number == 0.0 => 0.0,
        "px" => number,
        "em" => number * units.em,
        "rem" => number * units.rem,
        "ex" | "ch" => number * units.em * 0.5,
        "pt" => number * 4.0 / 3.0,
        "in" => number * 96.0,
        "cm" => number * 96.0 / 2.54,
        "mm" => number * 96.0 / 25.4,
        "vw" => number * units.viewport.width / 100.0,
        "vh" => number * units.viewport.height / 100.0,
        "%" => return Some(Size::Percent(number / 100.0)),
        _ => return None,
    };
    Some(Size::Px(px))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_colors() {
        assert_eq!(Color::parse("#348"), Some(Color::rgb(0x334488)));
        assert_eq!(Color::parse("#F0F0F2"), Some(Color::rgb(0xf0f0f2)));
        assert_eq!(
            Color::parse("light-dark(rgb(238, 238, 238), #222)"),
            Some(Color::rgb(0xeeeeee))
        );
        assert_eq!(Color::parse(" Navy "), Some(Color::rgb(0x000080)));
        let half = Color {
            a: 128,
            ..Color::rgb(0x0a141e)
        };
        assert_eq!(Color::parse("rgba(10, 20, 30, .5)"), Some(half));
        assert_eq!(Color::parse("rgb(10 20 30 / 50%)"), Some(half));
        for bad in [
            "#12",
            "#ğü",
            "rgb(1,2)",
            "rgb(1,2,3,4,5)",
            "nope",
            "",
            "rgb(",
        ] {
            assert_eq!(Color::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn parses_lengths() {
        let units = Units {
            em: 20.0,
            rem: 16.0,
            viewport: Viewport {
                width: 1000.0,
                height: 500.0,
            },
        };
        let check = |text, size| assert_eq!(length(text, units), size, "{text}");
        check("1.5em", Some(Size::Px(30.0)));
        check("60vw", Some(Size::Px(600.0)));
        check("15VH", Some(Size::Px(75.0)));
        check("-3px", Some(Size::Px(-3.0)));
        check("50%", Some(Size::Percent(0.5)));
        check("0", Some(Size::Px(0.0)));
        check("7", None);
        check("auto", None);
        check("ğ", None);
    }
}
