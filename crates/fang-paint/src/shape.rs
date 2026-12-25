//! Boxes with round corners, borders of all kinds, shadows, and lines through text.

use crate::{Canvas, blend, blur, nearest};
use fang_css::{Color, Edges, LineKind, Shadow};
use fang_layout::{Rect, Rounded};
use std::ops::Range;

/// The corners of a rectangle as whole pixels, like [`Canvas::fill`] rounds them.
pub(crate) fn snap(area: &Rounded) -> Rounded {
    let rect = area.rect;
    let (x, y) = (nearest(rect.x), nearest(rect.y));
    Rounded {
        rect: Rect {
            x,
            y,
            width: nearest(rect.x + rect.width) - x,
            height: nearest(rect.y + rect.height) - y,
        },
        ..*area
    }
}

/// How much of a pixel lies inside, from 0 to 1. The place is the middle of the pixel.
fn covered(area: &Rounded, x: f32, y: f32) -> f32 {
    let Rect {
        x: left,
        y: top,
        width,
        height,
    } = area.rect;
    let (dx, dy) = (x - left, y - top);
    if dx <= 0.0 || dy <= 0.0 || dx >= width || dy >= height {
        return 0.0;
    }
    let (from_right, from_bottom) = (width - dx, height - dy);
    let corners = [
        (dx, dy),
        (from_right, dy),
        (from_right, from_bottom),
        (dx, from_bottom),
    ];
    for ((dx, dy), (rx, ry)) in corners.into_iter().zip(area.radii) {
        if dx < rx && dy < ry {
            let (x, y) = ((rx - dx) / rx, (ry - dy) / ry);
            // About the distance to the edge of the ellipse.
            let (near, slope) = (x.hypot(y), (x / rx).hypot(y / ry));
            let distance = near * (near - 1.0) / slope.max(1e-6);
            return (0.5 - distance).clamp(0.0, 1.0);
        }
    }
    1.0
}

/// The pixels of a rectangle that are on the canvas.
pub(crate) fn pixels(rect: Rect, canvas: &Canvas) -> (Range<usize>, Range<usize>) {
    let range = |start: f32, size: f32, limit: usize| {
        let from = (start.floor() as usize).min(limit);
        from..((start + size).ceil() as usize).clamp(from, limit)
    };
    (
        range(rect.x, rect.width, canvas.width),
        range(rect.y, rect.height, canvas.height),
    )
}

/// A part of a pixel as a byte.
fn byte(part: f32) -> u8 {
    (part * 255.0 + 0.5) as u8
}

impl Canvas<'_> {
    /// Lets `draw` paint, and cuts the corners off afterwards. Only pixels near the corners are
    /// kept for that.
    pub(crate) fn round(&mut self, area: &Rounded, draw: impl FnOnce(&mut Canvas)) {
        let area = snap(area);
        let Rect {
            x,
            y,
            width,
            height,
        } = area.rect;
        let (right, bottom) = (x + width, y + height);
        let mut kept = Vec::new();
        for (at, (rx, ry)) in area.radii.into_iter().enumerate() {
            if rx <= 0.0 || ry <= 0.0 {
                continue;
            }
            let rect = Rect {
                x: if matches!(at, 1 | 2) { right - rx } else { x },
                y: if at > 1 { bottom - ry } else { y },
                width: rx,
                height: ry,
            };
            let (columns, rows) = pixels(rect, self);
            for y in rows {
                for x in columns.clone() {
                    let part = covered(&area, x as f32 + 0.5, y as f32 + 0.5);
                    if part < 1.0 {
                        let place = y * self.width + x;
                        kept.push((place as u32, self.pixels[place], byte(1.0 - part)));
                    }
                }
            }
        }
        draw(self);
        // Backwards, because corners can share a row of pixels.
        for (place, old, part) in kept.into_iter().rev() {
            let color = Color {
                a: 255,
                ..Color::rgb(old)
            };
            blend(&mut self.pixels[place as usize], color, part);
        }
    }

    pub(crate) fn border(
        &mut self,
        area: &Rounded,
        widths: Edges<f32>,
        colors: Edges<Color>,
        lines: Edges<LineKind>,
        clip: Rect,
    ) {
        let area = snap(area);
        let width = |width: f32| {
            if width > 0.0 {
                width.round().max(1.0)
            } else {
                0.0
            }
        };
        let widths = Edges {
            top: width(widths.top),
            right: width(widths.right),
            bottom: width(widths.bottom),
            left: width(widths.left),
        };
        let inner = area.shrink(widths);
        let (outer_rect, hole) = (area.rect, inner.rect);
        let (columns, rows) = pixels(outer_rect.intersect(&clip), self);
        // Rows between the corners only have pixels at both ends.
        let radii = area.radii;
        let above = (radii[0].1.max(radii[1].1)).max(widths.top);
        let below = (radii[2].1.max(radii[3].1)).max(widths.bottom);
        let middle = outer_rect.y + above..outer_rect.y + outer_rect.height - below;
        for row in rows {
            let y = row as f32 + 0.5;
            let mut column = columns.start;
            while column < columns.end {
                let x = column as f32 + 0.5;
                if middle.contains(&y) && x > hole.x && x < hole.x + hole.width {
                    column = ((hole.x + hole.width) as usize).max(column + 1);
                    continue;
                }
                let part = covered(&area, x, y) * (1.0 - covered(&inner, x, y));
                if part > 0.0 {
                    let (color, line) = side(&area, widths, colors, lines, x, y);
                    let place = row * self.width + column;
                    blend(&mut self.pixels[place], color, byte(part * line));
                }
                column += 1;
            }
        }
    }

    /// A shadow around a box, or inside of it. What a box covers itself has no shadow.
    pub(crate) fn shadow(&mut self, area: &Rounded, shadow: &Shadow, clip: Rect) {
        let mut area = snap(area);
        // Everything is calculated from the corner of the box, so that the result does not
        // depend on where the canvas begins.
        let (left, top) = (area.rect.x, area.rect.y);
        (area.rect.x, area.rect.y) = (0.0, 0.0);
        let grown = if shadow.inset {
            -shadow.spread
        } else {
            shadow.spread
        };
        let mut caster = area.shrink(Edges::all(-grown));
        caster.rect.x += shadow.x;
        caster.rect.y += shadow.y;
        let sigma = shadow.blur / 2.0;
        let reach = 3.0 * sigma + 1.0;
        let around = if shadow.inset {
            area.rect
        } else {
            caster.rect.grow(reach)
        };
        let around = Rect {
            x: around.x + left,
            y: around.y + top,
            ..around
        };
        let (columns, rows) = pixels(around.intersect(&clip), self);
        let blurred = Blurred::new(&caster, sigma);
        let edge = reach + blurred.radius;
        let inside = |at: f32, start: f32, size: f32| at >= start && at <= start + size;
        let corner = |x: f32, y: f32| {
            area.radii.iter().any(|(rx, ry)| {
                let rect = area.rect;
                let dx = (x - rect.x).min(rect.x + rect.width - x);
                let dy = (y - rect.y).min(rect.y + rect.height - y);
                dx < *rx && dy < *ry
            })
        };
        for row in rows {
            let y = row as f32 + 0.5 - top;
            let line = blurred.row(y);
            // Far from both ends, the whole row is the same.
            let same = caster.rect.x + edge..caster.rect.x + caster.rect.width - edge;
            let flat = line.at((same.start + same.end) / 2.0);
            let in_box = inside(y, area.rect.y, area.rect.height);
            let mut column = columns.start;
            while column < columns.end {
                let x = column as f32 + 0.5 - left;
                let is_flat = same.contains(&x);
                let mut part = if is_flat { flat } else { line.at(x) };
                if shadow.inset {
                    part = 1.0 - part;
                    if part <= 0.002 && is_flat {
                        column = ((left + same.end) as usize).max(column + 1);
                        continue;
                    }
                    part *= covered(&area, x, y);
                } else if in_box && inside(x, area.rect.x, area.rect.width) {
                    if !corner(x, y) {
                        // Goes on behind the box.
                        let end =
                            area.rect.x + area.rect.width - area.radii[1].0.max(area.radii[2].0);
                        column = if x < end {
                            (left + end) as usize
                        } else {
                            column
                        }
                        .max(column + 1);
                        if is_free(&area, y) {
                            column = column.max((left + area.rect.width) as usize);
                        }
                        continue;
                    }
                    part *= 1.0 - covered(&area, x, y);
                }
                if part > 0.0 {
                    let place = row * self.width + column;
                    blend(&mut self.pixels[place], shadow.color, byte(part.min(1.0)));
                }
                column += 1;
            }
        }
    }

    /// A line through text that is not solid.
    pub(crate) fn text_line(&mut self, rect: Rect, color: Color, kind: LineKind, clip: Rect) {
        let width = rect.height.max(1.0);
        let around = Rect {
            y: rect.y - width,
            height: 5.0 * width,
            ..rect
        };
        let (columns, rows) = pixels(around.intersect(&clip), self);
        for row in rows {
            for column in columns.clone() {
                let (x, y) = (column as f32 + 0.5 - rect.x, row as f32 + 0.5 - rect.y);
                let band = |from: f32| {
                    (0.5 + (width / 2.0 - (y - from - width / 2.0).abs())).clamp(0.0, 1.0)
                };
                let part = match kind {
                    LineKind::Wavy => {
                        // About the distance to a sine curve.
                        let turn = x * std::f32::consts::PI / (3.0 * width);
                        let (sin, cos) = turn.sin_cos();
                        let distance =
                            (y - width - 1.2 * width * sin).abs() / (1.0 + 1.6 * cos * cos).sqrt();
                        (0.5 + width / 2.0 - distance).clamp(0.0, 1.0)
                    }
                    LineKind::Double => band(0.0).max(band(2.0 * width)),
                    _ => band(0.0) * dashes(kind, x, y, rect.width, width),
                };
                if part > 0.0 {
                    let place = row * self.width + column;
                    blend(&mut self.pixels[place], color, byte(part));
                }
            }
        }
    }

    /// Paints `color` where `mask` is white, after making it less sharp, and only in `clip`.
    pub(crate) fn soft(
        &mut self,
        mask: &mut [u8],
        corner: (i64, i64),
        width: usize,
        radius: f32,
        color: Color,
        clip: Rect,
    ) {
        let height = mask.len() / width.max(1);
        let (columns, rows) = pixels(clip, self);
        let (columns, rows) = (
            columns.start as i64..columns.end as i64,
            rows.start as i64..rows.end as i64,
        );
        blur::blur(mask, width, 1, radius);
        for y in 0..height {
            let row = corner.1 + y as i64;
            if !rows.contains(&row) {
                continue;
            }
            for x in 0..width {
                let column = corner.0 + x as i64;
                let part = mask[y * width + x];
                if part > 0 && columns.contains(&column) {
                    let place = row as usize * self.width + column as usize;
                    blend(&mut self.pixels[place], color, part);
                }
            }
        }
    }
}

/// Whether a row does not touch the round corners.
fn is_free(area: &Rounded, y: f32) -> bool {
    let radii = area.radii;
    y >= area.rect.y + radii[0].1.max(radii[1].1)
        && y <= area.rect.y + area.rect.height - radii[2].1.max(radii[3].1)
}

/// Which side of a border a pixel belongs to: its colour, and how much is drawn there.
fn side(
    area: &Rounded,
    widths: Edges<f32>,
    colors: Edges<Color>,
    lines: Edges<LineKind>,
    x: f32,
    y: f32,
) -> (Color, f32) {
    let rect = area.rect;
    let (dx, dy) = (x - rect.x, y - rect.y);
    // Distance from the edge, length of the side, place along it.
    let sides = [
        (dy, widths.top, colors.top, lines.top, rect.width, dx),
        (
            rect.width - dx,
            widths.right,
            colors.right,
            lines.right,
            rect.height,
            dy,
        ),
        (
            rect.height - dy,
            widths.bottom,
            colors.bottom,
            lines.bottom,
            rect.width,
            dx,
        ),
        (dx, widths.left, colors.left, lines.left, rect.height, dy),
    ];
    let depth = |side: &(f32, f32, Color, LineKind, f32, f32)| side.0 / side.1;
    let used = sides.iter().enumerate().filter(|(_, side)| side.1 > 0.0);
    let nearest = used.min_by(|a, b| depth(a.1).total_cmp(&depth(b.1)));
    let Some((at, side)) = nearest else {
        return (Color::TRANSPARENT, 0.0);
    };
    let (_, width, color, kind, length, along) = *side;
    // In round corners the pixels lie deeper than in the middle of a side.
    let deep = (depth(side)).clamp(0.0, 1.0);
    let light = at == 1 || at == 2;
    let shade = |dark: bool| if dark { darker(color) } else { color };
    match kind {
        LineKind::Solid | LineKind::Wavy => (color, 1.0),
        LineKind::Double if width < 3.0 => (color, 1.0),
        LineKind::Double => {
            let line = (width / 3.0).round() / width;
            let is_gap = deep > line && deep < 1.0 - line;
            (color, if is_gap { 0.0 } else { 1.0 })
        }
        LineKind::Dashed | LineKind::Dotted => {
            (color, dashes(kind, along, deep * width, length, width))
        }
        LineKind::Inset => (shade(!light), 1.0),
        LineKind::Outset => (shade(light), 1.0),
        LineKind::Groove => (shade(light == (deep > 0.5)), 1.0),
        LineKind::Ridge => (shade(light != (deep > 0.5)), 1.0),
    }
}

fn darker(color: Color) -> Color {
    let part = |channel: u8| (u16::from(channel) * 2 / 3) as u8;
    Color {
        r: part(color.r),
        g: part(color.g),
        b: part(color.b),
        a: color.a,
    }
}

/// How much of a dashed or dotted line is there, `along` a side and `across` it.
fn dashes(kind: LineKind, along: f32, across: f32, length: f32, width: f32) -> f32 {
    let (dash, gap) = match kind {
        LineKind::Dashed if width < 3.0 => (3.0 * width, 2.0 * width),
        LineKind::Dashed => (2.0 * width, width),
        _ => (width, width),
    };
    // A line begins and ends with a dash.
    let count = ((length - dash) / (dash + gap)).round().max(1.0);
    let period = ((length - dash) / count).max(1.0);
    let at = along.rem_euclid(period);
    if kind == LineKind::Dotted && width > 2.0 {
        let radius = width / 2.0;
        // The next dot may be nearer than this one.
        let x = (at - radius).abs().min((at - radius - period).abs());
        return (radius + 0.5 - x.hypot(across - radius)).clamp(0.0, 1.0);
    }
    f32::from(u8::from(at < dash))
}

/// A rounded rectangle after a gaussian blur.
struct Blurred {
    rect: Rect,
    radius: f32,
    sigma: f32,
    sharp: Rounded,
}

/// One row of it.
struct Line {
    /// Weight, and the ends of the shape at some heights near the row.
    parts: [(f32, f32, f32); Self::COUNT],
    sigma: f32,
    sharp: Option<(Rounded, f32)>,
}

impl Line {
    const COUNT: usize = 6;

    fn at(&self, x: f32) -> f32 {
        if let Some((area, y)) = &self.sharp {
            return covered(area, x, *y);
        }
        let parts = self.parts.iter().filter(|part| part.0 > 0.0);
        parts
            .map(|(weight, left, right)| weight * between(*left - x, *right - x, self.sigma))
            .sum()
    }
}

/// The part of a bell curve between two places.
fn between(from: f32, to: f32, sigma: f32) -> f32 {
    let scale = 1.0 / (sigma * std::f32::consts::SQRT_2);
    0.5 * (erf(to * scale) - erf(from * scale))
}

fn erf(x: f32) -> f32 {
    // Abramowitz and Stegun 7.1.27, with an error below 0.0005.
    let a = x.abs();
    let sum = 1.0 + a * (0.278_393 + a * (0.230_389 + a * (0.000_972 + a * 0.078_108)));
    let part = 1.0 - 1.0 / (sum * sum * sum * sum);
    if x < 0.0 { -part } else { part }
}

impl Blurred {
    fn new(area: &Rounded, sigma: f32) -> Self {
        let sum: f32 = area.radii.iter().map(|(x, y)| x + y).sum();
        Self {
            rect: area.rect,
            radius: sum / 8.0,
            sigma,
            sharp: *area,
        }
    }

    fn row(&self, y: f32) -> Line {
        let mut parts = [(0.0, 0.0, 0.0); Line::COUNT];
        let sharp = (self.sigma < 0.3).then_some((self.sharp, y));
        let (rect, sigma) = (self.rect, self.sigma);
        if sharp.is_none() && !rect.is_empty() {
            // The shape near this row, cut into some strips.
            let from = (y - 3.0 * sigma).max(rect.y);
            let to = (y + 3.0 * sigma).min(rect.y + rect.height);
            let step = (to - from) / Line::COUNT as f32;
            for (at, part) in parts.iter_mut().enumerate().filter(|_| step > 0.0) {
                let start = from + step * at as f32;
                let middle = start + step / 2.0;
                let edge = (middle - rect.y).min(rect.y + rect.height - middle);
                let missing = (self.radius - edge).clamp(0.0, self.radius);
                let cut = self.radius - (self.radius * self.radius - missing * missing).sqrt();
                *part = (
                    between(start - y, start + step - y, sigma),
                    rect.x + cut,
                    rect.x + rect.width - cut,
                );
            }
        }
        Line {
            parts,
            sigma,
            sharp,
        }
    }
}
