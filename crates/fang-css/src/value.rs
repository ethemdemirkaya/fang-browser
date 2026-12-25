use crate::color;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

/// Colours can hold other colours, but not without end.
const MAX_BRACKETS: usize = 8;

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
            if args.matches('(').count() > MAX_BRACKETS {
                return None;
            }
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
            if name == "hsl" || name == "hsla" {
                return Self::hsl(args.strip_suffix(')')?);
            }
            if name != "rgb" && name != "rgba" {
                return color::function(name, args.strip_suffix(')')?);
            }
            return Self::channels(args.strip_suffix(')')?);
        }
        color::named(&text)
    }

    /// A darker colour if this one cannot be read on white paper.
    pub(crate) fn on_white(self) -> Self {
        let away = |part: u8| u32::from(255 - part).pow(2);
        if away(self.r) + away(self.g) + away(self.b) > 255 * 255 {
            return self;
        }
        let dark = |part: u8| (f32::from(part) * 0.33) as u8;
        Self {
            r: dark(self.r),
            g: dark(self.g),
            b: dark(self.b),
            ..self
        }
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

    fn hsl(args: &str) -> Option<Self> {
        let mut parts = args
            .split(|c: char| c == ',' || c == '/' || c.is_ascii_whitespace())
            .filter(|part| !part.is_empty());
        let hue = number(parts.next()?.trim_end_matches("deg"))?.rem_euclid(360.0);
        let mut fraction = || Some(number(parts.next()?.strip_suffix('%')?)? / 100.0);
        let saturation = fraction()?.clamp(0.0, 1.0);
        let light = fraction()?.clamp(0.0, 1.0);
        let alpha = match parts.next() {
            Some(text) => match text.strip_suffix('%') {
                Some(percent) => number(percent)? / 100.0,
                None => number(text)?,
            },
            None => 1.0,
        };
        let reach = saturation * light.min(1.0 - light);
        let channel = |offset: f32| {
            let k = (offset + hue / 30.0) % 12.0;
            ((light - reach * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)) * 255.0).round() as u8
        };
        Some(Self {
            r: channel(0.0),
            g: channel(8.0),
            b: channel(4.0),
            a: (alpha * 255.0).round() as u8,
        })
    }

    /// Reads colour attributes such as `bgcolor="ff6600"`, where the `#` is optional.
    pub(crate) fn legacy(text: &str) -> Option<Self> {
        Self::parse(text).or_else(|| Self::hex(text.trim()))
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
    /// Pixels plus a fraction of the containing block, from `calc()`.
    Calc(f32, f32),
    MinContent,
    MaxContent,
    FitContent,
}

impl Size {
    pub const ZERO: Self = Self::Px(0.0);

    /// Size in pixels, or `None` when it depends on the content.
    pub fn resolve(self, base: f32) -> Option<f32> {
        match self {
            Self::Px(px) => Some(px),
            Self::Percent(part) => Some(part * base),
            Self::Calc(px, part) => Some(px + part * base),
            Self::Auto | Self::MinContent | Self::MaxContent | Self::FitContent => None,
        }
    }

    /// Whether the size depends on the containing block.
    pub fn is_relative(self) -> bool {
        matches!(self, Self::Percent(_) | Self::Calc(..))
    }

    pub fn px(self) -> Option<f32> {
        match self {
            Self::Px(px) => Some(px),
            _ => None,
        }
    }
}

/// Larger lengths are cut to this, so that sums in layout stay finite and exact enough.
const MAX_LENGTH: f32 = 10_000_000.0;
/// Deeper brackets in `calc()` are rejected.
const MAX_CALC_DEPTH: usize = 16;

/// What relative units refer to.
#[derive(Clone, Copy)]
pub(crate) struct Units {
    pub em: f32,
    pub rem: f32,
    pub viewport: Viewport,
}

/// Parses a plain finite number. Rust also accepts `inf` and `nan`, CSS does not.
pub(crate) fn number(text: &str) -> Option<f32> {
    let text = text.trim();
    let valid = |c: char| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E');
    let value: f32 = text.chars().all(valid).then(|| text.parse().ok())??;
    value.is_finite().then_some(value)
}

/// Parses a length or percentage.
pub(crate) fn length(text: &str, units: Units) -> Option<Size> {
    let text = text.trim();
    let value = if text.contains('(') {
        let mut rest = text;
        let value = Value::function(&mut rest, units, 0)?;
        rest.trim().is_empty().then_some(value)?
    } else {
        Value::plain(text, units)?
    };
    if value.scalar && value.px != 0.0 {
        return None;
    }
    let limit = |x: f32| (!x.is_nan()).then(|| x.clamp(-MAX_LENGTH, MAX_LENGTH));
    let (px, part) = (limit(value.px)?, limit(value.part)?);
    Some(if part == 0.0 && !text.ends_with('%') {
        Size::Px(px)
    } else if px == 0.0 {
        Size::Percent(part)
    } else {
        Size::Calc(px, part)
    })
}

/// A value inside `calc()`: a number, or pixels plus a fraction.
#[derive(Clone, Copy)]
struct Value {
    px: f32,
    part: f32,
    scalar: bool,
}

impl Value {
    /// A number with an optional unit.
    fn plain(text: &str, units: Units) -> Option<Self> {
        let split = text
            .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+')))
            .unwrap_or(text.len());
        // "1e3px", but not "1em".
        let power = text[split..].strip_prefix(['e', 'E']).and_then(|power| {
            let digits = power.strip_prefix(['+', '-']).unwrap_or(power);
            let end = digits.find(|c: char| !c.is_ascii_digit());
            let end = end.unwrap_or(digits.len());
            (end > 0).then_some(split + 1 + power.len() - digits.len() + end)
        });
        let split = power.unwrap_or(split);
        let number: f32 = match text {
            "infinity" => f32::INFINITY,
            "-infinity" => f32::NEG_INFINITY,
            _ => text[..split].parse().ok()?,
        };
        let view = units.viewport;
        if number.is_infinite() && split == 0 {
            return Some(Self {
                px: number,
                part: 0.0,
                scalar: true,
            });
        }
        let scale = match text[split..].to_ascii_lowercase().as_str() {
            "" => {
                return Some(Self {
                    px: number,
                    part: 0.0,
                    scalar: true,
                });
            }
            "%" => {
                return Some(Self {
                    px: 0.0,
                    part: number / 100.0,
                    scalar: false,
                });
            }
            "px" => 1.0,
            "em" => units.em,
            "rem" => units.rem,
            "ex" | "ch" => units.em * 0.5,
            "pt" => 4.0 / 3.0,
            "pc" => 16.0,
            "in" => 96.0,
            "cm" => 96.0 / 2.54,
            "mm" => 96.0 / 25.4,
            "vw" | "svw" | "lvw" | "dvw" | "vi" => view.width / 100.0,
            "vh" | "svh" | "lvh" | "dvh" | "vb" => view.height / 100.0,
            "vmin" => view.width.min(view.height) / 100.0,
            "vmax" => view.width.max(view.height) / 100.0,
            _ => return None,
        };
        Some(Self {
            px: number * scale,
            part: 0.0,
            scalar: false,
        })
    }

    /// `calc()`, `min()`, `max()`, `clamp()` or plain brackets.
    fn function(text: &mut &str, units: Units, depth: usize) -> Option<Self> {
        if depth > MAX_CALC_DEPTH {
            return None;
        }
        let (name, rest) = text.split_once('(')?;
        *text = rest;
        let mut args = vec![Self::sum(text, units, depth)?];
        loop {
            *text = text.trim_start();
            let next = text.chars().next()?;
            *text = &text[next.len_utf8()..];
            match next {
                ')' => break,
                ',' => args.push(Self::sum(text, units, depth)?),
                _ => return None,
            }
        }
        if args.iter().any(|arg| arg.scalar != args[0].scalar) {
            return None;
        }
        // Pixels and percentages can only be compared once the container is known.
        // The window width is a good guess for what 100% will be.
        let key = |value: &Self| value.px + value.part * units.viewport.width;
        let min = |a: Self, b: Self| if key(&b) < key(&a) { b } else { a };
        let max = |a: Self, b: Self| if key(&b) > key(&a) { b } else { a };
        match (name.trim().to_ascii_lowercase().as_str(), &args[..]) {
            ("" | "calc" | "-webkit-calc", [value]) => Some(*value),
            ("min", _) => args.into_iter().reduce(min),
            ("max", _) => args.into_iter().reduce(max),
            ("clamp", [low, value, high]) => Some(max(*low, min(*value, *high))),
            _ => None,
        }
    }

    fn sum(text: &mut &str, units: Units, depth: usize) -> Option<Self> {
        let mut total = Self::product(text, units, depth)?;
        loop {
            let trimmed = text.trim_start();
            // The spaces are required: "1px -2px" would be two values.
            let sign = if trimmed.starts_with("+ ") {
                1.0
            } else if trimmed.starts_with("- ") {
                -1.0
            } else {
                return Some(total);
            };
            *text = &trimmed[2..];
            let next = Self::product(text, units, depth)?;
            if next.scalar != total.scalar {
                return None;
            }
            total.px += sign * next.px;
            total.part += sign * next.part;
        }
    }

    fn product(text: &mut &str, units: Units, depth: usize) -> Option<Self> {
        let mut total = Self::term(text, units, depth)?;
        loop {
            let trimmed = text.trim_start();
            let divide = trimmed.starts_with('/');
            if !divide && !trimmed.starts_with('*') {
                return Some(total);
            }
            *text = &trimmed[1..];
            let mut next = Self::term(text, units, depth)?;
            if divide {
                if !next.scalar || next.px == 0.0 {
                    return None;
                }
                next.px = 1.0 / next.px;
            }
            let (value, by) = if next.scalar {
                (total, next.px)
            } else if total.scalar {
                (next, total.px)
            } else {
                return None;
            };
            total = Self {
                px: value.px * by,
                part: if value.part == 0.0 {
                    0.0
                } else {
                    value.part * by
                },
                scalar: value.scalar,
            };
        }
    }

    fn term(text: &mut &str, units: Units, depth: usize) -> Option<Self> {
        *text = text.trim_start();
        let end = text
            .find(|c: char| c.is_ascii_whitespace() || matches!(c, '(' | ')' | ',' | '*' | '/'))
            .unwrap_or(text.len());
        if text[end..].starts_with('(') {
            return Self::function(text, units, depth + 1);
        }
        let value = Self::plain(&text[..end], units)?;
        *text = &text[end..];
        Some(value)
    }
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
        assert_eq!(
            Color::parse("hsl(120, 100%, 25%)"),
            Some(Color::rgb(0x8000))
        );
        assert_eq!(
            Color::parse("hsl(-120deg 100% 50%)"),
            Some(Color::rgb(0xff))
        );
        assert_eq!(Color::legacy("ff6600"), Some(Color::rgb(0xff6600)));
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
        check("nan", None);
        check("1e999px", Some(Size::Px(MAX_LENGTH)));
        check("99999999999px", Some(Size::Px(MAX_LENGTH)));
        check("3.40282e38px", Some(Size::Px(MAX_LENGTH)));
        check("1e2px", Some(Size::Px(100.0)));
        check("1e-1px", Some(Size::Px(0.1)));
        check("1epx", None);
        check("calc(infinity * 1px)", Some(Size::Px(MAX_LENGTH)));
    }

    #[test]
    fn calculates() {
        let units = Units {
            em: 20.0,
            rem: 16.0,
            viewport: Viewport {
                width: 1000.0,
                height: 500.0,
            },
        };
        let check = |text, size| assert_eq!(length(text, units), size, "{text}");
        check("calc(100% - 2em)", Some(Size::Calc(-40.0, 1.0)));
        check("calc(100vh - (24px * 2))", Some(Size::Px(452.0)));
        check("calc((1rem + 4px)/2*3)", Some(Size::Px(30.0)));
        check("calc(50% + 25%)", Some(Size::Percent(0.75)));
        check("min(50%, 300px)", Some(Size::Px(300.0)));
        check("max(1px, 2px, 3px)", Some(Size::Px(3.0)));
        check("clamp(10px, 5vw, 40px)", Some(Size::Px(40.0)));
        for bad in [
            "calc(",
            "calc()",
            "calc(1px / 0)",
            "calc(1px * 1px)",
            "calc(1px + 2)",
            "calc(5)",
            "calc(1px) x",
            "nope(1px)",
            "calc(1px ğ",
        ] {
            check(bad, None);
        }
        check(&"calc(".repeat(10_000), None);
    }
}
