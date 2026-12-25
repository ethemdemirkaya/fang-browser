//! Goes through the items of a page. Groups of items are painted on a copy of what is below
//! them, which is then mixed with the original.

use crate::gradient::Sampler;
use crate::shape::pixels;
use crate::{Canvas, Pictures, Place, blur, nearest};
use fang_css::{Color, Edges, Filter, Picture, Shadow};
use fang_image::Image;
use fang_layout::{Effect, Group, Item, Matrix, Page, Paint, Rect, Rounded, Shape, Tile};
use fang_text::{Font, Fonts};
use std::cell::Cell;
use std::ops::Range;

/// Deeper groups are left out.
const MAX_DEPTH: usize = 64;
/// How often a page may fill the whole canvas with groups, soft shadows and similar. After that
/// it is painted without them.
const MAX_EFFORT: usize = 60;
/// Copies of the canvas that are in memory at the same time.
const MAX_COPIES: usize = 6;
/// Repeated pictures with fewer pixels are put on the canvas pixel by pixel.
const SMALL_TILE: f32 = 1024.0;

/// Places of rectangles are exact to one part of a pixel in so many.
const STEPS: f32 = 64.0;
const FAR: f32 = 1e9;
pub(crate) const EVERYWHERE: Rect = Rect {
    x: -FAR,
    y: -FAR,
    width: 2.0 * FAR,
    height: 2.0 * FAR,
};

/// Where a canvas lies on the page.
#[derive(Clone, Copy)]
pub(crate) struct View {
    pub scale: f32,
    /// Added to all places on the page, in device pixels.
    pub shift: (f32, f32),
    /// The left upper corner of the canvas, in device pixels from that of the page. These are
    /// whole numbers, so that nothing is rounded differently in another part of the page.
    pub corner: (f32, f32),
    /// The first row of the window.
    pub window: f32,
    /// Nothing outside is painted. It is counted like `corner`, and in whole numbers as well.
    pub clip: Rect,
}

/// The part of `rect` in `clip`. What is not cut keeps exactly its numbers.
fn cut(rect: Rect, clip: &Rect) -> Rect {
    let is_inside = rect.x >= clip.x
        && rect.y >= clip.y
        && rect.x + rect.width <= clip.x + clip.width
        && rect.y + rect.height <= clip.y + clip.height;
    if is_inside {
        rect
    } else {
        rect.intersect(clip)
    }
}

impl View {
    /// Allows to paint only in this part of the page.
    fn within(&self, area: Rect) -> Self {
        let edge = |at: f32, shift: f32| nearest(at * self.scale + shift).clamp(-FAR, FAR);
        let (x, y) = (edge(area.x, self.shift.0), edge(area.y, self.shift.1));
        let area = Rect {
            x,
            y,
            width: edge(area.x + area.width, self.shift.0) - x,
            height: edge(area.y + area.height, self.shift.1) - y,
        };
        Self {
            clip: self.clip.intersect(&area),
            ..*self
        }
    }

    /// Where something can be painted, in pixels of the canvas. It can reach over its edges.
    fn seen(&self) -> Rect {
        Rect {
            x: self.clip.x - self.corner.0,
            y: self.clip.y - self.corner.1,
            ..self.clip
        }
    }

    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        (
            x * self.scale + self.shift.0 - self.corner.0,
            y * self.scale + self.shift.1 - self.corner.1,
        )
    }

    fn rect(&self, rect: Rect) -> Rect {
        // In steps that can be added without an error. Otherwise an edge in the middle of a
        // pixel could be rounded differently on another part of the page.
        let edge = |at: f32, shift: f32| nearest((at * self.scale + shift) * STEPS) / STEPS;
        let (x, y) = (edge(rect.x, self.shift.0), edge(rect.y, self.shift.1));
        Rect {
            x: x - self.corner.0,
            y: y - self.corner.1,
            width: edge(rect.x + rect.width, self.shift.0) - x,
            height: edge(rect.y + rect.height, self.shift.1) - y,
        }
    }

    fn rounded(&self, area: &Rounded) -> Rounded {
        Rounded {
            rect: self.rect(area.rect),
            radii: area.radii.map(|(x, y)| (x * self.scale, y * self.scale)),
        }
    }

    /// For a part of the canvas that begins at this pixel.
    fn inside(&self, (x, y): (f32, f32)) -> Self {
        Self {
            corner: (self.corner.0 + x, self.corner.1 + y),
            ..*self
        }
    }
}

pub(crate) struct Painter<'a> {
    page: &'a Page,
    pub fonts: &'a Fonts,
    pub pictures: &'a dyn Pictures,
    /// Pixels that may still be painted with effects, and that may still be copied.
    effort: Cell<usize>,
    memory: Cell<usize>,
}

impl<'a> Painter<'a> {
    pub fn new(
        page: &'a Page,
        fonts: &'a Fonts,
        pictures: &'a dyn Pictures,
        canvas: &Canvas,
    ) -> Self {
        let size = (canvas.width * canvas.height).max(1 << 18);
        Self {
            page,
            fonts,
            pictures,
            effort: Cell::new(size * MAX_EFFORT),
            memory: Cell::new(size * MAX_COPIES),
        }
    }

    /// Whether there is time for something that touches so many pixels.
    fn affords(&self, pixels: usize) -> bool {
        let left = self.effort.get().checked_sub(pixels);
        self.effort.set(left.unwrap_or(self.effort.get()));
        left.is_some()
    }

    /// Runs `paint` if there is room for a copy of so many pixels.
    fn with_copy(&self, pixels: usize, paint: impl FnOnce()) -> bool {
        let Some(left) = self.memory.get().checked_sub(pixels) else {
            return false;
        };
        if !self.affords(pixels) {
            return false;
        }
        self.memory.set(left);
        paint();
        self.memory.set(left + pixels);
        true
    }

    /// Paints some items. `group` is the item that opens the group around them.
    pub fn items(
        &self,
        range: Range<usize>,
        group: Option<usize>,
        view: View,
        canvas: &mut Canvas,
        depth: usize,
    ) {
        let window = Rect {
            x: 0.0,
            y: 0.0,
            width: canvas.width as f32,
            height: canvas.height as f32,
        };
        let (outer, all) = (view, window.height);
        let (mut view, mut clip) = (view, Rect::default());
        let (mut at, mut run) = (range.start, range.start);
        while at < range.end {
            if at >= run {
                let (area, end) = self.page.cut(at, group);
                view = outer.within(area);
                (clip, run) = (view.seen(), end);
            }
            if clip.intersect(&window).is_empty() {
                // What is in a group is cut by the boxes around it too.
                match &self.page.items[at] {
                    Item::Open(group) => at += group.count + 1,
                    _ => at += 1,
                }
                continue;
            }
            let item = &self.page.items[at];
            at += 1;
            match item {
                Item::Fill { rect, color } => {
                    let rect = view.rect(*rect);
                    if rect.y < all && rect.y + rect.height > 0.0 {
                        let rect = cut(rect, &clip);
                        if !rect.is_empty() {
                            canvas.fill(rect, *color);
                        }
                    }
                }
                Item::Image {
                    rect,
                    clip: own,
                    node,
                } => {
                    let (rect, own) = (view.rect(*rect), view.rect(*own));
                    let clip = cut(own, &clip);
                    if clip.intersect(&window).is_empty() {
                        continue;
                    }
                    let scale = view.scale;
                    if self
                        .pictures
                        .draw(*node, Place { rect, clip, scale }, canvas)
                    {
                        continue;
                    }
                    let size = (rect.width.ceil() as u32, rect.height.ceil() as u32);
                    if size.0 > 0
                        && size.1 > 0
                        && let Some(image) = self.pictures.get(*node, size)
                    {
                        canvas.picture(rect, clip, &image);
                    }
                }
                Item::Text {
                    x,
                    baseline,
                    text,
                    font,
                    color,
                    ..
                } => {
                    let (x, y) = view.at(*x, *baseline);
                    let font = font.scaled(view.scale);
                    if y > -font.size && y < all + 2.0 * font.size {
                        let area = canvas.pixels_in(clip);
                        canvas.run(self.fonts, (x, y), text, font, *color, area);
                    }
                }
                Item::Shape(shape) => {
                    let own = view.rect(shape.clip);
                    let own = match shape.paint {
                        // Waves reach a little over their place.
                        Paint::Line { .. } => own.grow(1.0),
                        _ => own,
                    };
                    let clip = cut(own, &clip);
                    if !clip.intersect(&window).is_empty() {
                        self.shape(shape, clip, view, canvas);
                    }
                }
                Item::Open(group) => {
                    let inside = at..(at + group.count).min(range.end);
                    at = inside.end;
                    let area = view.rect(group.outside()).intersect(&clip);
                    let area = area.intersect(&window);
                    if !area.is_empty() && depth < MAX_DEPTH {
                        self.group(group, inside, area, view, canvas, depth + 1);
                    }
                }
                Item::Close => {}
            }
        }
    }

    fn shape(&self, shape: &Shape, clip: Rect, view: View, canvas: &mut Canvas) {
        match &shape.paint {
            Paint::Fill { area, color } => {
                canvas.round(&view.rounded(area), |canvas| canvas.fill(clip, *color));
            }
            Paint::Picture {
                area,
                tile,
                opacity,
            } => {
                let area = view.rounded(area);
                canvas.round(&area, |canvas| {
                    self.tile(tile, clip, *opacity, view, canvas);
                });
            }
            Paint::Border {
                area,
                widths,
                colors,
                lines,
            } => {
                let width = |width: f32| width * view.scale;
                let widths = Edges {
                    top: width(widths.top),
                    right: width(widths.right),
                    bottom: width(widths.bottom),
                    left: width(widths.left),
                };
                canvas.border(&view.rounded(area), widths, *colors, *lines, clip);
            }
            Paint::Shadow { area, shadow } => {
                let shadow = scaled(shadow, view.scale);
                let (columns, rows) = pixels(clip, canvas);
                if shadow.color.a > 0 && self.affords(2 * columns.len() * rows.len()) {
                    canvas.shadow(&view.rounded(area), &shadow, clip);
                }
            }
            Paint::Line { rect, color, kind } => {
                canvas.text_line(view.rect(*rect), *color, *kind, clip);
            }
            Paint::TextShadow {
                x,
                baseline,
                text,
                font,
                color,
                blur,
            } => {
                let (place, font) = (view.at(*x, *baseline), font.scaled(view.scale));
                let radius = blur * view.scale / 2.0;
                let clip = (view.rect(shape.clip), clip);
                self.text_shadow((place, text, font), *color, radius, clip, canvas);
            }
        }
    }

    fn text_shadow(
        &self,
        (place, text, font): ((f32, f32), &str, Font),
        color: Color,
        radius: f32,
        (own, clip): (Rect, Rect),
        canvas: &mut Canvas,
    ) {
        if radius < 0.3 {
            return canvas.inside(clip, |canvas, (x, y)| {
                let place = (place.0 - x, place.1 - y);
                canvas.run(self.fonts, place, text, font, color, canvas.whole());
            });
        }
        let window = Rect {
            x: 0.0,
            y: 0.0,
            width: canvas.width as f32,
            height: canvas.height as f32,
        };
        // Letters just outside throw their shadow into the visible part too.
        let around = window.intersect(&clip).grow((3.0 * radius).ceil() + 3.0);
        let area = own.intersect(&around);
        let (left, top) = (area.x.floor(), area.y.floor());
        let width = (area.x + area.width).ceil() - left;
        let height = (area.y + area.height).ceil() - top;
        let (width, height) = (width.max(0.0) as usize, height.max(0.0) as usize);
        self.with_copy(3 * width * height, || {
            let mut black = vec![0; width * height];
            let mut layer = Canvas {
                pixels: &mut black,
                width,
                height,
            };
            let place = (place.0 - left, place.1 - top);
            let white = Color::WHITE;
            let whole = layer.whole();
            layer.run(self.fonts, place, text, font, white, whole);
            let mut mask: Vec<u8> = black.iter().map(|pixel| *pixel as u8).collect();
            let corner = (left as i64, top as i64);
            canvas.soft(&mut mask, corner, width, radius, color, clip);
        });
    }

    /// Paints a picture behind a box, as often as it is repeated.
    fn tile(&self, tile: &Tile, clip: Rect, opacity: f32, view: View, canvas: &mut Canvas) {
        let mut rect = view.rect(tile.rect);
        if tile.fixed {
            rect.y += view.window;
        }
        let step = (tile.step.0 * view.scale, tile.step.1 * view.scale);
        if rect.is_empty() || !(rect.width * rect.height).is_finite() {
            return;
        }
        let window = Rect {
            x: 0.0,
            y: 0.0,
            width: canvas.width as f32,
            height: canvas.height as f32,
        };
        let clip = clip.intersect(&window);
        if clip.is_empty() {
            return;
        }
        // The numbers of those that can be seen, in one direction.
        let range = |start: f32, size: f32, step: f32, from: f32, length: f32| {
            if step <= 0.0 {
                return 0..1;
            }
            let first = ((from - start - size) / step).floor();
            first as i64..((from + length - start) / step).ceil() as i64
        };
        let across = range(rect.x, rect.width, step.0, clip.x, clip.width);
        let down = range(rect.y, rect.height, step.1, clip.y, clip.height);
        // Which way it is painted must not depend on the size of the canvas.
        let cell = |step: f32, size: f32| if step > 0.0 { step } else { size };
        let is_thin = |step: f32| step > 0.0 && step < 1.0;
        let is_small = (step.0 > 0.0 || step.1 > 0.0)
            && cell(step.0, rect.width) * cell(step.1, rect.height) < SMALL_TILE
            || is_thin(step.0)
            || is_thin(step.1);
        let size = (
            (rect.width.ceil() as u32).clamp(1, 1 << 15),
            (rect.height.ceil() as u32).clamp(1, 1 << 15),
        );
        let ready;
        let loaded;
        let source = match &tile.picture {
            Picture::Url(url) => {
                let Some(image) = self.pictures.background(url, size) else {
                    return;
                };
                loaded = image;
                Ok(&*loaded)
            }
            Picture::Gradient(gradient) => {
                let size = (rect.width, rect.height);
                Err(Sampler::new(gradient, size, view.scale, opacity))
            }
        };
        if is_small {
            let (image, opacity) = match &source {
                Ok(image) => (*image, opacity),
                Err(_) if size.0 * size.1 > 2 * SMALL_TILE as u32 => return,
                Err(sampler) => {
                    ready = sampler.image(size);
                    (&ready, 1.0)
                }
            };
            return canvas.pattern(image, rect, step, clip, opacity);
        }
        // Places are rounded on the page, so that neither gaps nor overlaps can be seen, and
        // the same everywhere.
        let place = |at: i64, start: f32, step: f32, size: f32, corner: f32| {
            let start = f64::from(start) + f64::from(corner) + at as f64 * f64::from(step);
            let round = |at: f64| (at + 0.5).floor();
            let end = round(start + f64::from(size));
            let from = round(start) - f64::from(corner);
            (
                from as f32,
                (end - round(start)) as f32,
                (start - round(start)) as f32,
            )
        };
        for row in down {
            let (y, height, rest_y) = place(row, rect.y, step.1, rect.height, view.corner.1);
            if y >= clip.y + clip.height || y + height <= clip.y {
                continue;
            }
            for column in across.clone() {
                let (x, width, rest_x) = place(column, rect.x, step.0, rect.width, view.corner.0);
                let area = Rect {
                    x,
                    y,
                    width,
                    height,
                };
                match &source {
                    Ok(image) => canvas.faint_picture(area, clip, image, opacity),
                    Err(sampler) => {
                        let corner = (x + rest_x, y + rest_y);
                        canvas.gradient(area.intersect(&clip), corner, sampler);
                    }
                }
            }
        }
    }

    fn group(
        &self,
        group: &Group,
        items: Range<usize>,
        area: Rect,
        view: View,
        canvas: &mut Canvas,
        depth: usize,
    ) {
        let opener = items.start.checked_sub(1);
        let (opacity, matrix, filters, masks) = match &group.effect {
            Effect::Round(shape) => {
                return canvas.round(&view.rounded(shape), |canvas| {
                    self.items(items, opener, view, canvas, depth);
                });
            }
            Effect::Mix {
                opacity,
                matrix,
                filters,
                masks,
            } => (*opacity, *matrix, filters, masks),
        };
        let (columns, rows) = pixels(area, canvas);
        let size = columns.len() * rows.len();
        // Boxes that are only made larger or smaller are painted directly in that size.
        let direct = match matrix {
            None => Some(view),
            Some(Matrix([a, b, c, d, x, y])) => {
                let plain = b.abs() + c.abs() < 1e-4 && (a - d).abs() < 1e-3 && a > 0.0;
                plain.then_some(View {
                    scale: view.scale * a,
                    shift: (x * view.scale + view.shift.0, y * view.scale + view.shift.1),
                    ..view
                })
            }
        };
        if let (Some(inner), true, true) = (direct, filters.is_empty(), masks.is_empty()) {
            let paint = |canvas: &mut Canvas, corner| {
                self.items(items.clone(), opener, inner.inside(corner), canvas, depth);
            };
            if opacity >= 1.0 {
                return paint(canvas, (0.0, 0.0));
            }
            let part = (opacity * 255.0).round() as u8;
            let done = self.with_copy(size, || canvas.mixed(area, paint, |_, _| part));
            if !done {
                paint(canvas, (0.0, 0.0));
            }
            return;
        }
        if filters.is_empty() && direct.is_some() {
            let inner = direct.unwrap_or(view);
            self.with_copy(6 * size, || {
                let cover = self.mask(masks, view, &columns, &rows);
                let left = columns.start;
                canvas.mixed(
                    area,
                    |canvas, corner| {
                        self.items(items.clone(), opener, inner.inside(corner), canvas, depth)
                    },
                    |x, y| {
                        let mask = cover[(y - rows.start) * columns.len() + x - left];
                        (f32::from(mask) * opacity + 0.5) as u8
                    },
                );
            });
            return;
        }
        self.separate(group, items, area, view, canvas, depth);
    }

    /// Paints a group into a picture of its own, changes that, and puts it on the canvas.
    fn separate(
        &self,
        group: &Group,
        items: Range<usize>,
        area: Rect,
        view: View,
        canvas: &mut Canvas,
        depth: usize,
    ) {
        let Effect::Mix {
            opacity,
            matrix,
            filters,
            masks,
        } = &group.effect
        else {
            return;
        };
        let matrix = matrix.unwrap_or(Matrix::moving(0.0, 0.0));
        let Some(back) = matrix.inverse() else {
            return;
        };
        // Turned boxes need enough pixels in both directions.
        let [a, b, c, d, ..] = matrix.0;
        let stretch = a.hypot(b).max(c.hypot(d)).clamp(0.1, 4.0);
        let inner = View {
            scale: view.scale * stretch,
            shift: (0.0, 0.0),
            corner: (0.0, 0.0),
            window: view.window,
            clip: EVERYWHERE,
        };
        let on_page = Rect {
            x: (area.x + view.corner.0 - view.shift.0) / view.scale,
            y: (area.y + view.corner.1 - view.shift.1) / view.scale,
            width: area.width / view.scale,
            height: area.height / view.scale,
        };
        let reach: f32 = filters
            .iter()
            .map(|filter| match filter {
                Filter::Blur(radius) => 3.0 * radius,
                Filter::Shadow(shadow) => 3.0 * shadow.blur + shadow.x.abs().max(shadow.y.abs()),
                _ => 0.0,
            })
            .sum();
        let seen = back.bounds(on_page).grow(reach + 1.0);
        let source = inner.rect(seen.intersect(&group.bounds.grow(reach + 1.0)));
        let (left, top) = (source.x.floor(), source.y.floor());
        let width = (source.x + source.width).ceil() - left;
        let height = (source.y + source.height).ceil() - top;
        if !(width >= 1.0 && height >= 1.0 && width * height < 1e8) {
            return;
        }
        let (width, height) = (width as usize, height as usize);
        self.with_copy(4 * width * height, || {
            let inner = inner.inside((left, top));
            let mut image = layer(width, height, |canvas| {
                self.items(
                    items.clone(),
                    items.start.checked_sub(1),
                    inner,
                    canvas,
                    depth,
                );
            });
            for filter in filters.iter() {
                apply(filter, &mut image, inner.scale);
            }
            if !masks.is_empty() {
                let cover = self.mask(masks, inner, &(0..width), &(0..height));
                fade(&mut image, |at| cover[at]);
            }
            let part = (opacity * 255.0).round() as u8;
            fade(&mut image, |_| part);
            // From the middle of a canvas pixel to a place in the picture.
            canvas.turned(area, &image, |x, y| {
                let (x, y) = (
                    (x + view.corner.0 - view.shift.0) / view.scale,
                    (y + view.corner.1 - view.shift.1) / view.scale,
                );
                let (x, y) = back.apply(x, y);
                inner.at(x, y)
            });
        });
    }

    /// How much of each pixel a mask lets through.
    fn mask(
        &self,
        masks: &[(Rounded, Tile)],
        view: View,
        columns: &Range<usize>,
        rows: &Range<usize>,
    ) -> Vec<u8> {
        let view = view.inside((columns.start as f32, rows.start as f32));
        let image = layer(columns.len(), rows.len(), |canvas| {
            for (area, tile) in masks {
                self.tile(tile, view.rect(area.rect), 1.0, view, canvas);
            }
        });
        image.pixels.iter().skip(3).step_by(4).copied().collect()
    }
}

fn scaled(shadow: &Shadow, scale: f32) -> Shadow {
    Shadow {
        x: shadow.x * scale,
        y: shadow.y * scale,
        blur: shadow.blur * scale,
        spread: shadow.spread * scale,
        ..*shadow
    }
}

/// Paints on nothing. A canvas has no transparency, but what is painted on black and on white
/// differs by exactly that.
fn layer(width: usize, height: usize, paint: impl Fn(&mut Canvas)) -> Image {
    let on = |color: u32| {
        let mut pixels = vec![color; width * height];
        paint(&mut Canvas {
            pixels: &mut pixels,
            width,
            height,
        });
        pixels
    };
    let (black, white) = (on(0), on(0xff_ffff));
    let mut pixels = Vec::with_capacity(width * height * 4);
    for (black, white) in black.iter().zip(&white) {
        let channel = |pixel: u32, shift: u32| (pixel >> shift & 0xff) as i32;
        let through = [16, 8, 0].map(|shift| channel(*white, shift) - channel(*black, shift));
        let through = through.iter().max().map_or(0, |most| (*most).clamp(0, 255));
        let alpha = (255 - through) as u8;
        let color = [16, 8, 0].map(|shift| (channel(*black, shift) as u8).min(alpha));
        pixels.extend([color[0], color[1], color[2], alpha]);
    }
    Image {
        width: width as u32,
        height: height as u32,
        pixels,
        complete: true,
    }
}

/// Makes the pixels of a picture more transparent.
fn fade(image: &mut Image, part: impl Fn(usize) -> u8) {
    for (at, pixel) in image.pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let part = u16::from(part(at));
        *pixel = pixel.map(|value| ((u16::from(value) * part + 127) / 255) as u8);
    }
}

fn apply(filter: &Filter, image: &mut Image, scale: f32) {
    let width = image.width as usize;
    match filter {
        Filter::Blur(radius) => blur::blur(&mut image.pixels, width, 4, radius * scale),
        Filter::Opacity(part) => {
            let part = (part * 255.0).round() as u8;
            fade(image, |_| part);
        }
        Filter::Colors(rows) => {
            for pixel in image.pixels.as_chunks_mut::<4>().0 {
                let alpha = f32::from(pixel[3]);
                let old = [0, 1, 2].map(|at| f32::from(pixel[at]));
                for (value, row) in pixel.iter_mut().zip(rows) {
                    let sum: f32 = old.iter().zip(row).map(|(old, by)| old * by).sum();
                    *value = (sum + row[3] * alpha + 0.5).clamp(0.0, alpha) as u8;
                }
            }
        }
        Filter::Shadow(shadow) => {
            let shadow = scaled(shadow, scale);
            let height = image.height as usize;
            let (dx, dy) = (shadow.x.round() as i64, shadow.y.round() as i64);
            let mut mask = vec![0; width * height];
            for (at, pixel) in image.pixels.as_chunks::<4>().0.iter().enumerate() {
                let (x, y) = ((at % width) as i64 + dx, (at / width) as i64 + dy);
                if (0..width as i64).contains(&x) && (0..height as i64).contains(&y) {
                    mask[y as usize * width + x as usize] = pixel[3];
                }
            }
            blur::blur(&mut mask, width, 1, shadow.blur);
            let color = shadow.color;
            let color = [color.r, color.g, color.b, 255].map(u32::from);
            for (pixel, part) in image.pixels.as_chunks_mut::<4>().0.iter_mut().zip(mask) {
                let part = u32::from(part) * u32::from(shadow.color.a) / 255;
                // The shadow lies below the picture.
                let part = part * (255 - u32::from(pixel[3])) / 255;
                for (value, color) in pixel.iter_mut().zip(color) {
                    *value = (u32::from(*value) + color * part / 255).min(255) as u8;
                }
            }
        }
    }
}

impl Sampler {
    /// The whole gradient as a picture.
    fn image(&self, (width, height): (u32, u32)) -> Image {
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height {
            for x in 0..width {
                pixels.extend(self.at(x as f32 + 0.5, y as f32 + 0.5));
            }
        }
        Image {
            width,
            height,
            pixels,
            complete: true,
        }
    }
}

/// Puts a premultiplied colour over a pixel.
pub(crate) fn over(pixel: &mut u32, color: [u8; 4]) {
    let rest = 255 - u32::from(color[3]);
    if rest == 255 {
        return;
    }
    let mix = |shift: u32, new: u8| {
        let old = (*pixel >> shift) & 0xff;
        (u32::from(new) + (old * rest + 127) / 255).min(255) << shift
    };
    *pixel = mix(16, color[0]) | mix(8, color[1]) | mix(0, color[2]);
}

impl Canvas<'_> {
    /// `corner` is that of the whole gradient, of which `rect` is seen.
    fn gradient(&mut self, rect: Rect, corner: (f32, f32), sampler: &Sampler) {
        let left = (nearest(rect.x) as usize).min(self.width);
        let right = (nearest(rect.x + rect.width) as usize).clamp(left, self.width);
        let top = (nearest(rect.y) as usize).min(self.height);
        let bottom = (nearest(rect.y + rect.height) as usize).clamp(top, self.height);
        let is_level = sampler.is_level();
        for y in top..bottom {
            let row = &mut self.pixels[y * self.width + left..y * self.width + right];
            let down = y as f32 + 0.5 - corner.1;
            if is_level {
                let color = sampler.at(0.0, down);
                if let [red, green, blue, 255] = color {
                    row.fill(u32::from_be_bytes([0, red, green, blue]));
                } else {
                    row.iter_mut().for_each(|pixel| over(pixel, color));
                }
                continue;
            }
            for (x, pixel) in (left..).zip(row) {
                over(pixel, sampler.at(x as f32 + 0.5 - corner.0, down));
            }
        }
    }

    /// Fills `clip` with many small pictures.
    fn pattern(&mut self, image: &Image, first: Rect, step: (f32, f32), clip: Rect, opacity: f32) {
        let (columns, rows) = pixels(clip, self);
        let (width, height) = (image.width as usize, image.height as usize);
        let part = (opacity * 255.0).round() as u16;
        // The place in the picture for each pixel, or nothing in the space between two.
        let place = |at: usize, start: f32, step: f32, size: f32, count: usize| {
            let inside = at as f32 + 0.5 - start;
            let inside = if step > 0.0 {
                inside.rem_euclid(step)
            } else {
                inside
            };
            let hit = (0.0..size).contains(&inside);
            hit.then(|| ((inside / size * count as f32) as usize).min(count - 1))
        };
        let across: Vec<_> = columns
            .clone()
            .map(|x| place(x, first.x, step.0, first.width, width))
            .collect();
        for y in rows {
            let Some(row) = place(y, first.y, step.1, first.height, height) else {
                continue;
            };
            let pixels = &mut self.pixels[y * self.width + columns.start..];
            for (pixel, x) in pixels.iter_mut().zip(&across) {
                if let Some(x) = x {
                    let start = (row * width + x) * 4;
                    let color: [u8; 4] = std::array::from_fn(|at| image.pixels[start + at]);
                    over(
                        pixel,
                        color.map(|value| (u16::from(value) * part / 255) as u8),
                    );
                }
            }
        }
    }

    fn faint_picture(&mut self, rect: Rect, clip: Rect, image: &Image, opacity: f32) {
        if opacity >= 1.0 {
            return self.picture(rect, clip, image);
        }
        let part = (opacity * 255.0).round() as u8;
        let area = rect.intersect(&clip);
        self.mixed(
            area,
            |canvas, (x, y)| {
                let shift = |rect: Rect| Rect {
                    x: rect.x - x,
                    y: rect.y - y,
                    ..rect
                };
                canvas.picture(shift(rect), shift(clip), image);
            },
            |_, _| part,
        );
    }

    /// Lets `draw` paint on a copy of a part, of which `part` decides how much is seen.
    fn mixed(
        &mut self,
        area: Rect,
        draw: impl FnOnce(&mut Canvas, (f32, f32)),
        part: impl Fn(usize, usize) -> u8,
    ) {
        let (columns, rows) = pixels(area, self);
        if columns.is_empty() || rows.is_empty() {
            return;
        }
        let mut copy = Vec::with_capacity(columns.len() * rows.len());
        for y in rows.clone() {
            let row = y * self.width;
            copy.extend_from_slice(&self.pixels[row + columns.start..row + columns.end]);
        }
        let mut canvas = Canvas {
            pixels: &mut copy,
            width: columns.len(),
            height: rows.len(),
        };
        draw(&mut canvas, (columns.start as f32, rows.start as f32));
        for (y, new) in rows.zip(copy.chunks_exact(columns.len())) {
            let row = &mut self.pixels[y * self.width + columns.start..];
            for ((x, pixel), new) in columns.clone().zip(row).zip(new) {
                if *pixel != *new {
                    crate::blend(pixel, Color::rgb(*new & 0xff_ffff), part(x, y));
                }
            }
        }
    }

    /// Draws a picture that is turned or stretched. `place` finds the place in the picture.
    fn turned(&mut self, area: Rect, image: &Image, place: impl Fn(f32, f32) -> (f32, f32)) {
        let (width, height) = (i64::from(image.width), i64::from(image.height));
        let (columns, rows) = pixels(area, self);
        for y in rows {
            for x in columns.clone() {
                let (across, down) = place(x as f32 + 0.5, y as f32 + 0.5);
                // Between the middles of four pixels. Outside there is nothing.
                let (across, down) = (across - 0.5, down - 0.5);
                let (left, top) = (across.floor(), down.floor());
                let (dx, dy) = (across - left, down - top);
                let (left, top) = (left as i64, top as i64);
                if left < -1 || top < -1 || left >= width || top >= height {
                    continue;
                }
                let mut sum = [0.0f32; 4];
                for (x, y, part) in [
                    (left, top, (1.0 - dx) * (1.0 - dy)),
                    (left + 1, top, dx * (1.0 - dy)),
                    (left, top + 1, (1.0 - dx) * dy),
                    (left + 1, top + 1, dx * dy),
                ] {
                    if (0..width).contains(&x) && (0..height).contains(&y) {
                        let start = ((y * width + x) * 4) as usize;
                        for (sum, value) in sum.iter_mut().zip(&image.pixels[start..start + 4]) {
                            *sum += f32::from(*value) * part;
                        }
                    }
                }
                let color = sum.map(|value| (value + 0.5) as u8);
                over(&mut self.pixels[y * self.width + x], color);
            }
        }
    }
}
