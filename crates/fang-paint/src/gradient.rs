//! Finds the colour of every pixel of a gradient.

use fang_css::{Color, Extent, Gradient, GradientShape, Size};
use fang_layout::Rect;
use std::f32::consts::TAU;

/// Colours are looked up in a table with at most this many entries.
const MAX_TABLE: f32 = 2048.0;

/// A gradient for a picture of a known size, in device pixels from its corner.
pub(crate) struct Sampler {
    line: Line,
    /// Premultiplied red, green, blue and alpha between `start` and `end` of the line.
    table: Vec<[u8; 4]>,
    /// The colour before `start`.
    before: [u8; 4],
    start: f32,
    end: f32,
    repeats: bool,
}

/// Turns a place into one on the line of the gradient, where 1 is usually the end.
enum Line {
    /// Factors for x and y, and what is added.
    Straight(f32, f32, f32),
    /// The middle, and the radii.
    Round((f32, f32), (f32, f32)),
    Turn((f32, f32), f32),
}

impl Sampler {
    /// `scale` is device pixels per CSS pixel. `opacity` applies to all colours.
    pub fn new(gradient: &Gradient, (width, height): (f32, f32), scale: f32, opacity: f32) -> Self {
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width,
            height,
        };
        // Lengths are in CSS pixels, so they are scaled where they are used.
        let resolve = |size: Size, base: f32| size.resolve(base / scale).unwrap_or(0.0) * scale;
        let place = |(x, y): (Size, Size)| {
            (
                rect.x + resolve(x, rect.width),
                rect.y + resolve(y, rect.height),
            )
        };
        let (line, length) = match gradient.shape {
            GradientShape::Linear(angle) => {
                let (sin, cos) = angle.sin_cos();
                straight(rect, (sin, -cos))
            }
            GradientShape::Corner(x, y) => {
                // The line between the other two corners has the colour of the middle.
                let (x, y) = (x * rect.height, y * rect.width);
                let length = x.hypot(y).max(f32::EPSILON);
                straight(rect, (x / length, y / length))
            }
            GradientShape::Radial {
                circle,
                extent,
                center,
            } => {
                let center = place(center);
                let radii = radii(rect, center, circle, extent, &resolve);
                let radii = (radii.0.max(0.01), radii.1.max(0.01));
                (Line::Round(center, radii), radii.0)
            }
            GradientShape::Conic { from, center } => (Line::Turn(place(center), from), 360.0),
        };
        let stops = place_stops(gradient, |size| {
            resolve(size, length) / length.max(f32::EPSILON)
        });
        let (first, last) = (stops[0].0, stops[stops.len() - 1].0);
        let (start, end) = if gradient.repeats {
            (first, last)
        } else {
            // Beyond the ends of the picture nothing is seen.
            (first.max(-4.0), last.min(5.0))
        };
        let span = end - start;
        let count = (span * length * 2.0).clamp(2.0, MAX_TABLE) as usize;
        let count = if span > 0.0 { count } else { 2 };
        let bytes = |color: [f32; 4]| color.map(|value| (value * opacity * 255.0 + 0.5) as u8);
        let mut next = 0;
        let table = (0..count).map(|at| {
            let place = start + span * at as f32 / (count - 1) as f32;
            while next < stops.len() && stops[next].0 <= place {
                next += 1;
            }
            let before = next.checked_sub(1).map(|at| stops[at]);
            let color = match (before, stops.get(next).copied()) {
                (Some((from, a)), Some((to, b))) => {
                    let part = (place - from) / (to - from).max(f32::EPSILON);
                    std::array::from_fn(|at| a[at] + (b[at] - a[at]) * part)
                }
                (Some((_, color)), None) | (None, Some((_, color))) => color,
                (None, None) => [0.0; 4],
            };
            bytes(color)
        });
        let table = table.collect();
        Self {
            line,
            table,
            before: bytes(stops[0].1),
            start,
            end,
            repeats: gradient.repeats,
        }
    }

    /// Whether all pixels of a row have the same colour.
    pub fn is_level(&self) -> bool {
        matches!(self.line, Line::Straight(across, ..) if across.abs() < 1e-7)
    }

    /// The premultiplied colour at the middle of a pixel.
    pub fn at(&self, x: f32, y: f32) -> [u8; 4] {
        let place = match self.line {
            Line::Straight(across, down, add) => x * across + y * down + add,
            Line::Round(center, radii) => {
                ((x - center.0) / radii.0).hypot((y - center.1) / radii.1)
            }
            Line::Turn(center, from) => {
                let angle = (x - center.0).atan2(center.1 - y) - from;
                angle.rem_euclid(TAU) / TAU
            }
        };
        let span = self.end - self.start;
        let last = self.table.len() - 1;
        if place < self.start && !self.repeats {
            return self.before;
        }
        if span <= 0.0 {
            return self.table[last];
        }
        let mut part = (place - self.start) / span;
        if self.repeats {
            part = part.rem_euclid(1.0);
        }
        self.table[((part * last as f32 + 0.5) as usize).min(last)]
    }
}

/// The line through the middle whose ends are level with the corners.
fn straight(rect: Rect, (x, y): (f32, f32)) -> (Line, f32) {
    let length = ((rect.width * x).abs() + (rect.height * y).abs()).max(0.01);
    let center = (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
    let add = 0.5 - (center.0 * x + center.1 * y) / length;
    (Line::Straight(x / length, y / length, add), length)
}

fn radii(
    rect: Rect,
    (x, y): (f32, f32),
    circle: bool,
    extent: Extent,
    resolve: &dyn Fn(Size, f32) -> f32,
) -> (f32, f32) {
    let (left, right) = ((x - rect.x).abs(), (rect.x + rect.width - x).abs());
    let (top, bottom) = ((y - rect.y).abs(), (rect.y + rect.height - y).abs());
    let (near, far) = (
        (left.min(right), top.min(bottom)),
        (left.max(right), top.max(bottom)),
    );
    let root = std::f32::consts::SQRT_2;
    match (extent, circle) {
        (Extent::Radius(x, y), _) => (resolve(x, rect.width), resolve(y, rect.height)),
        (Extent::ClosestSide, true) => (near.0.min(near.1), near.0.min(near.1)),
        (Extent::FarthestSide, true) => (far.0.max(far.1), far.0.max(far.1)),
        (Extent::ClosestCorner, true) => (near.0.hypot(near.1), near.0.hypot(near.1)),
        (Extent::FarthestCorner, true) => (far.0.hypot(far.1), far.0.hypot(far.1)),
        (Extent::ClosestSide, false) => near,
        (Extent::FarthestSide, false) => far,
        // Ellipses through a corner have the shape of those that touch the sides.
        (Extent::ClosestCorner, false) => (near.0 * root, near.1 * root),
        (Extent::FarthestCorner, false) => (far.0 * root, far.1 * root),
    }
}

/// All stops with their places, never going back, and premultiplied colours from 0 to 1.
fn place_stops(gradient: &Gradient, place: impl Fn(Size) -> f32) -> Vec<(f32, [f32; 4])> {
    let count = gradient.stops.len();
    let mut places: Vec<Option<f32>> = gradient
        .stops
        .iter()
        .map(|stop| stop.at.map(&place))
        .collect();
    places[0].get_or_insert(0.0);
    places[count - 1].get_or_insert(1.0);
    let mut highest = f32::NEG_INFINITY;
    for place in places.iter_mut().flatten() {
        highest = highest.max(*place);
        *place = highest;
    }
    let mut out = Vec::with_capacity(count);
    let mut last = 0;
    for at in 0..count {
        let place = match places[at] {
            Some(place) => {
                last = at;
                place
            }
            None => {
                // Stops without a place share the space between those with one.
                let next = (at..count).find(|at| places[*at].is_some());
                let next = next.unwrap_or(count - 1);
                let (from, to) = (places[last].unwrap_or(0.0), places[next].unwrap_or(1.0));
                from + (to - from) * (at - last) as f32 / (next - last) as f32
            }
        };
        out.push((place, premultiplied(gradient.stops[at].color)));
    }
    out
}

fn premultiplied(color: Color) -> [f32; 4] {
    let alpha = f32::from(color.a) / 255.0;
    let part = |channel: u8| f32::from(channel) / 255.0 * alpha;
    [part(color.r), part(color.g), part(color.b), alpha]
}
