//! Turns sheets into parts of a file. What PDF has no simple words for, such as soft shadows,
//! becomes a picture. Text in such a picture is written once more so that it can be selected,
//! but not seen.

use crate::letters::{Letters, width};
use crate::pen::Pen;
use fang_css::{Color, Edges, LineKind};
use fang_dom::NodeId;
use fang_image::Image;
use fang_layout::{Effect, Item, Matrix, Page, Paint, Rect, Rounded, Shape, Tile};
use fang_paint::Pictures;
use fang_sandbox::paper::{MAX_NUMBER, MAX_PART, Part, Picture, Pixels, Sheet};
use fang_text::{Font, Fonts, Typeface};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use std::collections::{BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::sync::Arc;

/// Pixels per CSS pixel of pictures on paper. That is about 300 per inch.
const SHARP: f32 = 3.0;
/// Shadows and gradients have no edges.
const SOFT: f32 = 1.5;
/// Pixels of one picture that is made here.
const MAX_PIXELS: f32 = 4e6;
const MAX_SIDE: f32 = 4096.0;
/// More copies of a repeated picture are painted as one.
const MAX_TILES: i64 = 2000;
const MAX_DEPTH: usize = 64;
/// Instructions of one sheet, before they are packed.
const MAX_CONTENT: usize = 64 << 20;
const MAX_LINKS: usize = 10_000;

/// What a page has besides its layout.
pub trait Source: Pictures {
    /// The file of the picture in this element, and a name for it.
    fn file(&self, node: NodeId) -> Option<(String, Arc<[u8]>)>;

    /// The same for a picture behind a box.
    fn file_behind(&self, address: &str) -> Option<(String, Arc<[u8]>)>;

    /// Where a link leads.
    fn link(&self, node: NodeId) -> Option<String>;
}

/// One file while its sheets are drawn, one after the other.
#[derive(Default)]
pub struct Drawing {
    letters: Letters,
    /// Those that were already given out, with the size of their pixels, or 0 for whole files.
    pictures: HashMap<(u64, u32, u32), u32>,
    count: u32,
}

impl Drawing {
    pub fn new() -> Self {
        Self::default()
    }

    /// Draws one sheet. Gives its pictures and then the sheet itself to `send`.
    pub fn sheet(
        &mut self,
        page: &Page,
        (width, height): (f32, f32),
        fonts: &Fonts,
        source: &dyn Source,
        send: &mut dyn FnMut(Part),
    ) {
        let whole = Rect {
            x: 0.0,
            y: 0.0,
            width,
            height,
        };
        let mut hand = Hand {
            all: self,
            fonts,
            source,
            send,
            pen: Pen::new(height),
            used_fonts: BTreeSet::new(),
            used_pictures: BTreeSet::new(),
            depth: 0,
        };
        if page.background.a > 0 && page.background != Color::WHITE {
            hand.fill(whole, page.background);
        }
        let view = View {
            seen: whole,
            scale: 1.0,
            hidden: false,
        };
        hand.items(&page.items, view);
        let links = page.links.iter().filter_map(|(area, node)| {
            let area = area.intersect(&whole);
            let edges = [area.x, area.y, area.x + area.width, area.y + area.height];
            (!area.is_empty()).then_some((edges, source.link(*node)?))
        });
        let links = links.take(MAX_LINKS).collect();
        let mut alphas = std::mem::take(&mut hand.pen.alphas);
        alphas.sort_unstable();
        let sheet = Sheet {
            width,
            height,
            fonts: hand.used_fonts.iter().copied().collect(),
            pictures: hand.used_pictures.iter().copied().collect(),
            alphas,
            links,
            content: crate::pack(&hand.pen.finish()),
        };
        send(Part::Sheet(sheet));
    }

    /// After the last sheet, gives out one font after the other.
    pub fn font(&mut self) -> Option<Part> {
        self.letters.font().map(Part::Font)
    }
}

#[derive(Clone, Copy)]
struct View {
    /// The part of the sheet that can be seen, where the items think that they are.
    seen: Rect,
    /// How much larger everything gets.
    scale: f32,
    /// Only text is written, and it cannot be seen.
    hidden: bool,
}

struct Hand<'a> {
    all: &'a mut Drawing,
    fonts: &'a Fonts,
    source: &'a dyn Source,
    send: &'a mut dyn FnMut(Part),
    pen: Pen,
    used_fonts: BTreeSet<u32>,
    used_pictures: BTreeSet<u32>,
    depth: usize,
}

fn holds(outer: &Rect, inner: &Rect) -> bool {
    const SLACK: f32 = 0.01;
    outer.x <= inner.x + SLACK
        && outer.y <= inner.y + SLACK
        && outer.x + outer.width >= inner.x + inner.width - SLACK
        && outer.y + outer.height >= inner.y + inner.height - SLACK
}

fn is_square(area: &Rounded) -> bool {
    area.radii.iter().all(|(x, y)| *x <= 0.0 || *y <= 0.0)
}

impl Hand<'_> {
    fn items(&mut self, items: &[Item], view: View) {
        let mut at = 0;
        while let Some(item) = items.get(at) {
            let end = match item {
                Item::Open(group) => (at + 1 + group.count).min(items.len()),
                _ => at + 1,
            };
            if self.pen.len() > MAX_CONTENT {
                return;
            }
            match item {
                Item::Text {
                    x,
                    baseline,
                    text,
                    font,
                    color,
                    ..
                } => self.text((*x, *baseline), text, *font, *color, view),
                Item::Open(_) if self.depth < MAX_DEPTH => {
                    self.depth += 1;
                    self.group(&items[at..end], view);
                    self.depth -= 1;
                }
                _ if view.hidden => {}
                Item::Fill { rect, color } => {
                    self.fill(rect.intersect(&view.seen), *color);
                }
                Item::Image { rect, clip, node } => {
                    let clip = clip.intersect(&view.seen);
                    if clip.is_empty() || rect.is_empty() {
                        at = end;
                        continue;
                    }
                    let file = self.source.file(*node);
                    let source = self.source;
                    let get = |size| source.get(*node, size);
                    match self.picture(file, (rect.width, rect.height), view, &get) {
                        Some(id) => self.show(id, *rect, clip, 1.0),
                        // A control or a drawing.
                        None => self.paint(&items[at..end], clip, SHARP, view),
                    }
                }
                Item::Shape(shape) => self.shape(shape, &items[at..end], view),
                Item::Open(_) | Item::Close => {}
            }
            at = end;
        }
    }

    fn fill(&mut self, rect: Rect, color: Color) {
        if color.a > 0 && !rect.is_empty() {
            self.pen.color(color);
            self.pen.rect(rect);
            self.pen.raw("f\n");
        }
    }

    /// `items` is the group with everything inside.
    fn group(&mut self, items: &[Item], view: View) {
        let Some((Item::Open(group), inside)) = items.split_first() else {
            return;
        };
        let outside = group.outside().intersect(&view.seen);
        if outside.is_empty() && !view.hidden {
            return;
        }
        self.pen.open();
        if let Some(clip) = group.clip {
            self.pen.rect(clip);
            self.pen.clip();
        }
        match &group.effect {
            Effect::Round(area) => {
                self.pen.rounded(area);
                self.pen.clip();
                self.items(inside, view);
            }
            Effect::Mix {
                opacity,
                matrix,
                filters,
                masks,
            } => {
                let mut hidden = view.hidden;
                if !hidden && !(filters.is_empty() && masks.is_empty()) {
                    self.paint(items, outside, SHARP, view);
                    hidden = true;
                }
                let matrix = matrix.unwrap_or(Matrix::moving(0.0, 0.0));
                // A box without a size cannot be seen.
                if let Some(back) = matrix.inverse() {
                    self.pen.fade(*opacity);
                    self.pen.change(matrix);
                    let view = View {
                        seen: back.bounds(view.seen),
                        scale: view.scale * matrix.size().abs().sqrt(),
                        hidden,
                    };
                    self.items(inside, view);
                }
            }
        }
        self.pen.close();
    }

    fn shape(&mut self, shape: &Shape, item: &[Item], view: View) {
        let clip = shape.clip.intersect(&view.seen);
        if clip.is_empty() {
            return;
        }
        match &shape.paint {
            Paint::Fill { area, color } if is_square(area) => {
                self.fill(area.rect.intersect(&clip), *color);
            }
            Paint::Fill { area, color } => {
                if color.a > 0 {
                    self.clipped(&area.rect, clip, |hand| {
                        hand.pen.color(*color);
                        hand.pen.rounded(area);
                        hand.pen.raw("f\n");
                    });
                }
            }
            Paint::Border {
                area,
                widths,
                colors,
                lines,
            } => {
                if !self.border(area, *widths, *colors, *lines, clip) {
                    // Only the edges, because the inside of a box can be large.
                    let round = |at: usize, side: f32| side.max(area.radii[at].1);
                    let above = round(0, round(1, widths.top)).ceil() + 1.0;
                    let below = round(2, round(3, widths.bottom)).ceil() + 1.0;
                    let rect = area.rect;
                    let bands = [
                        (0.0, 0.0, rect.width, above),
                        (0.0, rect.height - below, rect.width, below),
                        (0.0, above, widths.left + 1.0, rect.height - above - below),
                        (
                            rect.width - widths.right - 1.0,
                            above,
                            widths.right + 1.0,
                            rect.height - above - below,
                        ),
                    ];
                    if above + below > rect.height {
                        return self.paint(item, clip, SHARP, view);
                    }
                    for (x, y, width, height) in bands {
                        let band = Rect {
                            x: rect.x + x,
                            y: rect.y + y,
                            width,
                            height,
                        };
                        self.paint(item, band.intersect(&clip), SHARP, view);
                    }
                }
            }
            Paint::Picture {
                area,
                tile,
                opacity,
            } => {
                let done = !matches!(tile.picture, fang_css::Picture::Gradient(_))
                    && self.tiles(area, tile, *opacity, clip, view);
                if !done {
                    let is_soft = matches!(tile.picture, fang_css::Picture::Gradient(_))
                        && tile.step == (0.0, 0.0)
                        && is_square(area);
                    let scale = if is_soft { SOFT } else { SHARP };
                    self.paint(item, area.rect.intersect(&clip), scale, view);
                }
            }
            Paint::Shadow { .. } => self.paint(item, clip, SOFT, view),
            Paint::Line { .. } => self.paint(item, clip, SHARP, view),
            Paint::TextShadow { .. } => self.paint(item, clip, SOFT, view),
        }
    }

    /// Lets `draw` draw something in `area`, of which only `clip` can be seen.
    fn clipped(&mut self, area: &Rect, clip: Rect, draw: impl FnOnce(&mut Self)) {
        if holds(&clip, area) {
            return draw(self);
        }
        self.pen.open();
        self.pen.rect(clip);
        self.pen.clip();
        draw(self);
        self.pen.close();
    }

    /// Returns whether these lines can be drawn as areas.
    fn border(
        &mut self,
        area: &Rounded,
        widths: Edges<f32>,
        colors: Edges<Color>,
        lines: Edges<LineKind>,
        clip: Rect,
    ) -> bool {
        let sides = [
            (widths.top, colors.top, lines.top),
            (widths.right, colors.right, lines.right),
            (widths.bottom, colors.bottom, lines.bottom),
            (widths.left, colors.left, lines.left),
        ];
        let shown = || sides.iter().filter(|side| side.0 > 0.0);
        if shown().any(|side| side.2 != LineKind::Solid && side.1.a > 0) {
            return false;
        }
        let Some(first) = shown().next() else {
            return true;
        };
        let outer = area.rect;
        let hole = Rect {
            x: outer.x + widths.left,
            y: outer.y + widths.top,
            width: (outer.width - widths.left - widths.right).max(0.0),
            height: (outer.height - widths.top - widths.bottom).max(0.0),
        };
        if shown().all(|side| side.1 == first.1) {
            if first.1.a > 0 {
                let [a, b, c, d] = area.radii;
                let less = |(x, y): (f32, f32), dx: f32, dy: f32| {
                    ((x - dx).max(0.0), (y - dy).max(0.0))
                };
                let inner = Rounded {
                    rect: hole,
                    radii: [
                        less(a, widths.left, widths.top),
                        less(b, widths.right, widths.top),
                        less(c, widths.right, widths.bottom),
                        less(d, widths.left, widths.bottom),
                    ],
                };
                self.clipped(&outer, clip, |hand| {
                    hand.pen.color(first.1);
                    hand.pen.rounded(area);
                    if !hole.is_empty() {
                        hand.pen.rounded(&inner);
                    }
                    hand.pen.raw("f*\n");
                });
            }
            return true;
        }
        if !is_square(area) {
            return false;
        }
        let corners = |rect: &Rect| {
            let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
            [
                (rect.x, rect.y),
                (right, rect.y),
                (right, bottom),
                (rect.x, bottom),
            ]
        };
        let (out, inside) = (corners(&outer), corners(&hole));
        self.clipped(&outer, clip, |hand| {
            for (at, (width, color, _)) in sides.iter().enumerate() {
                if *width > 0.0 && color.a > 0 {
                    let next = (at + 1) % 4;
                    hand.pen.color(*color);
                    hand.pen
                        .polygon(&[out[at], out[next], inside[next], inside[at]]);
                    hand.pen.raw("f\n");
                }
            }
        });
        true
    }

    /// Draws a picture behind a box as often as it is repeated. Returns whether it could.
    fn tiles(
        &mut self,
        area: &Rounded,
        tile: &Tile,
        opacity: f32,
        clip: Rect,
        view: View,
    ) -> bool {
        let fang_css::Picture::Url(address) = &tile.picture else {
            return false;
        };
        let rect = tile.rect;
        let clip = clip.intersect(&area.rect);
        if rect.is_empty() || clip.is_empty() || !(rect.width * rect.height).is_finite() {
            return true;
        }
        let range = |start: f32, size: f32, step: f32, from: f32, length: f32| {
            if step <= 0.0 {
                return 0..1;
            }
            let first = ((from - start - size) / step).floor();
            first as i64..((from + length - start) / step).ceil() as i64
        };
        let across = range(rect.x, rect.width, tile.step.0, clip.x, clip.width);
        let down = range(rect.y, rect.height, tile.step.1, clip.y, clip.height);
        let count = |range: &std::ops::Range<i64>| range.end.saturating_sub(range.start).max(0);
        if count(&across).saturating_mul(count(&down)) > MAX_TILES {
            return false;
        }
        let source = self.source;
        let get = |size| source.background(address, size);
        let file = source.file_behind(address);
        let Some(id) = self.picture(file, (rect.width, rect.height), view, &get) else {
            return true;
        };
        self.pen.open();
        self.pen.rounded(area);
        self.pen.clip();
        for row in down {
            for column in across.clone() {
                let place = Rect {
                    x: rect.x + column as f32 * tile.step.0,
                    y: rect.y + row as f32 * tile.step.1,
                    ..rect
                };
                if !place.intersect(&clip).is_empty() {
                    self.show(id, place, clip, opacity);
                }
            }
        }
        self.pen.close();
        true
    }

    /// Puts a picture into the file that is this large on the page, if it is not there yet.
    fn picture(
        &mut self,
        file: Option<(String, Arc<[u8]>)>,
        (width, height): (f32, f32),
        view: View,
        get: &dyn Fn((u32, u32)) -> Option<Arc<Image>>,
    ) -> Option<u32> {
        let name = file.as_ref().map(|(name, _)| {
            let mut hasher = DefaultHasher::new();
            name.hash(&mut hasher);
            hasher.finish()
        });
        if let Some(name) = name
            && let Some(id) = self.all.pictures.get(&(name, 0, 0))
        {
            return Some(*id);
        }
        if let Some((_, bytes)) = &file
            && let Some(photo) = fang_image::photo(bytes)
            && photo.bytes.len() < MAX_PART / 2
        {
            let pixels = match photo.gray {
                true => Pixels::GrayPhoto,
                false => Pixels::ColorPhoto,
            };
            let key = name.map(|name| (name, 0, 0));
            let size = (photo.width, photo.height);
            return self.add(key, size, pixels, photo.bytes, None);
        }
        let side = |side: f32| (side * SHARP * view.scale).ceil().clamp(1.0, MAX_SIDE) as u32;
        let size = (side(width), side(height));
        let key = name.map(|name| (name, size.0, size.1));
        if let Some(id) = key.and_then(|key| self.all.pictures.get(&key)) {
            return Some(*id);
        }
        self.pixels(key, &*get(size)?)
    }

    /// Puts pixels into the file.
    fn pixels(&mut self, key: Option<(u64, u32, u32)>, image: &Image) -> Option<u32> {
        let all = || image.pixels.as_chunks::<4>().0.iter();
        let is_gray = all().all(|pixel| pixel[0] == pixel[1] && pixel[1] == pixel[2]);
        let is_clear = all().any(|pixel| pixel[3] < 255);
        let packed = |write: &dyn Fn(&mut ZlibEncoder<Vec<u8>>, &[u8; 4])| {
            let mut out = ZlibEncoder::new(Vec::new(), Compression::default());
            all().for_each(|pixel| write(&mut out, pixel));
            out.finish().unwrap_or_default()
        };
        let color = packed(&|out, pixel| {
            let alpha = u32::from(pixel[3].max(1));
            let whole = |part: u8| ((u32::from(part) * 255 + alpha / 2) / alpha).min(255) as u8;
            let color = [pixel[0], pixel[1], pixel[2]].map(whole);
            let _ = out.write_all(if is_gray { &color[..1] } else { &color });
        });
        let alpha = is_clear.then(|| {
            packed(&|out, pixel| {
                let _ = out.write_all(&pixel[3..]);
            })
        });
        let kind = if is_gray { Pixels::Gray } else { Pixels::Color };
        self.add(key, (image.width, image.height), kind, color, alpha)
    }

    fn add(
        &mut self,
        key: Option<(u64, u32, u32)>,
        (width, height): (u32, u32),
        pixels: Pixels,
        data: Vec<u8>,
        alpha: Option<Vec<u8>>,
    ) -> Option<u32> {
        if self.all.count >= MAX_NUMBER {
            return None;
        }
        self.all.count += 1;
        let id = self.all.count;
        if let Some(key) = key {
            self.all.pictures.insert(key, id);
        }
        (self.send)(Part::Picture(Picture {
            id,
            width,
            height,
            pixels,
            data,
            alpha,
        }));
        Some(id)
    }

    fn show(&mut self, id: u32, rect: Rect, clip: Rect, opacity: f32) {
        self.used_pictures.insert(id);
        self.pen.open();
        if !holds(&clip, &rect) {
            self.pen.rect(clip);
            self.pen.clip();
        }
        self.pen
            .alpha((opacity.clamp(0.0, 1.0) * 255.0).round() as u8);
        // A picture is one unit large and stands on its lower edge.
        self.pen.change(Matrix([
            rect.width,
            0.0,
            0.0,
            -rect.height,
            rect.x,
            rect.y + rect.height,
        ]));
        self.pen.raw(&format!("/I{id} Do\n"));
        self.pen.close();
    }

    /// Paints items into a picture. This is done where they are not turned.
    fn paint(&mut self, items: &[Item], area: Rect, scale: f32, view: View) {
        if area.is_empty() || !(area.width * area.height).is_finite() {
            return;
        }
        let scale = (scale * view.scale)
            .clamp(0.5, 4.0 * SHARP)
            .min((MAX_PIXELS / (area.width * area.height)).sqrt())
            .min(MAX_SIDE / area.width.max(area.height));
        // Whole pixels, so that nothing is moved.
        let (left, top) = ((area.x * scale).floor(), (area.y * scale).floor());
        let right = ((area.x + area.width) * scale).ceil();
        let bottom = ((area.y + area.height) * scale).ceil();
        let whole = Rect {
            x: left / scale,
            y: top / scale,
            width: (right - left) / scale,
            height: (bottom - top) / scale,
        };
        let page = Page {
            height: 0.0,
            background: Color::WHITE,
            items: items.to_vec(),
            links: Vec::new(),
            boxes: Vec::new(),
        };
        let image = fang_paint::part(&page, whole, scale, self.fonts, self.source);
        if image.pixels.iter().skip(3).step_by(4).all(|part| *part == 0) {
            return;
        }
        if let Some(id) = self.pixels(None, &image) {
            self.show(id, whole, area, 1.0);
        }
    }

    fn text(&mut self, place: (f32, f32), text: &str, font: Font, color: Color, view: View) {
        // Lines above and below cannot be seen, but letters are larger than their size.
        let (top, reach) = (place.1 - view.seen.y, 3.0 * font.size);
        if !(font.size > 0.0 && top > -reach && top < view.seen.height + reach) {
            return;
        }
        for (face, letters) in self.fonts.letters(font, text) {
            let colored = |letter: &fang_text::Letter| face.is_colored(letter.glyph);
            let mut hidden = view.hidden || color.a == 0;
            if !hidden && letters.iter().any(colored) {
                let start = letters.iter().map(|letter| letter.text.start).min();
                let end = letters.iter().map(|letter| letter.text.end).max();
                let x = place.0 + letters[0].x;
                let part = &text[start.unwrap_or(0)..end.unwrap_or(0)];
                let item = Item::Text {
                    x,
                    baseline: place.1,
                    text: part.into(),
                    font,
                    color,
                    end: Default::default(),
                };
                let area = Rect {
                    x: x - font.size * 0.25,
                    y: place.1 - font.size * 1.25,
                    width: self.fonts.width(font, part) + font.size * 0.5,
                    height: font.size * 1.75,
                };
                self.paint(&[item], area, SHARP, view);
                hidden = true;
            }
            self.run((&face, &letters), place, text, font, color, hidden);
        }
    }

    fn run(
        &mut self,
        (face, letters): (&Typeface, &[fang_text::Letter]),
        (x, baseline): (f32, f32),
        text: &str,
        font: Font,
        color: Color,
        hidden: bool,
    ) {
        let size = font.size;
        let extra = face.extra() * size;
        if hidden {
            self.pen.mode(3);
        } else {
            self.pen.color(color);
            self.pen.mode(if extra > 0.0 { 2 } else { 0 });
            if extra > 0.0 {
                self.pen.number(extra);
                self.pen.raw("w ");
            }
        }
        self.pen.raw("BT\n");
        // The font and the height of the letters before, and where the program is then.
        let mut last: Option<(u32, f32)> = None;
        let mut at = 0.0;
        for letter in letters {
            let own = &text[letter.text.clone()];
            let code = self.all.letters.code(face, letter.glyph, own, hidden);
            let now = Some((code.font, letter.y));
            if last != now {
                if last.is_some() {
                    self.pen.raw(">] TJ\n");
                }
                if last.is_none_or(|last| last.0 != code.font) {
                    self.used_fonts.insert(code.font);
                    self.pen.raw(&format!("/F{} ", code.font));
                    self.pen.number(size);
                    self.pen.raw("Tf ");
                }
                last = now;
                at = letter.x;
                let slant = face.slant();
                let place = [1.0, 0.0, slant, -1.0, x + letter.x, baseline - letter.y];
                self.pen.numbers(&place);
                self.pen.raw("Tm\n[<");
            } else {
                // Fonts have widths too. Only what is different is written.
                let back = ((at - letter.x) / size * 1000.0).round();
                if back.abs() >= 1.0 {
                    self.pen.raw(">");
                    self.pen.number(back);
                    self.pen.raw("<");
                    at -= back * size / 1000.0;
                }
            }
            self.pen.raw(&match code.wide {
                true => format!("{:04x}", code.code),
                false => format!("{:02x}", code.code),
            });
            at += width(face, letter.glyph) as f32 * size / 1000.0;
        }
        if last.is_some() {
            self.pen.raw(">] TJ\n");
        }
        self.pen.raw("ET\n");
    }
}
