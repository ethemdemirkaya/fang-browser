//! Values between those of two styles, for things that move.

use crate::decor::{Decor, Filter, LayerSize, Shadow, Step};
use crate::style::{Edges, LineHeight, Style};
use crate::value::{Color, Size, number};
use crate::vector::VectorValue;

/// Something that can change little by little. The number is a side or corner, from the top and
/// clockwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    Opacity,
    Transform,
    Origin,
    Filter,
    Shadow,
    Color,
    Background,
    BackgroundPosition,
    BackgroundSize,
    BorderColor(u8),
    LineColor,
    LetterFill,
    TextShadow,
    /// All values for the shapes of drawings.
    Vector,
    Visibility,
    Radius(u8),
    Width,
    Height,
    MinWidth,
    MinHeight,
    MaxWidth,
    MaxHeight,
    Margin(u8),
    Padding(u8),
    Border(u8),
    Inset(u8),
    RowGap,
    ColumnGap,
    Grow,
    Shrink,
    Basis,
    FontSize,
    LineHeight,
    LetterSpacing,
    WordSpacing,
    Indent,
}

use Field as F;

pub(crate) const FIELDS: [Field; 54] = [
    F::Opacity,
    F::Transform,
    F::Origin,
    F::Filter,
    F::Shadow,
    F::Color,
    F::Background,
    F::BackgroundPosition,
    F::BackgroundSize,
    F::BorderColor(0),
    F::BorderColor(1),
    F::BorderColor(2),
    F::BorderColor(3),
    F::LineColor,
    F::LetterFill,
    F::TextShadow,
    F::Vector,
    F::Visibility,
    F::Radius(0),
    F::Radius(1),
    F::Radius(2),
    F::Radius(3),
    F::Width,
    F::Height,
    F::MinWidth,
    F::MinHeight,
    F::MaxWidth,
    F::MaxHeight,
    F::Margin(0),
    F::Margin(1),
    F::Margin(2),
    F::Margin(3),
    F::Padding(0),
    F::Padding(1),
    F::Padding(2),
    F::Padding(3),
    F::Border(0),
    F::Border(1),
    F::Border(2),
    F::Border(3),
    F::Inset(0),
    F::Inset(1),
    F::Inset(2),
    F::Inset(3),
    F::RowGap,
    F::ColumnGap,
    F::Grow,
    F::Shrink,
    F::Basis,
    F::FontSize,
    F::LineHeight,
    F::LetterSpacing,
    F::WordSpacing,
    F::Indent,
];

const RADII: [&str; 4] = [
    "border-top-left-radius",
    "border-top-right-radius",
    "border-bottom-right-radius",
    "border-bottom-left-radius",
];

/// Whether `rest` of a name such as `margin-left` means this side.
fn is_side(rest: &str, side: u8) -> bool {
    let sides: &[u8] = match rest {
        "" => &[0, 1, 2, 3],
        "top" => &[0],
        "right" | "inline-end" => &[1],
        "bottom" => &[2],
        "left" | "inline-start" => &[3],
        "block" => &[0, 2],
        "inline" => &[1, 3],
        _ => &[],
    };
    sides.contains(&side)
}

impl Field {
    /// Whether a property changes this.
    pub fn is_in(self, name: &str) -> bool {
        if name == "all" {
            return true;
        }
        // "margin-left" without "margin" is "left".
        let after = |start: &str| Some(name.strip_prefix(start)?.trim_start_matches('-'));
        let side = |start: &str, side| after(start).is_some_and(|rest| is_side(rest, side));
        match self {
            F::Opacity => name == "opacity",
            F::Transform => matches!(name, "transform" | "translate" | "rotate" | "scale"),
            F::Origin => name == "transform-origin",
            F::Filter => name == "filter",
            F::Shadow => name == "box-shadow",
            F::Color => name == "color",
            F::Background => matches!(name, "background" | "background-color"),
            F::BackgroundPosition => {
                name == "background" || name.starts_with("background-position")
            }
            F::BackgroundSize => matches!(name, "background" | "background-size"),
            F::BorderColor(at) => {
                let rest = after("border").map(|rest| rest.trim_end_matches("color"));
                rest.is_some_and(|rest| is_side(rest.trim_end_matches('-'), at))
            }
            F::LineColor => matches!(name, "text-decoration" | "text-decoration-color"),
            F::LetterFill => name == "-webkit-text-fill-color",
            F::TextShadow => name == "text-shadow",
            F::Vector => crate::vector::name(name).is_some(),
            F::Visibility => name == "visibility",
            F::Radius(at) => name == "border-radius" || name == RADII[usize::from(at)],
            F::Width => name == "width",
            F::Height => name == "height",
            F::MinWidth => name == "min-width",
            F::MinHeight => name == "min-height",
            F::MaxWidth => name == "max-width",
            F::MaxHeight => name == "max-height",
            F::Margin(at) => side("margin", at),
            F::Padding(at) => side("padding", at),
            F::Border(at) => {
                let rest = after("border").map(|rest| rest.trim_end_matches("width"));
                rest.is_some_and(|rest| is_side(rest.trim_end_matches('-'), at))
            }
            F::Inset(at) => side("inset", at) || !name.is_empty() && is_side(name, at),
            F::RowGap => matches!(name, "gap" | "row-gap"),
            F::ColumnGap => matches!(name, "gap" | "column-gap"),
            F::Grow => matches!(name, "flex" | "flex-grow"),
            F::Shrink => matches!(name, "flex" | "flex-shrink"),
            F::Basis => matches!(name, "flex" | "flex-basis"),
            F::FontSize => matches!(name, "font" | "font-size"),
            F::LineHeight => matches!(name, "font" | "line-height"),
            F::LetterSpacing => name == "letter-spacing",
            F::WordSpacing => name == "word-spacing",
            F::Indent => name == "text-indent",
        }
    }

    /// The name of the property. One for all sides is enough where they can differ.
    pub fn name(self) -> &'static str {
        let side = |names: [&'static str; 4], at: u8| names[usize::from(at)];
        match self {
            F::Opacity => "opacity",
            F::Transform => "transform",
            F::Origin => "transform-origin",
            F::Filter => "filter",
            F::Shadow => "box-shadow",
            F::Color => "color",
            F::Background => "background-color",
            F::BackgroundPosition => "background-position",
            F::BackgroundSize => "background-size",
            F::BorderColor(at) => side(
                [
                    "border-top-color",
                    "border-right-color",
                    "border-bottom-color",
                    "border-left-color",
                ],
                at,
            ),
            F::LineColor => "text-decoration-color",
            F::LetterFill => "-webkit-text-fill-color",
            F::TextShadow => "text-shadow",
            F::Vector => "stroke-dashoffset",
            F::Visibility => "visibility",
            F::Radius(at) => side(RADII, at),
            F::Width => "width",
            F::Height => "height",
            F::MinWidth => "min-width",
            F::MinHeight => "min-height",
            F::MaxWidth => "max-width",
            F::MaxHeight => "max-height",
            F::Margin(at) => side(
                ["margin-top", "margin-right", "margin-bottom", "margin-left"],
                at,
            ),
            F::Padding(at) => side(
                [
                    "padding-top",
                    "padding-right",
                    "padding-bottom",
                    "padding-left",
                ],
                at,
            ),
            F::Border(at) => side(
                [
                    "border-top-width",
                    "border-right-width",
                    "border-bottom-width",
                    "border-left-width",
                ],
                at,
            ),
            F::Inset(at) => side(["top", "right", "bottom", "left"], at),
            F::RowGap => "row-gap",
            F::ColumnGap => "column-gap",
            F::Grow => "flex-grow",
            F::Shrink => "flex-shrink",
            F::Basis => "flex-basis",
            F::FontSize => "font-size",
            F::LineHeight => "line-height",
            F::LetterSpacing => "letter-spacing",
            F::WordSpacing => "word-spacing",
            F::Indent => "text-indent",
        }
    }

    pub fn is_same(self, one: &Style, other: &Style) -> bool {
        self.run(one, other, Ask::Same)
    }

    /// Whether there is anything between the values of these styles.
    pub fn can_mix(self, one: &Style, other: &Style) -> bool {
        self.run(one, other, Ask::Mix(0.5, &mut Style::initial()))
    }

    /// Sets the value that lies between two others: 0 is the first one and 1 the other.
    pub fn mix(self, one: &Style, other: &Style, part: f32, out: &mut Style) {
        self.run(one, other, Ask::Mix(part, out));
    }

    fn run(self, a: &Style, b: &Style, ask: Ask) -> bool {
        let (rare_a, rare_b) = (a.rare(), b.rare());
        let (text_a, text_b) = (a.text(), b.text());
        let (decor_a, decor_b) = (a.decor(), b.decor());
        // Only what is not there already gets a copy of its own.
        macro_rules! plain {
            ($name:ident) => {
                one(&a.$name, &b.$name, ask, |s, v| s.$name = v)
            };
        }
        macro_rules! side {
            ($name:ident, $at:expr) => {
                one(get(&a.$name, $at), get(&b.$name, $at), ask, |s, v| {
                    *get_mut(&mut s.$name, $at) = v
                })
            };
        }
        macro_rules! decor {
            ($name:ident) => {
                one(&decor_a.$name, &decor_b.$name, ask, |s, v| {
                    s.decor_mut().$name = v
                })
            };
        }
        macro_rules! rare {
            ($name:ident) => {
                one(&rare_a.$name, &rare_b.$name, ask, |s, v| {
                    s.rare_mut().$name = v
                })
            };
        }
        macro_rules! text {
            ($name:ident) => {
                one(&text_a.$name, &text_b.$name, ask, |s, v| {
                    s.text_mut().$name = v
                })
            };
        }
        match self {
            F::Opacity => {
                // Of lines and of boxes. Only one of them is ever changed by a rule.
                let of = |style: &Style| (style.opacity, style.decor().opacity);
                one(&of(a), &of(b), ask, |s, (line, own)| {
                    s.opacity = line;
                    if s.decor().opacity != own {
                        s.decor_mut().opacity = own;
                    }
                })
            }
            F::Transform => decor!(transform),
            F::Origin => decor!(origin),
            F::Filter => decor!(filters),
            F::Shadow => decor!(shadows),
            F::Color => plain!(color),
            F::Background => plain!(background),
            F::BackgroundPosition => match ask {
                Ask::Same => layers(decor_a, decor_b, |a, b| a.position == b.position),
                Ask::Mix(part, out) => mix_layers(decor_a, decor_b, out, |a, b| {
                    a.position.mix(&b.position, part).map(|v| (v, b.size))
                }),
            },
            F::BackgroundSize => match ask {
                Ask::Same => layers(decor_a, decor_b, |a, b| a.size == b.size),
                Ask::Mix(part, out) => mix_layers(decor_a, decor_b, out, |a, b| {
                    a.size.mix(&b.size, part).map(|v| (b.position, v))
                }),
            },
            F::BorderColor(at) => {
                let of = |style: &Style| *get(&style.border_color, at);
                if let (None, None) = (of(a), of(b)) {
                    // The colour of the text, which changes on its own.
                    return true;
                }
                let full = |style: &Style| of(style).unwrap_or(style.color);
                one(&full(a), &full(b), ask, |s, v| {
                    *get_mut(&mut s.border_color, at) = Some(v)
                })
            }
            F::LineColor => plain!(line_color),
            F::LetterFill => text!(fill),
            F::TextShadow => text!(shadows),
            F::Vector => text!(vector),
            F::Visibility => match ask {
                Ask::Same => a.hidden == b.hidden,
                Ask::Mix(part, out) => {
                    out.hidden = match part {
                        ..=0.0 => a.hidden,
                        1.0.. => b.hidden,
                        _ => a.hidden && b.hidden,
                    };
                    true
                }
            },
            F::Radius(at) => {
                let at = usize::from(at);
                one(&decor_a.radius[at], &decor_b.radius[at], ask, |s, v| {
                    s.decor_mut().radius[at] = v
                })
            }
            F::Width => plain!(width),
            F::Height => plain!(height),
            F::MinWidth => plain!(min_width),
            F::MinHeight => plain!(min_height),
            F::MaxWidth => plain!(max_width),
            F::MaxHeight => plain!(max_height),
            F::Margin(at) => side!(margin, at),
            F::Padding(at) => side!(padding, at),
            F::Border(at) => side!(border, at),
            F::Inset(at) => one(
                get(&rare_a.inset, at),
                get(&rare_b.inset, at),
                ask,
                |s, v| *get_mut(&mut s.rare_mut().inset, at) = v,
            ),
            F::RowGap => rare!(row_gap),
            F::ColumnGap => rare!(column_gap),
            F::Grow => rare!(flex_grow),
            F::Shrink => rare!(flex_shrink),
            F::Basis => rare!(flex_basis),
            F::FontSize => plain!(font_size),
            F::LineHeight => plain!(line_height),
            F::LetterSpacing => text!(letter_spacing),
            F::WordSpacing => text!(word_spacing),
            F::Indent => text!(indent),
        }
    }
}

enum Ask<'a> {
    Same,
    Mix(f32, &'a mut Style),
}

/// Compares or mixes one value. Returns whether they are the same, or whether there is something
/// between them. If not, the change happens in the middle.
fn one<T: Mix + PartialEq + Clone>(
    a: &T,
    b: &T,
    ask: Ask,
    set: impl FnOnce(&mut Style, T),
) -> bool {
    match ask {
        Ask::Same => a == b,
        Ask::Mix(part, out) => {
            let mixed = a.mix(b, part);
            let can = mixed.is_some();
            let near = || if part < 0.5 { a.clone() } else { b.clone() };
            set(out, mixed.unwrap_or_else(near));
            can
        }
    }
}

fn get<T>(edges: &Edges<T>, side: u8) -> &T {
    match side {
        0 => &edges.top,
        1 => &edges.right,
        2 => &edges.bottom,
        _ => &edges.left,
    }
}

fn get_mut<T>(edges: &mut Edges<T>, side: u8) -> &mut T {
    match side {
        0 => &mut edges.top,
        1 => &mut edges.right,
        2 => &mut edges.bottom,
        _ => &mut edges.left,
    }
}

type Layer = crate::decor::Layer;

/// Compares the pictures behind boxes. Different pictures count as the same, because there is
/// nothing between them.
fn layers(a: &Decor, b: &Decor, same: impl Fn(&Layer, &Layer) -> bool) -> bool {
    a.layers.len() != b.layers.len() || a.layers.iter().zip(&b.layers).all(|(a, b)| same(a, b))
}

fn mix_layers(
    a: &Decor,
    b: &Decor,
    out: &mut Style,
    mix: impl Fn(&Layer, &Layer) -> Option<((Size, Size), LayerSize)>,
) -> bool {
    if a.layers.is_empty() || a.layers.len() != b.layers.len() {
        return false;
    }
    let both = a.layers.iter().zip(&b.layers);
    let Some(new) = both.map(|(a, b)| mix(a, b)).collect::<Option<Vec<_>>>() else {
        return false;
    };
    let size = |layer: &Layer| (layer.position, layer.size);
    if out.decor().layers.len() != new.len() {
        return true;
    }
    for ((at, new), old) in new.into_iter().enumerate().zip(&b.layers) {
        let layer = &mut out.decor_mut().layers[at];
        // Only one of both is changed here, and the other keeps what it has.
        if new.0 != size(old).0 {
            layer.position = new.0;
        }
        if new.1 != size(old).1 {
            layer.size = new.1;
        }
    }
    true
}

/// A value that has others between itself and another one.
trait Mix: Sized {
    fn mix(&self, to: &Self, part: f32) -> Option<Self>;
}

impl Mix for f32 {
    fn mix(&self, to: &Self, part: f32) -> Option<Self> {
        // Exact at both ends.
        Some(self * (1.0 - part) + to * part)
    }
}

impl<A: Mix, B: Mix> Mix for (A, B) {
    fn mix(&self, to: &Self, part: f32) -> Option<Self> {
        Some((self.0.mix(&to.0, part)?, self.1.mix(&to.1, part)?))
    }
}

impl Mix for Size {
    fn mix(&self, to: &Self, part: f32) -> Option<Self> {
        let split = |size: Self| match size {
            Self::Px(px) => Some((px, 0.0)),
            Self::Percent(part) => Some((0.0, part)),
            Self::Calc(px, part) => Some((px, part)),
            _ => None,
        };
        let (px, part) = split(*self)?.mix(&split(*to)?, part)?;
        Some(match (px, part) {
            (px, 0.0) => Self::Px(px),
            (0.0, part) => Self::Percent(part),
            (px, part) => Self::Calc(px, part),
        })
    }
}

impl Mix for Color {
    fn mix(&self, to: &Self, part: f32) -> Option<Self> {
        let alpha = f32::from(self.a).mix(&f32::from(to.a), part)?;
        if alpha <= 0.0 {
            return Some(Self::TRANSPARENT);
        }
        // Something transparent has no colour that would shine through on the way.
        let channel = |one: u8, other: u8| {
            let full = |color: u8, alpha: u8| f32::from(color) * f32::from(alpha);
            let sum = full(one, self.a) * (1.0 - part) + full(other, to.a) * part;
            (sum / alpha).round() as u8
        };
        Some(Self {
            r: channel(self.r, to.r),
            g: channel(self.g, to.g),
            b: channel(self.b, to.b),
            a: alpha.round() as u8,
        })
    }
}

impl Mix for Option<Color> {
    fn mix(&self, to: &Self, part: f32) -> Option<Self> {
        Some(Some((*self)?.mix(&(*to)?, part)?))
    }
}

impl Mix for LineHeight {
    fn mix(&self, to: &Self, part: f32) -> Option<Self> {
        Some(match (self, to) {
            (Self::Times(a), Self::Times(b)) => Self::Times(a.mix(b, part)?),
            (Self::Px(a), Self::Px(b)) => Self::Px(a.mix(b, part)?),
            _ => return None,
        })
    }
}

impl Mix for LayerSize {
    fn mix(&self, to: &Self, part: f32) -> Option<Self> {
        match (self, to) {
            (Self::Sizes(x, y), Self::Sizes(to_x, to_y)) => {
                // "auto" on both sides stays.
                let side = |a: &Size, b: &Size| match a == b {
                    true => Some(*a),
                    false => a.mix(b, part),
                };
                Some(Self::Sizes(side(x, to_x)?, side(y, to_y)?))
            }
            _ => (self == to).then_some(*self),
        }
    }
}

/// Lists of the same things. A shorter one goes on with things that do nothing.
fn lists<T: Clone>(
    a: &[T],
    b: &[T],
    nothing: impl Fn(&T) -> T,
    mix: impl Fn(&T, &T) -> Option<T>,
) -> Option<Vec<T>> {
    let pair = |at: usize| match (a.get(at), b.get(at)) {
        (Some(a), Some(b)) => mix(a, b),
        (Some(a), None) => mix(a, &nothing(a)),
        (None, Some(b)) => mix(&nothing(b), b),
        (None, None) => None,
    };
    (0..a.len().max(b.len())).map(pair).collect()
}

impl Mix for Shadow {
    fn mix(&self, to: &Self, part: f32) -> Option<Self> {
        (self.inset == to.inset).then_some(())?;
        let mix = |a: f32, b: f32| a * (1.0 - part) + b * part;
        Some(Self {
            x: mix(self.x, to.x),
            y: mix(self.y, to.y),
            blur: mix(self.blur, to.blur).max(0.0),
            spread: mix(self.spread, to.spread),
            color: self.color.mix(&to.color, part)?,
            inset: self.inset,
        })
    }
}

fn no_shadow(like: &Shadow) -> Shadow {
    Shadow {
        x: 0.0,
        y: 0.0,
        blur: 0.0,
        spread: 0.0,
        color: Color::TRANSPARENT,
        inset: like.inset,
    }
}

impl Mix for Vec<Shadow> {
    fn mix(&self, to: &Self, part: f32) -> Option<Self> {
        lists(self, to, no_shadow, |a, b| a.mix(b, part))
    }
}

impl Mix for Vec<Filter> {
    fn mix(&self, to: &Self, part: f32) -> Option<Self> {
        let nothing = |filter: &Filter| match filter {
            Filter::Blur(_) => Filter::Blur(0.0),
            Filter::Opacity(_) => Filter::Opacity(1.0),
            Filter::Colors(_) => Filter::Colors(std::array::from_fn(|row| {
                std::array::from_fn(|at| f32::from(u8::from(row == at)))
            })),
            Filter::Shadow(shadow) => Filter::Shadow(no_shadow(shadow)),
        };
        lists(self, to, nothing, |a, b| {
            Some(match (a, b) {
                (Filter::Blur(a), Filter::Blur(b)) => Filter::Blur(a.mix(b, part)?.max(0.0)),
                (Filter::Opacity(a), Filter::Opacity(b)) => {
                    Filter::Opacity(a.mix(b, part)?.clamp(0.0, 1.0))
                }
                (Filter::Colors(a), Filter::Colors(b)) => {
                    Filter::Colors(std::array::from_fn(|row| {
                        std::array::from_fn(|at| a[row][at] * (1.0 - part) + b[row][at] * part)
                    }))
                }
                (Filter::Shadow(a), Filter::Shadow(b)) => Filter::Shadow(a.mix(b, part)?),
                _ => return None,
            })
        })
    }
}

impl Step {
    fn is_like(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }

    /// The step of the same kind that does nothing.
    fn nothing(&self) -> Self {
        match self {
            Self::Move(..) => Self::Move(Size::ZERO, Size::ZERO),
            Self::Scale(..) => Self::Scale(1.0, 1.0),
            Self::Turn(_) => Self::Turn(0.0),
            Self::TurnX(_) => Self::TurnX(0.0),
            Self::TurnY(_) => Self::TurnY(0.0),
            Self::Skew(..) => Self::Skew(0.0, 0.0),
            Self::Matrix(_) => Self::Matrix([1.0, 0.0, 0.0, 1.0]),
        }
    }

    fn mix(&self, to: &Self, part: f32) -> Option<Self> {
        let mix = |a: f32, b: f32| a * (1.0 - part) + b * part;
        Some(match (self, to) {
            (Self::Move(x, y), Self::Move(to_x, to_y)) => {
                Self::Move(x.mix(to_x, part)?, y.mix(to_y, part)?)
            }
            (Self::Scale(x, y), Self::Scale(to_x, to_y)) => {
                Self::Scale(mix(*x, *to_x), mix(*y, *to_y))
            }
            (Self::Turn(a), Self::Turn(b)) => Self::Turn(mix(*a, *b)),
            (Self::TurnX(a), Self::TurnX(b)) => Self::TurnX(mix(*a, *b)),
            (Self::TurnY(a), Self::TurnY(b)) => Self::TurnY(mix(*a, *b)),
            (Self::Skew(x, y), Self::Skew(to_x, to_y)) => {
                Self::Skew(mix(*x, *to_x), mix(*y, *to_y))
            }
            (Self::Matrix(a), Self::Matrix(b)) => Self::Matrix(between(*a, *b, part)),
            _ => return None,
        })
    }
}

/// Angle, size and slant of two matrices are mixed apart, so that something that turns does not
/// get smaller on the way.
fn between(a: [f32; 4], b: [f32; 4], part: f32) -> [f32; 4] {
    // The matrix is a turn, then a slant, then a change of the size.
    let split = |[a, b, c, d]: [f32; 4]| {
        let width = a.hypot(b);
        if width == 0.0 {
            return None;
        }
        let (cos, sin) = (a / width, b / width);
        let slant = cos * c + sin * d;
        let height = cos * d - sin * c;
        (height != 0.0).then_some((sin.atan2(cos), width, slant / height, height))
    };
    let mix = |a: f32, b: f32| a * (1.0 - part) + b * part;
    let (Some(one), Some(other)) = (split(a), split(b)) else {
        return std::array::from_fn(|at| mix(a[at], b[at]));
    };
    // The short way around.
    let mut to = other.0;
    if (to - one.0).abs() > std::f32::consts::PI {
        to -= std::f32::consts::TAU.copysign(to - one.0);
    }
    let (sin, cos) = mix(one.0, to).sin_cos();
    let (width, height) = (mix(one.1, other.1), mix(one.3, other.3));
    let slant = mix(one.2, other.2) * height;
    [
        cos * width,
        sin * width,
        cos * slant - sin * height,
        sin * slant + cos * height,
    ]
}

impl Mix for Vec<Step> {
    fn mix(&self, to: &Self, part: f32) -> Option<Self> {
        let (mut a, mut b) = (&self[..], &to[..]);
        let mut out = Vec::with_capacity(a.len().max(b.len()));
        // Steps that do nothing are not in the lists, so they are put back where one is missing.
        while !a.is_empty() || !b.is_empty() {
            let alike = |list: &[Step], step: &Step| list.iter().any(|own| own.is_like(step));
            match (a.first(), b.first()) {
                (Some(one), Some(other)) if one.is_like(other) => {
                    out.push(one.mix(other, part)?);
                    (a, b) = (&a[1..], &b[1..]);
                }
                (Some(one), other) if other.is_none() || !alike(b, one) => {
                    out.push(one.mix(&one.nothing(), part)?);
                    a = &a[1..];
                }
                (one, Some(other)) if one.is_none() || !alike(a, other) => {
                    out.push(other.nothing().mix(other, part)?);
                    b = &b[1..];
                }
                // The same steps in another order.
                _ => return None,
            }
        }
        Some(out)
    }
}

impl Mix for Vec<VectorValue> {
    fn mix(&self, to: &Self, part: f32) -> Option<Self> {
        let mut any = false;
        let mix = |value: &VectorValue| {
            let mut value = value.clone();
            let old = self.iter().find(|old| old.name == value.name);
            let old = old.filter(|old| old.value != value.value);
            if let Some(mixed) = old.and_then(|old| texts(&old.value, &value.value, part)) {
                (value.value, any) = (mixed.into(), true);
            }
            value
        };
        let out = to.iter().map(mix).collect();
        any.then_some(out)
    }
}

/// Mixes the numbers or colours in two values that are alike apart from them.
fn texts(a: &str, b: &str, part: f32) -> Option<String> {
    if let (Some(a), Some(b)) = (Color::parse(a), Color::parse(b)) {
        let Color { r, g, b, a } = a.mix(&b, part)?;
        return Some(format!("rgba({r},{g},{b},{:.4})", f32::from(a) / 255.0));
    }
    let words = |text: &str| -> Vec<String> {
        let words = text.split([' ', ',']).filter(|word| !word.is_empty());
        words.map(str::to_owned).collect()
    };
    let split = |word: &str| {
        let is_unit = |c: char| c.is_ascii_alphabetic() || c == '%';
        let (value, unit) = word.split_at(word.find(is_unit).unwrap_or(word.len()));
        Some((number(value)?, unit.to_owned()))
    };
    let (a, b) = (words(a), words(b));
    if a.is_empty() || b.is_empty() {
        return None;
    }
    // Patterns of dashes start again, so the shorter one does too.
    let mixed = (0..a.len().max(b.len())).map(|at| {
        let (one, unit) = split(&a[at % a.len()])?;
        let (other, to_unit) = split(&b[at % b.len()])?;
        let unit = match (one, other) {
            _ if unit == to_unit => unit,
            (0.0, _) => to_unit,
            (_, 0.0) => unit,
            _ => match (&*unit, &*to_unit) {
                ("", "px") | ("px", "") => "px".into(),
                _ => return None,
            },
        };
        Some(format!("{}{unit}", one * (1.0 - part) + other * part))
    });
    Some(mixed.collect::<Option<Vec<_>>>()?.join(" "))
}

/// Values that children get from their parents.
const INHERITED: [Field; 10] = [
    F::Color,
    F::LineColor,
    F::LetterFill,
    F::TextShadow,
    F::Vector,
    F::Visibility,
    F::FontSize,
    F::LineHeight,
    F::LetterSpacing,
    F::WordSpacing,
];

impl Field {
    pub fn is_inherited(self) -> bool {
        self == F::Opacity || INHERITED.contains(&self)
    }
}

/// Lets `child` have what moves in its parent, which was `old` and is now `new`. Values that are
/// the same as those of the parent were inherited.
pub(crate) fn pass_on(old: &Style, new: &Style, child: &mut Style) {
    for field in INHERITED {
        if !field.is_same(old, new) && field.is_same(old, child) {
            field.mix(new, new, 1.0, child);
        }
    }
    if let (Some(old), Some(new)) = (&old.text().fill, &new.text().fill)
        && old != new
        && child.text().fill == Some(*old)
    {
        child.text_mut().fill = Some(*new);
    }
    if old.opacity != new.opacity {
        child.opacity = match old.opacity {
            0.0 => new.opacity,
            old => (child.opacity / old * new.opacity).min(1.0),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Stylesheet, Viewport, compute};

    fn style(css: &str) -> Style {
        let view = Viewport {
            width: 100.0,
            height: 100.0,
        };
        let doc = fang_html::parse("<p>");
        let styles = compute(
            &doc,
            &[Stylesheet::parse(&format!("p{{{css}}}"), view)],
            view,
        );
        styles.get(doc.find("p").unwrap()).clone()
    }

    fn half(field: Field, from: &str, to: &str) -> Option<Style> {
        let (from, to) = (style(from), style(to));
        let mut out = to.clone();
        assert!(!field.is_same(&from, &to));
        field.mix(&from, &to, 0.5, &mut out);
        field.can_mix(&from, &to).then_some(out)
    }

    #[test]
    fn knows_the_fields_of_properties() {
        let fields = |name: &str| FIELDS.iter().filter(|field| field.is_in(name)).count();
        for (name, count) in [
            ("all", FIELDS.len()),
            ("margin", 4),
            ("margin-left", 1),
            ("padding-inline", 2),
            ("border", 8),
            ("border-color", 4),
            ("border-top", 2),
            ("border-left-width", 1),
            ("border-radius", 4),
            ("top", 1),
            ("inset", 4),
            ("gap", 2),
            ("background", 3),
            ("scale", 1),
            ("stroke-width", 1),
            ("display", 0),
            ("--x", 0),
            ("", 0),
        ] {
            assert_eq!(fields(name), count, "{name}");
        }
    }

    #[test]
    fn mixes_values() {
        let found = half(F::Width, "width:10px", "width:50%").unwrap();
        assert_eq!(found.width, Size::Calc(5.0, 0.25));
        assert_eq!(half(F::Width, "width:10px", "width:auto"), None);
        let found = half(F::Background, "", "background:red").unwrap();
        assert_eq!((found.background.r, found.background.a), (255, 128));
        let found = half(F::Opacity, "opacity:0", "").unwrap();
        assert_eq!(found.decor().opacity, 0.5);
        let found = half(F::Shadow, "", "box-shadow:0 4px 8px red").unwrap();
        assert_eq!(
            (found.decor().shadows[0].y, found.decor().shadows[0].color.a),
            (2.0, 128)
        );
        let found = half(F::Filter, "filter:blur(4px)", "").unwrap();
        assert_eq!(found.decor().filters, [Filter::Blur(2.0)]);
        let found = half(
            F::Vector,
            "stroke-dasharray:1, 200",
            "stroke-dasharray:89 200px",
        );
        assert_eq!(&*found.unwrap().text().vector[0].value, "45 200px");
        let found = half(F::Vector, "fill:#000", "fill:#ff0000").unwrap();
        assert_eq!(&*found.text().vector[0].value, "rgba(128,0,0,1.0000)");
        let css = |at| format!("background:linear-gradient(red,blue);background-position:{at}px 0");
        let found = half(F::BackgroundPosition, &css(-10), &css(30)).unwrap();
        assert_eq!(found.decor().layers[0].position.0, Size::Px(10.0));
        let found = half(
            F::BorderColor(3),
            "border:1px solid",
            "border:1px solid red",
        )
        .unwrap();
        assert_eq!(found.border_color.left, Some(Color::rgb(0x800000)));
        let both = half(F::Visibility, "visibility:hidden", "").unwrap();
        assert!(!both.hidden);
    }

    #[test]
    fn mixes_transforms() {
        let turned = |from: &str, to: &str| {
            let (from, to) = (format!("transform:{from}"), format!("transform:{to}"));
            Some(half(F::Transform, &from, &to)?.decor().transform.clone())
        };
        let pi = std::f32::consts::PI;
        assert_eq!(
            turned("rotate(0)", "rotate(360deg)"),
            Some(vec![Step::Turn(pi)])
        );
        assert_eq!(
            turned("none", "scale(2) translateX(4px)").unwrap()[0],
            Step::Scale(1.5, 1.5)
        );
        // The step that does nothing was left out by the parser.
        let found = turned(
            "translateX(0) rotate(90deg)",
            "translateX(8px) rotate(90deg)",
        );
        assert_eq!(found.unwrap()[0], Step::Move(Size::Px(4.0), Size::Px(0.0)));
        assert_eq!(
            turned("scale(2) rotate(1deg)", "rotate(1deg) scale(2)"),
            None
        );
        let Step::Matrix(found) = turned("matrix(1,0,0,1,0,0)", "matrix(0,2,-2,0,0,0)").unwrap()[0]
        else {
            panic!("no matrix")
        };
        // Half a quarter turn, one and a half times as large.
        let side = 1.5 * (pi / 4.0).cos();
        assert!(
            found
                .iter()
                .zip([side, side, -side, side])
                .all(|(a, b)| (a - b).abs() < 1e-4)
        );
    }

    #[test]
    fn children_follow_their_parent() {
        let (old, new) = (style("color:red;opacity:.5"), style("color:blue;opacity:1"));
        let (mut child, mut other) = (style("color:red"), style("color:lime"));
        pass_on(&old, &new, &mut child);
        pass_on(&old, &new, &mut other);
        assert_eq!(
            (child.color, other.color),
            (Color::rgb(0xff), Color::rgb(0xff00))
        );
    }
}
