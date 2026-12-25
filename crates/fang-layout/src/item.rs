//! The parts of a laid out page.

use crate::Rect;
use fang_css::{Color, Edges, Filter, LineKind, Picture, Shadow};
use fang_dom::NodeId;
use fang_text::Font;
use std::sync::Arc;

/// What stands between a text and the next line, for copying.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum End {
    /// A new line begins there, or the next text is on the same line.
    #[default]
    Line,
    /// The line was full. There was a space.
    Space,
    /// The line was full in the middle of a word.
    Nothing,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Fill {
        rect: Rect,
        color: Color,
    },
    Text {
        x: f32,
        baseline: f32,
        text: Box<str>,
        font: Font,
        color: Color,
        end: End,
    },
    /// A picture, stretched to `rect`, or a control. Only the part inside `clip` is visible.
    Image {
        rect: Rect,
        clip: Rect,
        /// The `<img>`, `<input>` or similar.
        node: NodeId,
    },
    /// Everything that is not a plain rectangle.
    Shape(Box<Shape>),
    /// The items up to the matching [`Item::Close`] are changed together.
    Open(Box<Group>),
    Close,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    /// Only the part inside is visible.
    pub clip: Rect,
    pub paint: Paint,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Fill {
        area: Rounded,
        color: Color,
    },
    /// A picture behind a box, or a gradient.
    Picture {
        area: Rounded,
        tile: Tile,
        opacity: f32,
    },
    Border {
        /// The outer edge.
        area: Rounded,
        widths: Edges<f32>,
        colors: Edges<Color>,
        lines: Edges<LineKind>,
    },
    Shadow {
        /// The box that casts it, or that it falls into.
        area: Rounded,
        shadow: Shadow,
    },
    /// A line through text. A solid one is an [`Item::Fill`].
    Line {
        rect: Rect,
        color: Color,
        kind: LineKind,
    },
    TextShadow {
        x: f32,
        baseline: f32,
        text: Box<str>,
        font: Font,
        color: Color,
        blur: f32,
    },
}

/// A rectangle with round corners.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rounded {
    pub rect: Rect,
    /// Horizontal and vertical radius, from the top left corner clockwise.
    pub radii: [(f32, f32); 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub picture: Picture,
    /// The place of one picture. Without a size, nothing is known about the picture yet.
    pub rect: Rect,
    /// Distance to the next one, or 0 if there is only one.
    pub step: (f32, f32),
    /// The place is one in the window, not on the page.
    pub fixed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// Number of items inside.
    pub count: usize,
    /// Everything inside lies here, before `effect` moves it.
    pub bounds: Rect,
    /// Only this part of the result is visible.
    pub clip: Option<Rect>,
    pub effect: Effect,
    /// The box, if it moves.
    pub mover: Option<Mover>,
}

/// A box that changes little by little.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mover {
    /// That of [`fang_css::Moving`].
    pub tag: u16,
    /// Its place without `transform`, and the width that its padding refers to.
    pub rect: Rect,
    pub width: f32,
}

impl Group {
    pub(crate) fn new(effect: Effect) -> Self {
        Self {
            count: 0,
            bounds: Rect::default(),
            clip: None,
            effect,
            mover: None,
        }
    }

    /// Where the result can paint.
    pub fn outside(&self) -> Rect {
        let rect = match &self.effect {
            Effect::None => self.bounds,
            Effect::Round(area) => self.bounds.intersect(&area.rect),
            Effect::Mix {
                matrix, filters, ..
            } => {
                let reach = |filter: &Filter| match filter {
                    Filter::Blur(radius) => 3.0 * radius,
                    Filter::Shadow(shadow) => {
                        3.0 * shadow.blur + shadow.x.abs().max(shadow.y.abs())
                    }
                    _ => 0.0,
                };
                let rect = self.bounds.grow(filters.iter().map(reach).sum());
                matrix.map_or(rect, |matrix| matrix.bounds(rect))
            }
        };
        self.clip.map_or(rect, |clip| clip.intersect(&rect))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// What lies behind a box that moves. It is only kept together.
    None,
    /// Round corners cut everything inside.
    Round(Rounded),
    Mix {
        opacity: f32,
        matrix: Option<Matrix>,
        filters: Arc<[Filter]>,
        /// Pictures with the area where each of them counts.
        masks: Vec<(Rounded, Tile)>,
    },
}

/// `x' = a x + c y + e` and `y' = b x + d y + f`, on the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix(pub [f32; 6]);

impl Matrix {
    pub fn moving(x: f32, y: f32) -> Self {
        Self([1.0, 0.0, 0.0, 1.0, x, y])
    }

    /// First does `inner`, then this.
    pub fn then(self, inner: Self) -> Self {
        let ([a, b, c, d, ..], [ia, ib, ic, id, ie, jf]) = (self.0, inner.0);
        let (x, y) = self.apply(ie, jf);
        Self([
            a * ia + c * ib,
            b * ia + d * ib,
            a * ic + c * id,
            b * ic + d * id,
            x,
            y,
        ])
    }

    pub fn apply(self, x: f32, y: f32) -> (f32, f32) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }

    /// How much larger areas get. Below 0 they are also mirrored.
    pub fn size(self) -> f32 {
        let [a, b, c, d, ..] = self.0;
        a * d - b * c
    }

    pub fn inverse(self) -> Option<Self> {
        let [a, b, c, d, e, f] = self.0;
        let size = self.size();
        if !size.is_finite() || size.abs() < 1e-6 {
            return None;
        }
        let (a, b, c, d) = (d / size, -b / size, -c / size, a / size);
        Some(Self([a, b, c, d, -(a * e + c * f), -(b * e + d * f)]))
    }

    /// The smallest rectangle around the changed one.
    pub fn bounds(self, rect: Rect) -> Rect {
        let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
        let corners = [
            self.apply(rect.x, rect.y),
            self.apply(right, rect.y),
            self.apply(rect.x, bottom),
            self.apply(right, bottom),
        ];
        let least = |values: [f32; 4]| values.into_iter().fold(f32::INFINITY, f32::min);
        let most = |values: [f32; 4]| values.into_iter().fold(f32::NEG_INFINITY, f32::max);
        let (xs, ys) = (
            corners.map(|corner| corner.0),
            corners.map(|corner| corner.1),
        );
        let (x, y) = (least(xs), least(ys));
        Rect {
            x,
            y,
            width: most(xs) - x,
            height: most(ys) - y,
        }
    }

    /// The same change around a place that was moved.
    fn shift(&mut self, dx: f32, dy: f32) {
        let [a, b, c, d, e, f] = &mut self.0;
        *e += dx - (*a * dx + *c * dy);
        *f += dy - (*b * dx + *d * dy);
    }
}

impl Rect {
    pub(crate) fn shift(&mut self, dx: f32, dy: f32) {
        self.x += dx;
        self.y += dy;
    }

    /// The smallest rectangle around both. One without a size does not count.
    pub fn join(&self, other: &Self) -> Self {
        if self.width <= 0.0 || self.height <= 0.0 {
            return *other;
        }
        if other.width <= 0.0 || other.height <= 0.0 {
            return *self;
        }
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        let right = (self.x + self.width).max(other.x + other.width);
        let bottom = (self.y + self.height).max(other.y + other.height);
        Self {
            x,
            y,
            width: right - x,
            height: bottom - y,
        }
    }

    pub fn grow(&self, by: f32) -> Self {
        Self {
            x: self.x - by,
            y: self.y - by,
            width: self.width + 2.0 * by,
            height: self.height + 2.0 * by,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }
}

impl Tile {
    fn shift(&mut self, dx: f32, dy: f32) {
        if !self.fixed {
            self.rect.shift(dx, dy);
        }
    }
}

impl Item {
    /// Moves the item on the page.
    pub(crate) fn shift(&mut self, dx: f32, dy: f32) {
        match self {
            Self::Fill { rect, .. } => rect.shift(dx, dy),
            Self::Image { rect, clip, .. } => {
                rect.shift(dx, dy);
                clip.shift(dx, dy);
            }
            Self::Text { x, baseline, .. } => {
                *x += dx;
                *baseline += dy;
            }
            Self::Shape(shape) => {
                shape.clip.shift(dx, dy);
                match &mut shape.paint {
                    Paint::Fill { area, .. }
                    | Paint::Border { area, .. }
                    | Paint::Shadow { area, .. } => area.rect.shift(dx, dy),
                    Paint::Picture { area, tile, .. } => {
                        area.rect.shift(dx, dy);
                        tile.shift(dx, dy);
                    }
                    Paint::Line { rect, .. } => rect.shift(dx, dy),
                    Paint::TextShadow { x, baseline, .. } => {
                        *x += dx;
                        *baseline += dy;
                    }
                }
            }
            Self::Open(group) => {
                if let Some(clip) = &mut group.clip {
                    clip.shift(dx, dy);
                }
                if let Some(mover) = &mut group.mover {
                    mover.rect.shift(dx, dy);
                }
                match &mut group.effect {
                    Effect::None => {}
                    Effect::Round(area) => area.rect.shift(dx, dy),
                    Effect::Mix { matrix, masks, .. } => {
                        if let Some(matrix) = matrix {
                            matrix.shift(dx, dy);
                        }
                        for (area, tile) in masks {
                            area.rect.shift(dx, dy);
                            tile.shift(dx, dy);
                        }
                    }
                }
            }
            Self::Close => {}
        }
    }

    /// Where the item can paint. For text this is only a guess that is large enough.
    pub(crate) fn bounds(&self) -> Rect {
        match self {
            Self::Fill { rect, .. } => *rect,
            Self::Image { rect, clip, .. } => rect.intersect(clip),
            Self::Text {
                x,
                baseline,
                text,
                font,
                ..
            } => Rect {
                x: x - font.size,
                y: baseline - 2.0 * font.size,
                width: (text.len() + 2) as f32
                    * (1.5 * font.size + f32::from(font.letter_spacing.max(0)) / 64.0)
                    + text.len() as f32 * f32::from(font.word_spacing.max(0)) / 64.0,
                height: 3.5 * font.size,
            },
            Self::Shape(shape) => shape.clip,
            Self::Open(_) | Self::Close => Rect::default(),
        }
    }
}
