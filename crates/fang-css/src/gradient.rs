//! `linear-gradient()`, `radial-gradient()` and `conic-gradient()`.

use crate::parser::split;
use crate::style::words;
use crate::value::{Color, Size, Units, length, number};
use std::f32::consts::{PI, TAU};

/// More colours than this are ignored.
const MAX_STOPS: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    pub shape: Shape,
    pub repeats: bool,
    /// Never empty.
    pub stops: Vec<Stop>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    pub color: Color,
    /// Place on the line. For a conic gradient it is a part of the circle.
    pub at: Option<Size>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    /// The angle in radians: 0 leads up, a quarter turn to the right.
    Linear(f32),
    /// Leads to a corner: right and bottom are 1, left and top are -1.
    Corner(f32, f32),
    Radial {
        circle: bool,
        extent: Extent,
        center: (Size, Size),
    },
    Conic {
        from: f32,
        center: (Size, Size),
    },
}

/// How far a radial gradient reaches.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Extent {
    ClosestSide,
    FarthestSide,
    ClosestCorner,
    FarthestCorner,
    Radius(Size, Size),
}

const CENTER: (Size, Size) = (Size::Percent(0.5), Size::Percent(0.5));

impl Gradient {
    /// `current` is the text colour, for `currentcolor`.
    pub(crate) fn parse(text: &str, units: Units, current: Color) -> Option<Self> {
        let text = text.trim().to_ascii_lowercase();
        let (name, args) = text.split_once('(')?;
        let args = args.strip_suffix(')')?;
        let old = name.starts_with('-');
        let name = ["-webkit-", "-moz-", "-o-", "-ms-"]
            .iter()
            .find_map(|prefix| name.strip_prefix(prefix))
            .unwrap_or(name);
        let plain = name.strip_prefix("repeating-");
        let kind = plain.unwrap_or(name).strip_suffix("-gradient")?;
        let mut parts = split(args, b',');
        let first = words(parts.first()?);
        // "in oklab" only changes how colours are mixed.
        let at = first.iter().position(|word| *word == "in");
        let mut head = first.clone();
        if let Some(at) = at {
            let hue = head.get(at + 3) == Some(&"hue");
            head.drain(at..(at + if hue { 4 } else { 2 }).min(first.len()));
        }
        let shape = if first
            .first()
            .is_some_and(|word| color(word, current).is_some())
        {
            None
        } else {
            shape(kind, &head, units, old)
        };
        if shape.is_some() || at.is_some() {
            parts.remove(0);
        }
        let shape = shape.or(match kind {
            "linear" => Some(Shape::Linear(PI)),
            "radial" => Some(Shape::Radial {
                circle: false,
                extent: Extent::FarthestCorner,
                center: CENTER,
            }),
            "conic" => Some(Shape::Conic {
                from: 0.0,
                center: CENTER,
            }),
            _ => None,
        })?;
        let stops = stops(&parts, kind == "conic", units, current)?;
        Some(Self {
            shape,
            repeats: plain.is_some(),
            stops,
        })
    }

    /// One colour that stands for all of them.
    pub fn middle(&self) -> Color {
        let half = self.stops.len() / 2;
        if self.stops.len() % 2 == 1 {
            return self.stops[half].color;
        }
        between(self.stops[half - 1].color, self.stops[half].color)
    }
}

fn between(a: Color, b: Color) -> Color {
    let mix = |a: u8, b: u8| (u16::from(a) + u16::from(b)).div_ceil(2) as u8;
    match (a.a, b.a) {
        // The colour of what cannot be seen does not count.
        (0, _) => Color { a: b.a / 2, ..b },
        (_, 0) => Color { a: a.a / 2, ..a },
        _ => Color {
            r: mix(a.r, b.r),
            g: mix(a.g, b.g),
            b: mix(a.b, b.b),
            a: mix(a.a, b.a),
        },
    }
}

fn color(text: &str, current: Color) -> Option<Color> {
    match text {
        "currentcolor" => Some(current),
        _ => Color::parse(text),
    }
}

/// An angle in radians.
pub(crate) fn angle(text: &str) -> Option<f32> {
    let text = text.trim();
    let units = [
        ("grad", PI / 200.0),
        ("deg", PI / 180.0),
        ("turn", TAU),
        ("rad", 1.0),
    ];
    for (unit, scale) in units {
        if let Some(value) = text.strip_suffix(unit) {
            return Some(number(value)? * scale);
        }
    }
    number(text).filter(|value| *value == 0.0)
}

/// The words before the first colour. `None` if they are not about the shape.
fn shape(kind: &str, words: &[&str], units: Units, old: bool) -> Option<Shape> {
    let at = words.iter().position(|word| *word == "at");
    let (own, center) = words.split_at(at.unwrap_or(words.len()));
    let center = match center {
        [] => CENTER,
        [_, place @ ..] => position(place, units)?,
    };
    match kind {
        "linear" => {
            if let [word] = own
                && let Some(angle) = angle(word)
            {
                // The old syntax began at the right and turned the other way.
                return Some(Shape::Linear(if old { PI / 2.0 - angle } else { angle }));
            }
            let sides = match own {
                ["to", sides @ ..] => sides,
                // The old syntax named the side where the gradient begins.
                sides if old => sides,
                _ => return None,
            };
            let (mut x, mut y) = (0.0, 0.0);
            for side in sides {
                match *side {
                    "left" => x = -1.0,
                    "right" => x = 1.0,
                    "top" => y = -1.0,
                    "bottom" => y = 1.0,
                    _ => return None,
                }
            }
            if old {
                (x, y) = (-x, -y);
            }
            Some(match (x, y) {
                (0.0, 0.0) => return None,
                (x, 0.0) => Shape::Linear(x * PI / 2.0),
                (0.0, y) => Shape::Linear(if y > 0.0 { PI } else { 0.0 }),
                (x, y) => Shape::Corner(x, y),
            })
        }
        "radial" => {
            let (mut circle, mut extent) = (false, None);
            let mut sizes = Vec::new();
            for word in own {
                match *word {
                    "circle" => circle = true,
                    "ellipse" => {}
                    "closest-side" | "contain" => extent = Some(Extent::ClosestSide),
                    "farthest-side" => extent = Some(Extent::FarthestSide),
                    "closest-corner" => extent = Some(Extent::ClosestCorner),
                    "farthest-corner" | "cover" => extent = Some(Extent::FarthestCorner),
                    _ => sizes.push(length(word, units)?),
                }
            }
            if own.is_empty() && at.is_none() {
                return None;
            }
            let extent = match sizes[..] {
                [] => extent.unwrap_or(Extent::FarthestCorner),
                [size] => {
                    circle = true;
                    Extent::Radius(size, size)
                }
                [x, y] => Extent::Radius(x, y),
                _ => return None,
            };
            Some(Shape::Radial {
                circle,
                extent,
                center,
            })
        }
        "conic" => {
            let from = match own {
                [] if at.is_some() => 0.0,
                ["from", start] => angle(start)?,
                _ => return None,
            };
            Some(Shape::Conic { from, center })
        }
        _ => None,
    }
}

fn stops(parts: &[&str], conic: bool, units: Units, current: Color) -> Option<Vec<Stop>> {
    let place = |word: &str| match angle(word).filter(|_| conic) {
        Some(angle) => Some(Size::Percent(angle / TAU)),
        None => length(word, units),
    };
    let mut stops: Vec<Stop> = Vec::new();
    // A place without a colour, where half of the next colour is reached.
    let mut hint = None;
    for part in parts.iter().take(MAX_STOPS) {
        let words = words(part);
        let color_at = words.iter().position(|word| color(word, current).is_some());
        let Some(color_at) = color_at else {
            let [word] = words[..] else { return None };
            hint = Some(place(word)?);
            continue;
        };
        let color = color(words[color_at], current)?;
        let places: Option<Vec<Size>> = words
            .iter()
            .enumerate()
            .filter(|(at, _)| *at != color_at)
            .map(|(_, word)| place(word))
            .collect();
        if let (Some(at), Some(last)) = (hint.take(), stops.last()) {
            let color = between(last.color, color);
            stops.push(Stop {
                color,
                at: Some(at),
            });
        }
        match places?[..] {
            [] => stops.push(Stop { color, at: None }),
            [at] => stops.push(Stop {
                color,
                at: Some(at),
            }),
            [from, to] => stops.extend([from, to].map(|at| Stop {
                color,
                at: Some(at),
            })),
            _ => return None,
        }
    }
    (!stops.is_empty()).then_some(stops)
}

/// A place such as `right 10px center`. Percentages refer to the free space.
pub(crate) fn position(words: &[&str], units: Units) -> Option<(Size, Size)> {
    let side = |word: &str| match word {
        "left" => Some((true, 0.0)),
        "right" => Some((true, 1.0)),
        "top" => Some((false, 0.0)),
        "bottom" => Some((false, 1.0)),
        _ => None,
    };
    let (mut x, mut y) = (None, None);
    let half = Size::Percent(0.5);
    if words.len() > 4 {
        return None;
    }
    let mut at = 0;
    // Offsets from a side need the long form with at least three words.
    let long = words.len() > 2;
    while at < words.len() {
        let word = words[at];
        at += 1;
        if let Some((across, part)) = side(word) {
            let offset = words.get(at).filter(|_| long);
            let offset = offset.and_then(|word| length(word, units));
            at += usize::from(offset.is_some());
            let place = match offset {
                None => Size::Percent(part),
                Some(offset) => {
                    let (px, add) = match offset {
                        Size::Px(px) => (px, 0.0),
                        Size::Percent(add) => (0.0, add),
                        Size::Calc(px, add) => (px, add),
                        _ => return None,
                    };
                    let sign = 1.0 - 2.0 * part;
                    Size::Calc(sign * px, part + sign * add)
                }
            };
            let target = if across { &mut x } else { &mut y };
            if target.replace(place).is_some() {
                return None;
            }
            continue;
        }
        let place = match word {
            "center" => half,
            _ => length(word, units)?,
        };
        // "center left" and "50% top" are fine, but the first plain value is for x.
        let next_is_x = words.get(at).and_then(|word| side(word));
        if x.is_none() && next_is_x.is_none_or(|(across, _)| !across) {
            x = Some(place);
        } else if y.is_none() {
            y = Some(place);
        } else {
            return None;
        }
    }
    (!words.is_empty()).then(|| (x.unwrap_or(half), y.unwrap_or(half)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Viewport;

    const UNITS: Units = Units {
        em: 10.0,
        rem: 16.0,
        viewport: Viewport {
            width: 1000.0,
            height: 500.0,
        },
    };

    fn parse(text: &str) -> Option<Gradient> {
        Gradient::parse(text, UNITS, Color::BLACK)
    }

    #[test]
    fn reads_gradients() {
        let found = parse("linear-gradient(to right, red 10%, 30%, rgba(0, 0, 0, .5) 40% 5em)");
        let found = found.unwrap();
        assert_eq!(found.shape, Shape::Linear(PI / 2.0));
        assert_eq!(found.stops.len(), 4);
        assert_eq!(found.stops[1].at, Some(Size::Percent(0.3)));
        assert_eq!(found.stops[3].at, Some(Size::Px(50.0)));
        let shape = |text: &str| parse(text).unwrap().shape;
        assert_eq!(shape("linear-gradient(red, blue)"), Shape::Linear(PI));
        assert_eq!(
            shape("linear-gradient(.5turn, red, blue)"),
            Shape::Linear(PI)
        );
        assert_eq!(
            shape("-webkit-linear-gradient(top, red, blue)"),
            Shape::Linear(PI)
        );
        assert_eq!(
            shape("linear-gradient(to left top in oklab, red, blue)"),
            Shape::Corner(-1.0, -1.0)
        );
        assert_eq!(
            shape("repeating-radial-gradient(circle 3px at 10% bottom, red, blue)"),
            Shape::Radial {
                circle: true,
                extent: Extent::Radius(Size::Px(3.0), Size::Px(3.0)),
                center: (Size::Percent(0.1), Size::Percent(1.0)),
            }
        );
        let conic = parse("conic-gradient(from 90deg, currentcolor 0 .25turn, #fff 0)").unwrap();
        assert_eq!(conic.stops[1].at, Some(Size::Percent(0.25)));
        assert_eq!(conic.stops[0].color, Color::BLACK);
        for bad in [
            "linear-gradient()",
            "linear-gradient(to nowhere, red)",
            "linear-gradient(1px 2px 3px, red)",
            "radial-gradient(1px 2px 3px 4px, red, red)",
            "none-gradient(red, red)",
            "linear-gradient(red, ğ)",
            "x",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        let many = format!("linear-gradient(red{})", ", blue".repeat(1000));
        assert_eq!(parse(&many).unwrap().stops.len(), MAX_STOPS);
    }

    #[test]
    fn reads_positions() {
        let check = |text: &str, x, y| {
            assert_eq!(position(&words(text), UNITS), Some((x, y)), "{text}");
        };
        let (start, half, end) = (Size::Percent(0.0), Size::Percent(0.5), Size::Percent(1.0));
        check("center", half, half);
        check("top", half, start);
        check("bottom left", start, end);
        check("center right", end, half);
        check("5px", Size::Px(5.0), half);
        check("-5px 100%", Size::Px(-5.0), end);
        check(
            "right 5px bottom 10%",
            Size::Calc(-5.0, 1.0),
            Size::Calc(0.0, 0.9),
        );
        check("right 5px center", Size::Calc(-5.0, 1.0), half);
        for bad in ["", "left right", "1px 2px 3px", "x", "top 1px 2px 3px 4px"] {
            assert_eq!(position(&words(bad), UNITS), None, "{bad}");
        }
    }
}
