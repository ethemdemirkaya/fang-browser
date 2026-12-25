//! How a box looks beyond plain colours: pictures behind it, round corners, shadows,
//! transforms, filters and masks.

use crate::Edges;
use crate::gradient::{Gradient, angle, position};
use crate::parser::{find, split};
use crate::style::{Style, words};
use crate::value::{Color, Size, Units, length, number};
use std::sync::Arc;

/// More pictures behind one box, shadows or transform steps than this are ignored.
const MAX_LIST: usize = 16;
/// In CSS pixels. Everything looks the same when it is blurred more than this.
const MAX_BLUR: f32 = 300.0;

/// Values that few elements set. They are stored apart to keep [`Style`] small.
#[derive(Clone, Debug, PartialEq)]
pub struct Decor {
    /// Pictures behind the box. The first one is on top.
    pub layers: Vec<Layer>,
    /// The part of the box that the background colour fills.
    pub color_clip: Area,
    /// Only what lies below these pictures is seen.
    pub masks: Vec<Layer>,
    /// Horizontal and vertical radius of the corners, from the top left one clockwise.
    pub radius: [(Size, Size); 4],
    pub shadows: Vec<Shadow>,
    pub lines: Edges<LineKind>,
    /// Of a box as a whole. [`Style::opacity`] has that of inline elements.
    pub opacity: f32,
    pub transform: Vec<Step>,
    /// `transform-origin`. "auto" is the middle.
    pub origin: (Size, Size),
    /// `backface-visibility: hidden`
    pub no_back: bool,
    pub filters: Vec<Filter>,
    /// How a picture fills its box, and where it lies there.
    pub fit: Fit,
    pub position: (Size, Size),
}

const HALF: (Size, Size) = (Size::Percent(0.5), Size::Percent(0.5));
const START: (Size, Size) = (Size::Percent(0.0), Size::Percent(0.0));

pub(crate) static PLAIN: Decor = Decor {
    layers: Vec::new(),
    color_clip: Area::Border,
    masks: Vec::new(),
    radius: [(Size::ZERO, Size::ZERO); 4],
    shadows: Vec::new(),
    lines: Edges::all(LineKind::Solid),
    opacity: 1.0,
    transform: Vec::new(),
    origin: (Size::Auto, Size::Auto),
    no_back: false,
    filters: Vec::new(),
    fit: Fit::Fill,
    position: HALF,
};

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub picture: Picture,
    pub position: (Size, Size),
    pub size: LayerSize,
    pub repeat: (Repeat, Repeat),
    /// What position and size refer to.
    pub origin: Area,
    /// Where the picture can be seen.
    pub clip: Area,
    /// Stays in its place while the page scrolls.
    pub fixed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Picture {
    Url(Arc<str>),
    Gradient(Arc<Gradient>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LayerSize {
    Cover,
    Contain,
    Sizes(Size, Size),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repeat {
    Repeat,
    Once,
    /// The free space lies between the pictures.
    Space,
    /// The size changes until a whole number of pictures fits.
    Round,
}

/// The parts of a box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Border,
    Padding,
    Content,
    Text,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub x: f32,
    pub y: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: Color,
    pub inset: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Solid,
    Dashed,
    Dotted,
    Double,
    Groove,
    Ridge,
    Inset,
    Outset,
    /// Only for lines through text.
    Wavy,
}

impl LineKind {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "solid" => Self::Solid,
            "dashed" => Self::Dashed,
            "dotted" => Self::Dotted,
            "double" => Self::Double,
            "groove" => Self::Groove,
            "ridge" => Self::Ridge,
            "inset" => Self::Inset,
            "outset" => Self::Outset,
            _ => return None,
        })
    }
}

/// A part of `transform`. Percentages refer to the box itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Move(Size, Size),
    Scale(f32, f32),
    /// Clockwise, in radians.
    Turn(f32),
    /// Around the horizontal or vertical axis. Seen from the front, that makes a box smaller.
    TurnX(f32),
    TurnY(f32),
    Skew(f32, f32),
    /// `a b c d` of `matrix()`.
    Matrix([f32; 4]),
}

impl Step {
    /// `a b c d` of the matrix, if it does more than moving.
    pub fn matrix(&self) -> Option<[f32; 4]> {
        Some(match *self {
            Self::Move(..) => return None,
            Self::Scale(x, y) => [x, 0.0, 0.0, y],
            Self::Turn(angle) => {
                let (sin, cos) = angle.sin_cos();
                [cos, sin, -sin, cos]
            }
            Self::TurnX(angle) => [1.0, 0.0, 0.0, angle.cos()],
            Self::TurnY(angle) => [angle.cos(), 0.0, 0.0, 1.0],
            Self::Skew(x, y) => [1.0, y.tan(), x.tan(), 1.0],
            Self::Matrix(matrix) => matrix,
        })
    }

    /// Whether it changes nothing.
    fn is_still(&self) -> bool {
        let zero = |size: Size| matches!(size, Size::Px(0.0) | Size::Percent(0.0));
        match *self {
            Self::Move(x, y) => zero(x) && zero(y),
            // A whole turn looks the same, but matters on the way there.
            Self::Turn(angle) | Self::TurnX(angle) | Self::TurnY(angle) => angle == 0.0,
            ref step => step.matrix() == Some([1.0, 0.0, 0.0, 1.0]),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Filter {
    Blur(f32),
    Opacity(f32),
    /// Three rows for red, green and blue: factors for each of them, and what is added.
    Colors([[f32; 4]; 3]),
    Shadow(Shadow),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Fill,
    Contain,
    Cover,
    None,
    ScaleDown,
}

/// Whether [`build`] reads this property.
pub(crate) fn is_decor(name: &str) -> bool {
    name.ends_with("-radius")
        || name.starts_with("background") && name != "background-color"
        || name.starts_with("mask")
        || matches!(
            name,
            "backface-visibility"
                | "box-shadow"
                | "filter"
                | "object-fit"
                | "object-position"
                | "rotate"
                | "scale"
                | "transform"
                | "transform-origin"
                | "translate"
        )
}

/// The lists behind `background` or `mask`. Each has its own length.
struct Lists {
    pictures: Vec<Option<Picture>>,
    x: Vec<Size>,
    y: Vec<Size>,
    sizes: Vec<LayerSize>,
    repeats: Vec<(Repeat, Repeat)>,
    origins: Vec<Area>,
    clips: Vec<Area>,
    fixed: Vec<bool>,
    /// The origin when nothing is said about it.
    origin: Area,
}

const AUTO: LayerSize = LayerSize::Sizes(Size::Auto, Size::Auto);

impl Lists {
    fn new(origin: Area) -> Self {
        Self {
            pictures: Vec::new(),
            x: Vec::new(),
            y: Vec::new(),
            sizes: Vec::new(),
            repeats: Vec::new(),
            origins: Vec::new(),
            clips: Vec::new(),
            fixed: Vec::new(),
            origin,
        }
    }

    /// `name` comes after `background-` or `mask-`. It is empty for the short form.
    fn apply(&mut self, name: &str, value: &str, units: Units, color: Color) {
        let parts = || split(value, b',').into_iter().map(str::trim).take(MAX_LIST);
        let lower = value.to_ascii_lowercase();
        let lower = || {
            split(&lower, b',')
                .into_iter()
                .map(str::trim)
                .take(MAX_LIST)
        };
        // A value with a mistake changes nothing.
        fn set<T>(target: &mut Vec<T>, found: Option<Vec<T>>) {
            if let Some(found) = found {
                *target = found;
            }
        }
        match name {
            "image" => {
                let found = parts().map(|part| picture(part, units, color));
                self.pictures = found.collect();
            }
            "position" => {
                let found: Option<Vec<_>> =
                    lower().map(|part| position(&words(part), units)).collect();
                if let Some(found) = found {
                    (self.x, self.y) = found.into_iter().unzip();
                }
            }
            "position-x" | "position-y" => {
                let across = name.ends_with('x');
                let one = |part| {
                    let (x, y) = position(&words(part), units)?;
                    let only_y = matches!(part, "top" | "bottom");
                    Some(if across || !only_y { x } else { y })
                };
                let target = if across { &mut self.x } else { &mut self.y };
                set(target, lower().map(one).collect());
            }
            "size" => {
                let found = lower().map(|part| layer_size(&words(part), units));
                set(&mut self.sizes, found.collect());
            }
            "repeat" => {
                let found = lower().map(|part| repeat(&words(part)));
                set(&mut self.repeats, found.collect());
            }
            "origin" => set(&mut self.origins, lower().map(area).collect()),
            "clip" => set(&mut self.clips, lower().map(area).collect()),
            "attachment" => self.fixed = lower().map(|part| part == "fixed").collect(),
            "" => {
                *self = Self::new(self.origin);
                for part in parts() {
                    self.add(part, units, color);
                }
            }
            _ => {}
        }
    }

    /// One part of the short form: `url(a.png) no-repeat center / cover`.
    fn add(&mut self, text: &str, units: Units, color: Color) {
        let slash = find(text, b"/");
        let (before, after) = (&text[..slash], text.get(slash + 1..).unwrap_or(""));
        let mut image = None;
        let (mut place, mut repeats, mut areas) = (Vec::new(), Vec::new(), Vec::new());
        let mut fixed = false;
        let mut take = |word: &str, lower: &str, place: &mut Vec<String>| {
            if let Some(found) = picture(word, units, color) {
                image = Some(found);
            } else if lower == "fixed" {
                fixed = true;
            } else if repeat(&[lower]).is_some() {
                repeats.push(lower.to_owned());
            } else if let Some(area) = area(lower) {
                areas.push(area);
            } else if position(&[lower], units).is_some() {
                place.push(lower.to_owned());
            }
        };
        for word in words(before) {
            take(word, &word.to_ascii_lowercase(), &mut place);
        }
        let mut size = Vec::new();
        for word in words(after) {
            let lower = word.to_ascii_lowercase();
            let sized = matches!(&*lower, "auto" | "cover" | "contain");
            if size.len() < 2 && (sized || length(&lower, units).is_some()) {
                size.push(lower);
            } else {
                take(word, &lower, &mut place);
            }
        }
        fn refs(list: &[String]) -> Vec<&str> {
            list.iter().map(String::as_str).collect()
        }
        let (x, y) = position(&refs(&place), units).unwrap_or(START);
        self.pictures.push(image);
        self.x.push(x);
        self.y.push(y);
        self.sizes
            .push(layer_size(&refs(&size), units).unwrap_or(AUTO));
        let both = (Repeat::Repeat, Repeat::Repeat);
        self.repeats.push(repeat(&refs(&repeats)).unwrap_or(both));
        self.origins.push(*areas.first().unwrap_or(&self.origin));
        self.clips.push(*areas.last().unwrap_or(&Area::Border));
        self.fixed.push(fixed);
    }

    fn color_clip(&self) -> Area {
        // The last picture decides, and short lists begin again.
        let last = self.pictures.len().max(1) - 1;
        pick(&self.clips, last).unwrap_or(Area::Border)
    }

    fn layers(self) -> Vec<Layer> {
        let layer = |(at, picture): (usize, &Option<Picture>)| {
            Some(Layer {
                picture: picture.clone()?,
                position: (
                    pick(&self.x, at).unwrap_or(START.0),
                    pick(&self.y, at).unwrap_or(START.1),
                ),
                size: pick(&self.sizes, at).unwrap_or(AUTO),
                repeat: pick(&self.repeats, at).unwrap_or((Repeat::Repeat, Repeat::Repeat)),
                origin: pick(&self.origins, at).unwrap_or(self.origin),
                clip: pick(&self.clips, at).unwrap_or(Area::Border),
                fixed: pick(&self.fixed, at).unwrap_or(false),
            })
        };
        self.pictures.iter().enumerate().filter_map(layer).collect()
    }
}

fn pick<T: Copy>(list: &[T], at: usize) -> Option<T> {
    list.get(at % list.len().max(1)).copied()
}

fn area(text: &str) -> Option<Area> {
    Some(match text {
        "border-box" => Area::Border,
        "padding-box" => Area::Padding,
        "content-box" => Area::Content,
        "text" => Area::Text,
        _ => return None,
    })
}

fn repeat(words: &[&str]) -> Option<(Repeat, Repeat)> {
    let one = |word: &str| {
        Some(match word {
            "repeat" => Repeat::Repeat,
            "no-repeat" => Repeat::Once,
            "space" => Repeat::Space,
            "round" => Repeat::Round,
            _ => return None,
        })
    };
    match words {
        ["repeat-x"] => Some((Repeat::Repeat, Repeat::Once)),
        ["repeat-y"] => Some((Repeat::Once, Repeat::Repeat)),
        [both] => one(both).map(|both| (both, both)),
        [x, y] => one(x).zip(one(y)),
        _ => None,
    }
}

fn layer_size(words: &[&str], units: Units) -> Option<LayerSize> {
    let one = |word: &str| match word {
        "auto" => Some(Size::Auto),
        _ => length(word, units).filter(|size| match size {
            Size::Px(px) => *px >= 0.0,
            Size::Percent(part) => *part >= 0.0,
            _ => true,
        }),
    };
    match words {
        ["cover"] => Some(LayerSize::Cover),
        ["contain"] => Some(LayerSize::Contain),
        [x] => one(x).map(|x| LayerSize::Sizes(x, Size::Auto)),
        [x, y] => one(x).zip(one(y)).map(|(x, y)| LayerSize::Sizes(x, y)),
        _ => None,
    }
}

/// The address inside `url()`.
pub(crate) fn url(text: &str) -> Option<&str> {
    let start = text.get(..4)?;
    let inner = text[4..].trim_end().strip_suffix(')')?.trim();
    let quote = |quote| inner.strip_prefix(quote)?.strip_suffix(quote);
    let inner = quote('"').or_else(|| quote('\'')).unwrap_or(inner).trim();
    (start.eq_ignore_ascii_case("url(") && !inner.is_empty()).then_some(inner)
}

fn picture(text: &str, units: Units, color: Color) -> Option<Picture> {
    if let Some(url) = url(text) {
        return Some(Picture::Url(url.into()));
    }
    let name = text.split_once('(')?.0.to_ascii_lowercase();
    if name.ends_with("image-set") {
        // The first picture is usually the one for normal screens.
        let inner = text[name.len() + 1..].strip_suffix(')')?;
        let first = words(split(inner, b',').first()?).first().copied()?;
        let quoted = first.trim_matches(['"', '\'']);
        return if quoted.len() < first.len() {
            Some(Picture::Url(quoted.into()))
        } else {
            url(first).map(|url| Picture::Url(url.into()))
        };
    }
    let gradient = Gradient::parse(text, units, color)?;
    Some(Picture::Gradient(Arc::new(gradient)))
}

/// Shadows of boxes or, without `spread` and `inset`, of text.
pub(crate) fn shadows(text: &str, units: Units, current: Color) -> Option<Vec<Shadow>> {
    let one = |text: &str| {
        let (mut color, mut inset, mut sizes) = (current, false, Vec::new());
        for word in words(text) {
            match word {
                "inset" => inset = true,
                "currentcolor" => {}
                _ => match length(word, units) {
                    Some(size) => sizes.push(size.px()?),
                    None => color = Color::parse(word)?,
                },
            }
        }
        let (x, y) = (*sizes.first()?, *sizes.get(1)?);
        let blur = sizes.get(2).copied().unwrap_or(0.0);
        (sizes.len() <= 4 && blur >= 0.0).then(|| Shadow {
            x,
            y,
            blur: blur.min(MAX_BLUR),
            spread: sizes.get(3).copied().unwrap_or(0.0),
            color,
            inset,
        })
    };
    if text == "none" {
        return Some(Vec::new());
    }
    let mut found: Vec<Shadow> = split(text, b',')
        .into_iter()
        .take(MAX_LIST)
        .map(one)
        .collect::<Option<_>>()?;
    // Many frameworks set several shadows of which most are invisible.
    found.retain(|shadow| shadow.color.a > 0);
    Some(found)
}

fn functions(text: &str) -> impl Iterator<Item = (&str, Vec<&str>)> {
    words(text).into_iter().take(MAX_LIST).map(|word| {
        let (name, args) = word.split_once('(').unwrap_or((word, ""));
        let args = args.strip_suffix(')').unwrap_or(args);
        let mut args: Vec<&str> = split(args, b',').into_iter().map(str::trim).collect();
        if let [all] = args[..] {
            args = words(all);
        }
        (name, args)
    })
}

fn part(text: &str) -> Option<f32> {
    match text.strip_suffix('%') {
        Some(percent) => number(percent).map(|n| n / 100.0),
        None => number(text),
    }
}

fn transform(text: &str, units: Units) -> Option<Vec<Step>> {
    if text == "none" {
        return Some(Vec::new());
    }
    let mut steps = Vec::new();
    for (name, args) in functions(text) {
        let size = |at: usize| {
            args.get(at)
                .map_or(Some(Size::ZERO), |arg| length(arg, units))
        };
        let factor = |at: usize| part(args.get(at)?);
        let turned = |at: usize| angle(args.get(at)?);
        let step = match name {
            "translate" | "translate3d" => Step::Move(size(0)?, size(1)?),
            "translatex" => Step::Move(size(0)?, Size::ZERO),
            "translatey" => Step::Move(Size::ZERO, size(0)?),
            "scale" | "scale3d" => {
                let x = factor(0)?;
                Step::Scale(x, factor(1).unwrap_or(x))
            }
            "scalex" => Step::Scale(factor(0)?, 1.0),
            "scaley" => Step::Scale(1.0, factor(0)?),
            "rotate" | "rotatez" => Step::Turn(turned(0)?),
            "rotatex" => Step::TurnX(turned(0)?),
            "rotatey" => Step::TurnY(turned(0)?),
            "skew" => {
                let y = if args.len() > 1 { turned(1)? } else { 0.0 };
                Step::Skew(turned(0)?, y)
            }
            "skewx" => Step::Skew(turned(0)?, 0.0),
            "skewy" => Step::Skew(0.0, turned(0)?),
            "matrix" | "matrix3d" => {
                let numbers: Vec<f32> =
                    args.iter().map(|arg| number(arg)).collect::<Option<_>>()?;
                let at: [usize; 6] = match numbers.len() {
                    6 => [0, 1, 2, 3, 4, 5],
                    16 => [0, 1, 4, 5, 12, 13],
                    _ => return None,
                };
                let [a, b, c, d, x, y] = at.map(|at| numbers[at]);
                steps.push(Step::Move(Size::Px(x), Size::Px(y)));
                Step::Matrix([a, b, c, d])
            }
            "translatez" | "scalez" | "perspective" => continue,
            _ => return None,
        };
        steps.push(step);
    }
    steps.retain(|step| !step.is_still());
    Some(steps)
}

/// The properties `translate`, `rotate` and `scale`.
fn step(name: &str, value: &str, units: Units) -> Option<Vec<Step>> {
    let words = words(value);
    let value = match (name, &words[..]) {
        (_, ["none"]) => return Some(Vec::new()),
        ("rotate", ["z", angle]) => format!("rotate({angle})"),
        ("rotate", [axis @ ("x" | "y"), angle]) => format!("rotate{axis}({angle})"),
        _ => format!("{name}({})", words.join(",")),
    };
    transform(&value, units)
}

fn filters(text: &str, units: Units, color: Color) -> Option<Vec<Filter>> {
    if text == "none" {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    for word in words(text).into_iter().take(MAX_LIST) {
        let (name, value) = word.split_once('(')?;
        let value = value.strip_suffix(')')?.trim();
        let amount = || match value {
            "" => Some(1.0),
            _ => part(value).filter(|part| *part >= 0.0),
        };
        // Moves every colour towards its grey, or away from it.
        let saturate = |by: f32| {
            let weights = [0.2126, 0.7152, 0.0722];
            std::array::from_fn(|row| {
                std::array::from_fn(|at| match at {
                    3 => 0.0,
                    _ => weights[at] * (1.0 - by) + if at == row { by } else { 0.0 },
                })
            })
        };
        let linear = |factor: f32, add: f32| {
            std::array::from_fn(|row| {
                std::array::from_fn(|at| match at {
                    3 => add,
                    _ if at == row => factor,
                    _ => 0.0,
                })
            })
        };
        out.push(match name {
            "blur" => {
                let radius = if value.is_empty() {
                    0.0
                } else {
                    length(value, units)?.px()?
                };
                Filter::Blur(radius.clamp(0.0, MAX_BLUR))
            }
            "opacity" => Filter::Opacity(amount()?.min(1.0)),
            "grayscale" => Filter::Colors(saturate(1.0 - amount()?.min(1.0))),
            "saturate" => Filter::Colors(saturate(amount()?)),
            "brightness" => Filter::Colors(linear(amount()?, 0.0)),
            "contrast" => {
                let by = amount()?;
                Filter::Colors(linear(by, 0.5 - 0.5 * by))
            }
            "invert" => {
                let by = amount()?.min(1.0);
                Filter::Colors(linear(1.0 - 2.0 * by, by))
            }
            "sepia" => {
                let by = amount()?.min(1.0);
                let full = [
                    [0.393, 0.769, 0.189],
                    [0.349, 0.686, 0.168],
                    [0.272, 0.534, 0.131],
                ];
                Filter::Colors(std::array::from_fn(|row| {
                    std::array::from_fn(|at| match at {
                        3 => 0.0,
                        _ => full[row][at] * by + if at == row { 1.0 - by } else { 0.0 },
                    })
                }))
            }
            "hue-rotate" => {
                let (sin, cos) = angle(value)?.sin_cos();
                let grey = [0.213, 0.715, 0.072];
                let side = [
                    [-0.213, -0.715, 0.928],
                    [0.143, 0.140, -0.283],
                    [-0.787, 0.715, 0.072],
                ];
                Filter::Colors(std::array::from_fn(|row| {
                    std::array::from_fn(|at| match at {
                        3 => 0.0,
                        _ => {
                            let own = if at == row { 1.0 } else { 0.0 };
                            grey[at] + cos * (own - grey[at]) + sin * side[row][at]
                        }
                    })
                }))
            }
            "drop-shadow" => Filter::Shadow(*shadows(value, units, color)?.first()?),
            _ => return None,
        });
    }
    Some(out)
}

/// `a b c d / e f g h`, from the top left corner clockwise.
fn radius(text: &str, units: Units) -> Option<[(Size, Size); 4]> {
    let end = find(text, b"/");
    let four = |text: &str| {
        let sizes: Vec<Size> = words(text)
            .into_iter()
            .map(|word| length(word, units))
            .collect::<Option<_>>()?;
        Some(match sizes[..] {
            [a] => [a; 4],
            [a, b] => [a, b, a, b],
            [a, b, c] => [a, b, c, b],
            [a, b, c, d] => [a, b, c, d],
            _ => return None,
        })
    };
    let x = four(&text[..end])?;
    let y = match text.get(end + 1..) {
        Some(text) => four(text)?,
        None => x,
    };
    Some(std::array::from_fn(|at| (x[at], y[at])))
}

/// Which corner a name such as `border-top-left-radius` or `border-start-end-radius` means.
fn corner(name: &str, rtl: bool) -> Option<usize> {
    let name = name.strip_prefix("border-")?.strip_suffix("-radius")?;
    let (block, inline) = name.split_once('-')?;
    let bottom = matches!(block, "bottom" | "end");
    let right = match inline {
        "right" => true,
        "left" => false,
        _ => (inline == "end") != rtl,
    };
    Some(match (bottom, right) {
        (false, false) => 0,
        (false, true) => 1,
        (true, true) => 2,
        (true, false) => 3,
    })
}

/// Puts the properties together. `lines` and `opacity` were read before.
pub(crate) fn build(
    raw: &[(Box<str>, Box<str>)],
    lines: Edges<LineKind>,
    opacity: f32,
    style: &Style,
    parent: &Style,
    units: Units,
) -> Option<Box<Decor>> {
    if raw.is_empty() && lines == PLAIN.lines && opacity == 1.0 {
        return None;
    }
    let units = Units {
        em: style.font_size,
        ..units
    };
    let above = parent.decor();
    let color = style.color;
    let mut decor = Decor {
        lines,
        opacity,
        ..PLAIN.clone()
    };
    let mut background = Lists::new(Area::Padding);
    let mut mask = Lists::new(Area::Border);
    let (mut inherited, mut turned) = (None, [const { Vec::new() }; 3]);
    for (name, value) in raw {
        let lower = value.to_ascii_lowercase();
        let inherit = lower == "inherit";
        let reset = matches!(&*lower, "initial" | "unset");
        if let Some(rest) = name.strip_prefix("background") {
            inherited = inherit.then_some(above);
            match reset {
                true if rest.is_empty() => background = Lists::new(Area::Padding),
                true if rest == "-image" => background.pictures.clear(),
                true => {}
                false => background.apply(rest.trim_start_matches('-'), value, units, color),
            }
            continue;
        }
        if let Some(rest) = name.strip_prefix("mask") {
            mask.apply(rest.trim_start_matches('-'), value, units, color);
            continue;
        }
        match &**name {
            "border-radius" => {
                decor.radius = match (inherit, reset) {
                    (true, _) => above.radius,
                    (_, true) => PLAIN.radius,
                    _ => radius(&lower, units).unwrap_or(decor.radius),
                }
            }
            "box-shadow" => {
                decor.shadows = match (inherit, reset) {
                    (true, _) => above.shadows.clone(),
                    (_, true) => Vec::new(),
                    _ => shadows(&lower, units, color).unwrap_or(decor.shadows),
                }
            }
            "transform" if reset => decor.transform = Vec::new(),
            "transform" => {
                decor.transform = transform(&lower, units).unwrap_or(decor.transform);
            }
            "translate" | "rotate" | "scale" => {
                let at = match &**name {
                    "translate" => 0,
                    "rotate" => 1,
                    _ => 2,
                };
                turned[at] = step(name, &lower, units).unwrap_or_default();
            }
            "transform-origin" => {
                let words = words(&lower);
                // The third value is the depth.
                let flat = &words[..words.len().min(2)];
                decor.origin = position(flat, units).unwrap_or(decor.origin);
            }
            "backface-visibility" => decor.no_back = lower == "hidden",
            "filter" if reset => decor.filters = Vec::new(),
            "filter" => decor.filters = filters(&lower, units, color).unwrap_or(decor.filters),
            "object-fit" => {
                decor.fit = match &*lower {
                    "contain" => Fit::Contain,
                    "cover" => Fit::Cover,
                    "none" => Fit::None,
                    "scale-down" => Fit::ScaleDown,
                    "inherit" => above.fit,
                    _ => Fit::Fill,
                }
            }
            "object-position" => {
                decor.position = position(&words(&lower), units).unwrap_or(decor.position);
            }
            _ => {
                let one = match &words(&lower)[..] {
                    [both] => length(both, units).map(|both| (both, both)),
                    [x, y] => length(x, units).zip(length(y, units)),
                    _ => None,
                };
                if let (Some(at), Some(one)) = (corner(name, style.rtl), one) {
                    decor.radius[at] = one;
                }
            }
        }
    }
    let [mut steps, turn, scale] = turned;
    steps.extend(turn.into_iter().chain(scale));
    decor.transform.splice(0..0, steps);
    decor.color_clip = background.color_clip();
    decor.layers = background.layers();
    decor.masks = mask.layers();
    if let Some(above) = inherited {
        decor.layers = above.layers.clone();
    }
    if !style.display.is_box() {
        decor.transform.clear();
    }
    (decor != PLAIN).then(|| Box::new(decor))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Viewport;

    fn decor(css: &str) -> Decor {
        let view = Viewport {
            width: 1000.0,
            height: 500.0,
        };
        let doc = fang_html::parse("<div><p>x");
        let css = format!("div{{border-radius:7px}} p{{color:lime; font-size:10px; {css}}}");
        let sheet = crate::Stylesheet::parse(&css, view);
        let styles = crate::compute(&doc, &[sheet], view);
        styles.get(doc.find("p").unwrap()).decor().clone()
    }

    fn address(layer: &Layer) -> &str {
        match &layer.picture {
            Picture::Url(url) => url,
            Picture::Gradient(_) => "gradient",
        }
    }

    #[test]
    fn reads_backgrounds() {
        let css = "background: url( 'A b.png' ) no-repeat right 5px top/50% auto fixed, \
                   linear-gradient(red, blue) content-box, URL(c.png) #fff";
        let layers = decor(css).layers;
        assert_eq!(layers.len(), 3);
        assert_eq!(address(&layers[0]), "A b.png");
        assert_eq!(layers[0].repeat, (Repeat::Once, Repeat::Once));
        assert_eq!(layers[0].position.0, Size::Calc(-5.0, 1.0));
        let half = LayerSize::Sizes(Size::Percent(0.5), Size::Auto);
        assert!(layers[0].size == half && layers[0].fixed);
        assert_eq!(
            (layers[1].origin, layers[1].clip),
            (Area::Content, Area::Content)
        );
        assert_eq!(
            (layers[2].origin, layers[2].clip),
            (Area::Padding, Area::Border)
        );
        // Later parts change what the short form said, and short lists begin again.
        let css = "background-size: 1px; background: url(a), url(b), url(c); \
                   background-size: cover, contain; background-position-y: bottom";
        let layers = decor(css).layers;
        let sizes: Vec<_> = layers.iter().map(|layer| layer.size).collect();
        assert_eq!(
            sizes,
            [LayerSize::Cover, LayerSize::Contain, LayerSize::Cover]
        );
        assert_eq!(layers[1].position, (Size::Percent(0.0), Size::Percent(1.0)));
        assert!(
            decor("background: url(a); background: red")
                .layers
                .is_empty()
        );
        assert!(decor("background-image: url(a); background-image: none") == PLAIN);
        assert!(decor("background-image: url(); background-size: x") == PLAIN);
        let set = "background-image: image-set('a.png' 1x, 'b.png' 2x)";
        assert_eq!(address(&decor(set).layers[0]), "a.png");
        let many = format!("background-image: url(a){}", ", url(a)".repeat(999));
        assert_eq!(decor(&many).layers.len(), MAX_LIST);
        assert_eq!(
            decor("mask: url(a) 50% 50% / contain no-repeat")
                .masks
                .len(),
            1
        );
    }

    #[test]
    fn reads_corners_and_shadows() {
        let px = |x, y| (Size::Px(x), Size::Px(y));
        let found = decor("border-radius: 1px 2px / 1em; border-end-start-radius: 9px 8px");
        assert_eq!(
            found.radius,
            [px(1.0, 10.0), px(2.0, 10.0), px(1.0, 10.0), px(9.0, 8.0)]
        );
        assert_eq!(decor("border-radius: inherit").radius, [px(7.0, 7.0); 4]);
        let css = "box-shadow: 0 0 #0000, inset 1px 2px 3px 4px, 0 1px 999px rgb(0 0 0 / 5%)";
        let found = decor(css).shadows;
        assert_eq!(found.len(), 2);
        assert!(found[0].inset && found[0].spread == 4.0);
        assert_eq!(found[0].color, Color::rgb(0xff00));
        assert_eq!(found[1].blur, MAX_BLUR);
        assert!(decor("box-shadow: 0 0 red; box-shadow: 1px") != PLAIN);
        assert!(decor("box-shadow: 0 0 red; box-shadow: none") == PLAIN);
    }

    #[test]
    fn reads_transforms_and_filters() {
        let css = "transform: translate(-50%, 5px) scale(2) translateZ(0) rotate(0)";
        let found = decor(css).transform;
        assert_eq!(
            found,
            [
                Step::Move(Size::Percent(-0.5), Size::Px(5.0)),
                Step::Scale(2.0, 2.0)
            ]
        );
        assert!(decor("transform: translate3d(0, 0, 0)") == PLAIN);
        let found = decor("scale: 50%; translate: 1px 2px; transform: matrix(1,0,1,1,0,0)");
        assert_eq!(found.transform.len(), 3);
        assert_eq!(found.transform[1], Step::Scale(0.5, 0.5));
        let found = decor("filter: grayscale() blur(1em) opacity(50%)").filters;
        assert_eq!(found[1..], [Filter::Blur(10.0), Filter::Opacity(0.5)]);
        let Filter::Colors(rows) = found[0] else {
            panic!("not a colour filter")
        };
        assert!((rows[0].iter().sum::<f32>() - 1.0).abs() < 1e-4);
        for bad in [
            "transform: rotate(5px)",
            "filter: url(x)",
            "transform: matrix(1)",
        ] {
            assert!(decor(bad) == PLAIN, "{bad}");
        }
    }

    #[test]
    fn keeps_opacity_of_boxes_apart() {
        assert_eq!(decor("opacity: .5; opacity: .25").opacity, 0.25);
        assert_eq!(decor("display: inline; opacity: .5").opacity, 1.0);
        let found = decor("border: 1px dashed; border-left-style: double");
        assert_eq!(
            (found.lines.top, found.lines.left),
            (LineKind::Dashed, LineKind::Double)
        );
    }
}
