//! What is painted behind, around and over boxes: colours, pictures, borders, shadows, and
//! groups of items that are changed together.

use crate::flow::{Flow, across, along, fade, sides};
use crate::{Effect, Group, Images, Item, Matrix, Mover, Paint, Rect, Rounded, Shape, Tile};
use fang_css::{
    BoxArea, Color, Edges, Filter, Fit, Layer, LayerSize, LineKind, Overflow, Picture, Repeat,
    Size, Step, Style,
};
use std::sync::Arc;

/// Whether a box is painted as one group, and whether round corners cut its content.
pub(crate) fn groups(style: &Style) -> (bool, bool) {
    let moves = style.moving.whole;
    if !style.is_decorated() && !moves || !style.display.is_box() {
        return (false, false);
    }
    let decor = style.decor();
    let mixed = moves
        || decor.opacity < 1.0
        || !decor.filters.is_empty()
        || !decor.masks.is_empty()
        || turns(style);
    let is_round = !decor.radius.iter().all(|corner| is_sharp(*corner));
    (mixed, is_round && style.overflow != Overflow::Visible)
}

/// Whether `transform` does more than moving the box.
fn turns(style: &Style) -> bool {
    if style.moving.turns {
        return true;
    }
    let mut steps = style.decor().transform.iter();
    steps.any(|step| step.matrix().is_some())
}

/// Whether absolute boxes inside refer to this one because of its style.
pub(crate) fn holds_absolute(style: &Style) -> bool {
    let decor = style.decor();
    style.is_positioned()
        || style.moving.turns
        || style.display.is_box() && (!decor.transform.is_empty() || !decor.filters.is_empty())
}

/// Number of items at the end of a box that close its groups.
pub(crate) fn close_count(style: &Style) -> usize {
    let (mixed, round) = groups(style);
    usize::from(mixed) + usize::from(round)
}

/// Whether the border can be painted as up to four rectangles.
fn is_plain_border(style: &Style) -> bool {
    let decor = style.decor();
    let (border, color) = (style.border, style.border_color);
    let sides = [
        (border.top, color.top),
        (border.right, color.right),
        (border.bottom, color.bottom),
        (border.left, color.left),
    ];
    let wide = sides.iter().any(|(width, _)| *width > 2.0);
    let mut colors = sides
        .iter()
        .filter(|(width, _)| *width > 0.0)
        .map(|(_, color)| color.unwrap_or(style.color));
    let first = colors.next();
    // Sides of different colours meet in a slanted line. Pages use that for triangles.
    let same = !wide || colors.all(|color| Some(color) == first);
    let square = !style.is_decorated() || decor.radius.iter().all(|corner| is_sharp(*corner));
    same && square && decor.lines == Edges::all(LineKind::Solid)
}

fn is_sharp((x, y): (Size, Size)) -> bool {
    let zero = |size| matches!(size, Size::Px(0.0) | Size::Percent(0.0));
    zero(x) || zero(y)
}

/// Pictures behind the box that are drawn. Those behind text only change its colour.
fn layers(style: &Style) -> impl DoubleEndedIterator<Item = &Layer> {
    let layers = style.decor().layers.iter();
    layers.filter(|layer| layer.clip != BoxArea::Text)
}

/// Number of items before the content of a box: the start of groups, background and borders.
pub(crate) fn fill_count(style: &Style) -> usize {
    let groups = close_count(style) + 2 * usize::from(style.moving.back);
    if style.hidden {
        return groups;
    }
    let border = style.border;
    let borders = [border.top, border.right, border.bottom, border.left];
    let borders = borders.iter().filter(|width| **width > 0.0).count();
    let color = usize::from(style.background.a > 0);
    let borders = if is_plain_border(style) {
        borders
    } else {
        borders.min(1)
    };
    if !style.is_decorated() {
        return color + borders;
    }
    let decor = style.decor();
    let color = if decor.color_clip == BoxArea::Text {
        0
    } else {
        color
    };
    groups + decor.shadows.len() + color + layers(style).count() + borders
}

impl Rounded {
    /// The same shape, smaller by the given edges.
    pub fn shrink(&self, by: Edges<f32>) -> Self {
        let rect = Rect {
            x: self.rect.x + by.left,
            y: self.rect.y + by.top,
            width: (self.rect.width - by.left - by.right).max(0.0),
            height: (self.rect.height - by.top - by.bottom).max(0.0),
        };
        let sides = [
            (by.left, by.top),
            (by.right, by.top),
            (by.right, by.bottom),
            (by.left, by.bottom),
        ];
        let radii = std::array::from_fn(|at| {
            let ((x, y), (left, top)) = (self.radii[at], sides[at]);
            // Sharp corners stay sharp when a shape grows.
            let less = |radius: f32, by: f32| if radius > 0.0 { radius - by } else { 0.0 };
            (less(x, left).max(0.0), less(y, top).max(0.0))
        });
        Self { rect, radii }
    }

    pub fn is_round(&self) -> bool {
        self.radii.iter().any(|(x, y)| *x > 0.0 && *y > 0.0)
    }
}

/// The border box with its corners.
pub(crate) fn rounded(style: &Style, rect: Rect) -> Rounded {
    let mut radii = style.decor().radius.map(|(x, y)| {
        let size = |size: Size, base| size.resolve(base).unwrap_or(0.0).max(0.0);
        (size(x, rect.width), size(y, rect.height))
    });
    // Corners that are too large for a side all get smaller together.
    let [a, b, c, d] = radii;
    let part = [
        (rect.width, a.0 + b.0),
        (rect.width, c.0 + d.0),
        (rect.height, a.1 + d.1),
        (rect.height, b.1 + c.1),
    ]
    .into_iter()
    .filter(|(_, sum)| *sum > 0.0)
    .fold(1.0f32, |part, (side, sum)| part.min(side.max(0.0) / sum));
    if part < 1.0 {
        radii = radii.map(|(x, y)| (x * part, y * part));
    }
    Rounded { rect, radii }
}

/// How far the steps of `transform` move a box that they do not turn.
pub(crate) fn moved(style: &Style, rect: Rect) -> (f32, f32) {
    let steps = &style.decor().transform;
    if steps.is_empty() || turns(style) {
        return (0.0, 0.0);
    }
    let sum = steps.iter().fold((0.0, 0.0), |sum, step| match step {
        Step::Move(x, y) => (
            sum.0 + x.resolve(rect.width).unwrap_or(0.0),
            sum.1 + y.resolve(rect.height).unwrap_or(0.0),
        ),
        _ => sum,
    });
    (sum.0.clamp(-1e7, 1e7), sum.1.clamp(-1e7, 1e7))
}

/// The matrix of a box that `transform` turns or stretches.
pub(crate) fn matrix(style: &Style, rect: Rect) -> Option<Matrix> {
    (groups(style).0 && turns(style)).then(|| transform(style, rect))
}

/// All steps of `transform` for a box at this place.
pub fn transform(style: &Style, rect: Rect) -> Matrix {
    let decor = style.decor();
    let origin = (
        rect.x + (decor.origin.0.resolve(rect.width)).unwrap_or(rect.width / 2.0),
        rect.y + (decor.origin.1.resolve(rect.height)).unwrap_or(rect.height / 2.0),
    );
    let mut matrix = Matrix::moving(origin.0, origin.1);
    for step in &decor.transform {
        matrix = matrix.then(match (step, step.matrix()) {
            (Step::Move(x, y), _) => Matrix::moving(
                x.resolve(rect.width).unwrap_or(0.0),
                y.resolve(rect.height).unwrap_or(0.0),
            ),
            (_, Some([a, b, c, d])) => Matrix([a, b, c, d, 0.0, 0.0]),
            _ => continue,
        });
    }
    let matrix = matrix.then(Matrix::moving(-origin.0, -origin.1));
    let sane = matrix.0.iter().all(|value| value.abs() < 1e8);
    if sane { matrix } else { Matrix([0.0; 6]) }
}

/// Where a picture lies inside its box, for `object-fit`.
pub(crate) fn fit(style: &Style, area: Rect, natural: Option<(f32, f32)>) -> Rect {
    let decor = style.decor();
    let Some((width, height)) = natural.filter(|(w, h)| *w > 0.0 && *h > 0.0) else {
        return area;
    };
    let scales = (area.width / width, area.height / height);
    let small = scales.0.min(scales.1);
    let scale = match decor.fit {
        Fit::Fill => return area,
        Fit::Contain => small,
        Fit::Cover => scales.0.max(scales.1),
        Fit::None => 1.0,
        Fit::ScaleDown => small.min(1.0),
    };
    let (width, height) = (width * scale, height * scale);
    let place = |size: Size, free: f32| size.resolve(free).unwrap_or(0.0);
    Rect {
        x: area.x + place(decor.position.0, area.width - width),
        y: area.y + place(decor.position.1, area.height - height),
        width,
        height,
    }
}

/// Decides size and place of a picture behind a box. `area` is what they refer to.
fn tile(layer: &Layer, area: Rect, natural: Option<(f32, f32)>) -> Tile {
    let is_url = matches!(layer.picture, Picture::Url(_));
    let natural = natural.filter(|(w, h)| *w > 0.0 && *h > 0.0);
    let mut out = Tile {
        picture: layer.picture.clone(),
        rect: Rect::default(),
        step: (0.0, 0.0),
        fixed: layer.fixed,
    };
    if is_url && natural.is_none() {
        // Not loaded yet. It is kept, so that somebody loads it.
        return out;
    }
    let scaled = |larger: bool| match natural {
        None => (area.width, area.height),
        Some((w, h)) => {
            let (x, y) = (area.width / w, area.height / h);
            let scale = if larger { x.max(y) } else { x.min(y) };
            (w * scale, h * scale)
        }
    };
    let (mut width, mut height) = match layer.size {
        LayerSize::Cover => scaled(true),
        LayerSize::Contain => scaled(false),
        LayerSize::Sizes(x, y) => {
            let (x, y) = (x.resolve(area.width), y.resolve(area.height));
            match (x, y, natural) {
                (Some(x), Some(y), _) => (x, y),
                (None, None, natural) => natural.unwrap_or((area.width, area.height)),
                (Some(x), None, Some((w, h))) => (x, x * h / w),
                (None, Some(y), Some((w, h))) => (y * w / h, y),
                (x, y, None) => (x.unwrap_or(area.width), y.unwrap_or(area.height)),
            }
        }
    };
    let round = |size: f32, space: f32| {
        if size > 0.0 && space > 0.0 {
            space / (space / size).round().max(1.0)
        } else {
            size
        }
    };
    if layer.repeat.0 == Repeat::Round {
        width = round(width, area.width);
    }
    if layer.repeat.1 == Repeat::Round {
        height = round(height, area.height);
    }
    let place = |repeat: Repeat, at: Size, size: f32, space: f32| {
        let start = at.resolve(space - size).unwrap_or(0.0);
        match repeat {
            Repeat::Once => (start, 0.0),
            Repeat::Repeat | Repeat::Round => (start, size),
            Repeat::Space => {
                let count = (space / size.max(0.01)).floor();
                if count < 2.0 {
                    (start, 0.0)
                } else {
                    (0.0, size + (space - count * size) / (count - 1.0))
                }
            }
        }
    };
    let (x, step_x) = place(layer.repeat.0, layer.position.0, width, area.width);
    let (y, step_y) = place(layer.repeat.1, layer.position.1, height, area.height);
    out.rect = Rect {
        x: area.x + x,
        y: area.y + y,
        width,
        height,
    };
    out.step = (step_x, step_y);
    out
}

impl<'a> Flow<'a> {
    /// Adds empty items for the background and borders, to keep them below the content.
    pub fn reserve(&mut self, style: &Style) -> usize {
        let first = self.page.items.len();
        let empty = Item::Fill {
            rect: Rect::default(),
            color: Color::TRANSPARENT,
        };
        let count = fill_count(style);
        self.page.items.extend(std::iter::repeat_n(empty, count));
        first
    }

    /// Closes the groups that `reserve` opened.
    pub fn close(&mut self, style: &Style) {
        let count = close_count(style);
        let ends = std::iter::repeat_n(Item::Close, count);
        self.page.items.extend(ends);
    }

    /// Fills the items that `reserve` added at `at`.
    pub fn fill_boxes(&mut self, at: usize, style: &Style, rect: Rect) {
        let count = fill_count(style);
        if count == 0 {
            return;
        }
        let mut out = Vec::with_capacity(count);
        let (mixed, round) = groups(style);
        if mixed {
            out.push(Item::Open(self.look().mix(style, rect).into()));
        }
        let moves = style.moving.back;
        if moves {
            let mut group = Group::new(Effect::None);
            group.mover = self.look().mover(style, rect);
            out.push(Item::Open(Box::new(group)));
        }
        if !style.hidden {
            self.look().box_items(style, rect, &mut out);
        }
        if moves {
            out.push(Item::Close);
        }
        if round {
            let inner = rounded(style, rect).shrink(style.border);
            out.push(Item::Open(Box::new(Group::new(Effect::Round(inner)))));
        }
        debug_assert_eq!(out.len(), count);
        for (target, item) in self.page.items[at..].iter_mut().zip(out) {
            *target = item;
        }
    }

    fn look(&self) -> Look<'_> {
        Look {
            images: self.images,
            window: self.window,
            width: self.cx.width,
        }
    }

    /// The pictures behind the whole page. Their place refers to the outermost box.
    pub fn canvas_items(&self, style: &Style, rect: Rect, root: Rect) -> Vec<Item> {
        let whole = Rounded {
            rect,
            radii: [(0.0, 0.0); 4],
        };
        let layers = layers(style).rev().map(|layer| {
            let (_, tile) = self.look().layer(layer, self.blank(), root);
            Item::Shape(Box::new(Shape {
                clip: rect,
                paint: Paint::Picture {
                    area: whole,
                    tile,
                    opacity: 1.0,
                },
            }))
        });
        layers.collect()
    }
}

/// What the look of a box depends on, apart from its style and place.
#[derive(Clone, Copy)]
pub(crate) struct Look<'a> {
    pub images: &'a dyn Images,
    pub window: Rect,
    /// What the padding refers to.
    pub width: f32,
}

impl Look<'_> {
    fn mover(&self, style: &Style, rect: Rect) -> Option<Mover> {
        let (tag, width) = (style.moving.tag, self.width);
        (tag > 0).then_some(Mover { tag, rect, width })
    }

    /// The group around a box that is changed as a whole.
    pub fn mix(&self, style: &Style, rect: Rect) -> Group {
        let decor = style.decor();
        let matrix = matrix(style, rect);
        let mut opacity = decor.opacity;
        if decor.no_back && matrix.is_some_and(|matrix| matrix.size() < 0.0) {
            // Its back is turned to the person.
            opacity = 0.0;
        }
        let masks = decor.masks.iter();
        let masks = masks.map(|layer| self.layer(layer, style, rect)).collect();
        let filters: Arc<[Filter]> = decor.filters.as_slice().into();
        let mut group = Group::new(Effect::Mix {
            opacity,
            matrix,
            filters,
            masks,
        });
        if style.moving.whole {
            group.mover = self.mover(style, rect);
        }
        group
    }

    /// A picture behind a box, or a mask over it.
    fn layer(&self, layer: &Layer, style: &Style, rect: Rect) -> (Rounded, Tile) {
        let outer = rounded(style, rect);
        let area = |area: BoxArea| match area {
            BoxArea::Border | BoxArea::Text => outer,
            BoxArea::Padding => outer.shrink(style.border),
            BoxArea::Content => outer.shrink(sides(style, self.width)),
        };
        let natural = match &layer.picture {
            Picture::Url(url) => self.images.background(url),
            Picture::Gradient(_) => None,
        };
        let origin = if layer.fixed {
            self.window
        } else {
            area(layer.origin).rect
        };
        (area(layer.clip), tile(layer, origin, natural))
    }

    /// The items behind the content of a box.
    pub fn box_items(&self, style: &Style, rect: Rect, out: &mut Vec<Item>) {
        let fill = |rect, color| Item::Fill {
            rect,
            color: fade(color, style.opacity),
        };
        if !style.is_decorated() {
            if style.background.a > 0 {
                out.push(fill(rect, style.background));
            }
            if is_plain_border(style) {
                return borders(style, rect, out);
            }
        }
        let decor = style.decor();
        let area = rounded(style, rect);
        let shape = |clip, paint| Item::Shape(Box::new(Shape { clip, paint }));
        let shadow = |shadow: &fang_css::Shadow| {
            let mut shadow = *shadow;
            shadow.color = fade(shadow.color, style.opacity);
            let (area, reach) = if shadow.inset {
                (area.shrink(style.border), 0.0)
            } else {
                (area, shadow.spread.max(0.0) + 1.5 * shadow.blur)
            };
            let around = Rect {
                x: area.rect.x + shadow.x.min(0.0) - reach,
                y: area.rect.y + shadow.y.min(0.0) - reach,
                width: area.rect.width + shadow.x.abs() + 2.0 * reach,
                height: area.rect.height + shadow.y.abs() + 2.0 * reach,
            };
            let clip = if shadow.inset { area.rect } else { around };
            shape(clip, Paint::Shadow { area, shadow })
        };
        // The first shadow is on top.
        let outer = decor.shadows.iter().rev().filter(|shadow| !shadow.inset);
        out.extend(outer.map(shadow));
        if style.is_decorated() && style.background.a > 0 && decor.color_clip != BoxArea::Text {
            let area = match decor.color_clip {
                BoxArea::Padding => area.shrink(style.border),
                BoxArea::Content => area.shrink(sides(style, self.width)),
                _ => area,
            };
            out.push(if area.is_round() {
                let color = fade(style.background, style.opacity);
                shape(area.rect, Paint::Fill { area, color })
            } else {
                fill(area.rect, style.background)
            });
        }
        for layer in layers(style).rev() {
            let (area, tile) = self.layer(layer, style, rect);
            let opacity = style.opacity;
            let clip = area.rect;
            out.push(shape(
                clip,
                Paint::Picture {
                    area,
                    tile,
                    opacity,
                },
            ));
        }
        let inner = decor.shadows.iter().rev().filter(|shadow| shadow.inset);
        out.extend(inner.map(shadow));
        if is_plain_border(style) {
            borders(style, rect, out);
        } else if across(style.border) + along(style.border) > 0.0 {
            let color = |color: Option<Color>| fade(color.unwrap_or(style.color), style.opacity);
            let own = style.border_color;
            let paint = Paint::Border {
                area,
                widths: style.border,
                colors: Edges {
                    top: color(own.top),
                    right: color(own.right),
                    bottom: color(own.bottom),
                    left: color(own.left),
                },
                lines: decor.lines,
            };
            out.push(shape(rect, paint));
        }
    }
}

/// Solid borders with sharp corners.
fn borders(style: &Style, rect: Rect, out: &mut Vec<Item>) {
    let (border, color) = (style.border, style.border_color);
    let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
    let top = Rect {
        height: border.top,
        ..rect
    };
    let right = Rect {
        x: right - border.right,
        width: border.right,
        ..rect
    };
    let bottom = Rect {
        y: bottom - border.bottom,
        height: border.bottom,
        ..rect
    };
    let left = Rect {
        width: border.left,
        ..rect
    };
    for (width, rect, color) in [
        (border.top, top, color.top),
        (border.right, right, color.right),
        (border.bottom, bottom, color.bottom),
        (border.left, left, color.left),
    ] {
        if width > 0.0 {
            let color = fade(color.unwrap_or(style.color), style.opacity);
            out.push(Item::Fill { rect, color });
        }
    }
}
