//! Splits a page into sheets of paper.
//!
//! The whole page is laid out at the width of the paper first. Then everything that must not
//! be cut, such as lines of text and pictures, is a block that goes to one sheet. A block that
//! does not fit any more goes to the next sheet together with what is beside or below it.
//! Only backgrounds, frames and very high pictures are cut.

use crate::{Control, Effect, Group, Images, Item, Page, Paint, Rect, Shape, layout_with_images};
use fang_css::{Break, Display, Position, Style, Styles, Viewport};
use fang_dom::{Document, NodeId};
use fang_text::{Font, Fonts};
use std::collections::HashMap;

/// Hostile pages can be as high as they like.
const MAX_SHEETS: usize = 2000;
/// Boxes up to this height are never cut. That is about three lines of text.
const SMALL: f32 = 64.0;
/// How much of its neighbour has to stay with a heading.
const NEIGHBOR: f32 = 48.0;
/// Pages that are too wide are laid out on up to this many times the width, and made smaller.
const MAX_SHRINK: f32 = 2.0;
/// Rounding is not worth a new sheet.
const SLACK: f32 = 0.5;
/// How many blocks are looked through for the one around a place.
const MAX_SEARCH: usize = 512;
const NONE: u32 = u32::MAX;
const FAR: f32 = 1e8;

/// A page on paper.
pub struct Sheets {
    page: Page,
    /// The item that opens the group around each item.
    openers: Vec<u32>,
    /// Items that can be on several sheets.
    cut: Vec<(u32, Rect)>,
    list: Vec<Sheet>,
    /// Pixels on paper for one pixel of the page.
    pub factor: f32,
}

#[derive(Default)]
struct Sheet {
    /// The part of the page.
    top: f32,
    bottom: f32,
    items: Vec<u32>,
    links: Vec<(Rect, NodeId)>,
}

/// The pictures of the page, but with the boxes of all elements.
struct Noted<'a>(&'a dyn Images);

impl Images for Noted<'_> {
    fn size(&self, node: NodeId) -> Option<(f32, f32)> {
        self.0.size(node)
    }

    fn background(&self, url: &str) -> Option<(f32, f32)> {
        self.0.background(url)
    }

    fn control(&self, node: NodeId, style: &Style, fonts: &Fonts) -> Option<Control> {
        self.0.control(node, style, fonts)
    }

    fn wants_boxes(&self) -> bool {
        true
    }
}

fn bottom(rect: &Rect) -> f32 {
    rect.y + rect.height
}

fn text_area(x: f32, baseline: f32, text: &str, font: Font, fonts: &Fonts) -> Rect {
    let metrics = fonts.metrics(font);
    Rect {
        x,
        y: baseline - metrics.ascent,
        width: fonts.width(font, text),
        height: metrics.ascent + metrics.descent,
    }
}

/// What an item covers.
fn area(item: &Item, fonts: &Fonts) -> Rect {
    match item {
        Item::Fill { rect, .. } => *rect,
        Item::Image { rect, clip, .. } => rect.intersect(clip),
        Item::Text {
            x,
            baseline,
            text,
            font,
            ..
        } => text_area(*x, *baseline, text, *font, fonts),
        Item::Shape(shape) => match &shape.paint {
            Paint::TextShadow {
                x,
                baseline,
                text,
                font,
                ..
            } => text_area(*x, *baseline, text, *font, fonts),
            // The shadow stays with its box.
            Paint::Shadow { area, .. } => area.rect,
            _ => shape.clip,
        },
        Item::Open(_) | Item::Close => Rect::default(),
    }
}

/// Whether a group only makes sense as a whole.
fn is_changed(group: &Group) -> bool {
    match &group.effect {
        Effect::Round(_) => false,
        Effect::Mix {
            matrix,
            filters,
            masks,
            ..
        } => matrix.is_some() || !filters.is_empty() || !masks.is_empty(),
    }
}

/// Lays out a page for sheets with this much space, in CSS pixels. The styles have to be those
/// for paper. Without `backgrounds`, only what stands in front of them is printed.
pub fn sheets(
    doc: &Document,
    styles: &mut Styles,
    fonts: &Fonts,
    (width, height): (f32, f32),
    images: &dyn Images,
    backgrounds: bool,
) -> Sheets {
    let fixed =
        |id: &NodeId| doc.element(*id).is_some() && styles.get(*id).position == Position::Fixed;
    let fixed: Vec<NodeId> = doc.ids().filter(fixed).collect();
    styles.print(backgrounds);
    let images = Noted(images);
    let lay_out = |styles: &Styles, width: f32, height: f32| {
        let view = Viewport { width, height };
        layout_with_images(doc, styles, fonts, view, &images)
    };
    let mut page = lay_out(styles, width, height);
    if !fixed.is_empty() {
        page = without_covers(page, &fixed, styles, fonts, &|styles| {
            lay_out(styles, width, height)
        });
    }
    let right = |page: &Page| {
        let areas = page.items.iter().map(|item| area(item, fonts));
        let boxes = page.boxes.iter().map(|(rect, _)| *rect);
        let edges = areas.chain(boxes).filter(|area| !area.is_empty());
        edges.fold(0.0f32, |most, area| most.max(area.x + area.width))
    };
    let mut factor = 1.0;
    let needed = right(&page).min(width * MAX_SHRINK);
    if needed > width + 1.0 {
        factor = width / needed;
        page = lay_out(styles, needed, height / factor);
    }
    let blocks = Blocks::new(&page, doc, styles, fonts, height / factor);
    let mut sheets = blocks.split(page);
    sheets.factor = factor;
    sheets
}

/// Boxes that stay in the window are printed once. Leaves out those that would cover a text.
fn without_covers(
    page: Page,
    fixed: &[NodeId],
    styles: &mut Styles,
    fonts: &Fonts,
    lay_out: &dyn Fn(&Styles) -> Page,
) -> Page {
    let before: Vec<u32> = fixed.iter().map(|id| styles.hide(*id)).collect();
    let rest = lay_out(styles);
    let texts = rest.items.iter().filter_map(|item| match item {
        Item::Text { .. } => Some(area(item, fonts)),
        _ => None,
    });
    let texts: Vec<Rect> = texts.collect();
    let covers = |id: &NodeId| {
        let mut boxes = page.boxes.iter().filter(|(_, node)| node == id);
        boxes.any(|(own, _)| texts.iter().any(|text| !text.intersect(own).is_empty()))
    };
    let shown: Vec<_> = (fixed.iter().zip(before))
        .filter(|(id, _)| !covers(id))
        .collect();
    for (id, before) in &shown {
        styles.show(**id, *before);
    }
    match shown.len() {
        0 => rest,
        count if count == fixed.len() => page,
        _ => lay_out(styles),
    }
}

/// What must not be cut.
struct Blocks {
    /// Space on a sheet.
    height: f32,
    areas: Vec<Rect>,
    /// The block of each item, if it has one.
    owners: Vec<u32>,
    openers: Vec<u32>,
    cut: Vec<(u32, Rect)>,
    /// Where a new sheet has to begin.
    forced: Vec<f32>,
}

/// Boxes that keep their content together, ordered by their top. None is inside another one.
struct Keepers {
    list: Vec<Rect>,
    height: f32,
}

impl Keepers {
    fn new(mut all: Vec<Rect>, height: f32) -> Self {
        all.retain(|area| area.height > 0.0 && area.height <= height);
        all.sort_by(|a, b| a.y.total_cmp(&b.y).then(b.height.total_cmp(&a.height)));
        let mut out = Self {
            list: Vec::new(),
            height,
        };
        for area in all {
            if out.around(&area).is_none() {
                out.list.push(area);
            }
        }
        out
    }

    /// The largest one around an area.
    fn around(&self, area: &Rect) -> Option<usize> {
        let end = self.list.partition_point(|own| own.y <= area.y + SLACK);
        let near = (0..end).rev().take(MAX_SEARCH);
        near.take_while(|at| self.list[*at].y + self.height > area.y - SLACK)
            .filter(|at| {
                let own = self.list[*at];
                let middle = area.x + area.width / 2.0;
                bottom(&own) + SLACK >= bottom(area)
                    && (own.x..=own.x + own.width).contains(&middle)
            })
            .max_by(|a, b| self.list[*a].height.total_cmp(&self.list[*b].height))
    }
}

/// The item that opens the group around each item.
fn openers(items: &[Item]) -> Vec<u32> {
    let mut open: Vec<(u32, usize)> = Vec::new();
    let all = items.iter().enumerate().map(|(at, item)| {
        while open.last().is_some_and(|(_, end)| *end <= at) {
            open.pop();
        }
        let own = open.last().map_or(NONE, |(own, _)| *own);
        if let Item::Open(group) = item {
            open.push((at as u32, at + 1 + group.count));
        }
        own
    });
    all.collect()
}

fn is_heading(name: &str) -> bool {
    matches!(name, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

/// Looks through the boxes for what stays together, and for places where a sheet has to begin.
fn keepers(page: &Page, doc: &Document, styles: &Styles, height: f32) -> (Keepers, Vec<f32>) {
    let mut places: HashMap<NodeId, Rect> = HashMap::new();
    let mut rows: HashMap<NodeId, Rect> = HashMap::new();
    for (area, node) in &page.boxes {
        let known = places.entry(*node).or_insert(*area);
        *known = known.join(area);
        if styles.get(*node).display == Display::TableCell
            && let Some(row) = doc.parent(*node)
        {
            let known = rows.entry(row).or_insert(*area);
            *known = known.join(area);
        }
    }
    // The next or previous element with a box. The last child stays with what follows its parent.
    let neighbor = |id: NodeId, back: bool| {
        let around = std::iter::successors(Some(id), |id| doc.parent(*id));
        around.take(4).find_map(|id| {
            let siblings: Vec<NodeId> = doc.children(doc.parent(id)?).collect();
            let at = siblings.iter().position(|own| *own == id)?;
            let place = |id: &NodeId| places.get(id).filter(|area| area.height > 0.0);
            match back {
                false => siblings[at + 1..].iter().find_map(place),
                true => siblings[..at].iter().rev().find_map(place),
            }
        })
    };
    let (mut keep, mut forced): (Vec<Rect>, _) = (rows.into_values().collect(), Vec::new());
    for (area, node) in &page.boxes {
        let style = styles.get(*node);
        if style.display == Display::Inline {
            continue;
        }
        let breaks = style.rare().breaks;
        if area.height <= SMALL || breaks.inside == Break::Avoid {
            keep.push(*area);
        }
        if breaks.before == Break::Always {
            forced.push(area.y);
        }
        if breaks.after == Break::Always {
            forced.push(bottom(area));
        }
        let name = doc.element(*node).map_or("", |element| &*element.name);
        let part = |area: &Rect| match area.height {
            height if height <= SMALL => height,
            _ => NEIGHBOR,
        };
        if (breaks.after == Break::Avoid || is_heading(name) && breaks.after == Break::Auto)
            && let Some(next) = neighbor(*node, false)
            && next.y >= area.y
        {
            let start = Rect {
                height: part(next),
                ..*next
            };
            keep.push(area.join(&start));
        }
        if breaks.before == Break::Avoid
            && let Some(last) = neighbor(*node, true)
            && last.y <= area.y
        {
            let end = Rect {
                y: bottom(last) - part(last),
                height: part(last),
                ..*last
            };
            let start = Rect {
                height: part(area),
                ..*area
            };
            keep.push(end.join(&start));
        }
    }
    forced.sort_by(f32::total_cmp);
    (Keepers::new(keep, height), forced)
}

impl Blocks {
    fn new(page: &Page, doc: &Document, styles: &Styles, fonts: &Fonts, height: f32) -> Self {
        let (keepers, forced) = keepers(page, doc, styles, height);
        let count = page.items.len();
        let mut out = Self {
            height,
            areas: Vec::new(),
            owners: vec![NONE; count],
            openers: openers(&page.items),
            cut: Vec::new(),
            forced,
        };
        // The block of each keeper, and the last line with its block.
        let mut kept = vec![NONE; keepers.list.len()];
        let mut line: Option<(Rect, u32)> = None;
        let mut at = 0;
        while at < count {
            let item = &page.items[at];
            let (own, end) = match item {
                Item::Open(group) if is_changed(group) => {
                    (group.outside(), (at + 1 + group.count).min(count))
                }
                Item::Open(_) | Item::Close => {
                    at += 1;
                    continue;
                }
                item => (area(item, fonts), at + 1),
            };
            let keeper = keepers.around(&own);
            let is_whole = own.height <= SMALL
                || matches!(item, Item::Image { .. } | Item::Open(_)) && own.height <= height
                || matches!(item, Item::Text { .. });
            let block = if let Some(keeper) = keeper {
                if kept[keeper] == NONE {
                    kept[keeper] = out.areas.len() as u32;
                    out.areas.push(keepers.list[keeper]);
                }
                kept[keeper]
            } else if !is_whole {
                NONE
            } else {
                // Things that stand beside each other are one line.
                let beside = line.filter(|(line, _)| {
                    let shared = bottom(line).min(bottom(&own)) - line.y.max(own.y);
                    shared * 2.0 >= line.height.min(own.height)
                        && line.join(&own).height <= 2.0 * SMALL
                });
                match beside {
                    Some((area, block)) => {
                        let joined = area.join(&own);
                        out.areas[block as usize] = joined;
                        line = Some((joined, block));
                        block
                    }
                    None => {
                        let block = out.areas.len() as u32;
                        out.areas.push(own);
                        line = Some((own, block));
                        block
                    }
                }
            };
            for at in at..end {
                if matches!(page.items[at], Item::Open(_) | Item::Close) {
                    continue;
                }
                out.owners[at] = block;
                if block == NONE {
                    out.cut.push((at as u32, own));
                }
            }
            at = end;
        }
        out
    }

    fn split(self, page: Page) -> Sheets {
        let mut order: Vec<usize> = (0..self.areas.len()).collect();
        order.sort_by(|a, b| self.areas[*a].y.total_cmp(&self.areas[*b].y));
        let mut places = vec![0; self.areas.len()];
        // Pictures that are higher than a sheet go on, unlike what is only decoration.
        let is_picture = |(at, _): &&(u32, Rect)| {
            matches!(
                page.items[*at as usize],
                Item::Image { .. } | Item::Text { .. }
            ) || self.is_in_changed(&page, *at)
        };
        let high: Vec<Rect> = self
            .cut
            .iter()
            .filter(is_picture)
            .map(|cut| cut.1)
            .collect();
        let mut tops: Vec<f32> = self.cut.iter().map(|cut| cut.1.y).collect();
        tops.sort_by(f32::total_cmp);

        let mut list: Vec<Sheet> = Vec::new();
        let (mut start, mut next) = (0.0f32, 0);
        let mut waiting: Vec<usize> = Vec::new();
        let mut forced = self.forced.iter().copied().peekable();
        loop {
            let limit = start + self.height;
            // A break counts only if there is something above it.
            let first = order.get(next).map_or(f32::MAX, |at| self.areas[*at].y);
            let first = waiting
                .iter()
                .map(|at| self.areas[*at].y)
                .fold(first, f32::min);
            while forced
                .next_if(|at| *at <= start + SLACK || *at <= first + SLACK)
                .is_some()
            {}
            let stop = forced.next_if(|at| *at < limit);
            let edge = stop.unwrap_or(limit);
            let count = order[next..].partition_point(|at| self.areas[*at].y < edge - SLACK);
            let sheet = list.len();
            for at in waiting
                .split_off(0)
                .into_iter()
                .chain(order[next..next + count].iter().copied())
            {
                let area = self.areas[at];
                if bottom(&area) <= limit + SLACK || area.y <= start + SLACK {
                    places[at] = sheet;
                } else {
                    waiting.push(at);
                }
            }
            next += count;
            list.push(Sheet {
                top: start,
                bottom: edge,
                ..Sheet::default()
            });
            let first = waiting.iter().map(|at| self.areas[*at].y);
            let first = first.reduce(f32::min);
            let first = first.or_else(|| order.get(next).map(|at| self.areas[*at].y));
            let high = high.iter().filter(|area| bottom(area) > edge + 1.0);
            let high = high.map(|area| area.y.max(edge)).reduce(f32::min);
            let Some(first) = first.into_iter().chain(high).reduce(f32::min) else {
                break;
            };
            if list.len() == MAX_SHEETS {
                break;
            }
            // Space at the top of a sheet is left out, unless the page wanted a break there.
            let frame = tops[tops.partition_point(|top| *top < edge - SLACK)..].first();
            start = match stop {
                Some(stop) => stop.min(first),
                None => frame.map_or(first, |frame| frame.min(first)),
            };
        }
        self.fill(page, list, &places)
    }

    fn is_in_changed(&self, page: &Page, item: u32) -> bool {
        let opener = |at: u32| Some(self.openers[at as usize]).filter(|at| *at != NONE);
        let mut around = std::iter::successors(opener(item), |at| opener(*at));
        around.any(|at| match &page.items[at as usize] {
            Item::Open(group) => is_changed(group),
            _ => false,
        })
    }

    /// Gives each sheet its items and links.
    fn fill(self, mut page: Page, mut list: Vec<Sheet>, places: &[usize]) -> Sheets {
        for (at, owner) in self.owners.iter().enumerate() {
            if *owner != NONE
                && let Some(sheet) = list.get_mut(places[*owner as usize])
            {
                sheet.items.push(at as u32);
            }
        }
        // Links go where their text went.
        let mut order: Vec<usize> = (0..self.areas.len()).collect();
        order.sort_by(|a, b| self.areas[*a].y.total_cmp(&self.areas[*b].y));
        for (area, node) in std::mem::take(&mut page.links) {
            let (x, y) = (area.x + area.width / 2.0, area.y + area.height / 2.0);
            let end = order.partition_point(|at| self.areas[*at].y <= y);
            let near = order[..end].iter().rev().take(MAX_SEARCH);
            let mut around = near.filter(|at| self.areas[**at].contains(x, y));
            let sheet = around.next().map(|at| places[*at]);
            let sheet = sheet.or_else(|| list.iter().position(|sheet| y < sheet.bottom));
            if let Some(sheet) = sheet.and_then(|at| list.get_mut(at)) {
                sheet.links.push((area, node));
            }
        }
        page.boxes = Vec::new();
        Sheets {
            page,
            openers: self.openers,
            cut: self.cut,
            list,
            factor: 1.0,
        }
    }
}

/// Cuts what may be cut.
fn crop(item: &mut Item, area: &Rect) {
    match item {
        Item::Fill { rect, .. } => *rect = rect.intersect(area),
        Item::Image { clip, .. } => *clip = clip.intersect(area),
        Item::Shape(shape) => shape.clip = shape.clip.intersect(area),
        Item::Text { .. } | Item::Open(_) | Item::Close => {}
    }
}

impl Sheets {
    #[expect(clippy::len_without_is_empty, reason = "there is always one")]
    pub fn len(&self) -> usize {
        self.list.len()
    }

    /// What is on one sheet, with the first line at `corner`. Without a sheet of this number,
    /// it is empty.
    pub fn sheet(&self, number: usize, corner: (f32, f32)) -> Page {
        let mut out = Page {
            height: 0.0,
            background: self.page.background,
            items: Vec::new(),
            links: Vec::new(),
            boxes: Vec::new(),
        };
        let Some(sheet) = self.list.get(number) else {
            return out;
        };
        let (dx, dy) = (corner.0, corner.1 - sheet.top);
        let seen = Rect {
            x: -FAR,
            y: sheet.top,
            width: 2.0 * FAR,
            height: sheet.bottom - sheet.top,
        };
        let cut = self.cut.iter();
        let cut = cut.filter(|(_, area)| !area.intersect(&seen).is_empty());
        let mut items: Vec<(u32, bool)> = cut.map(|(at, _)| (*at, true)).collect();
        items.extend(sheet.items.iter().map(|at| (*at, false)));
        items.sort_unstable();
        // Groups that are open, with their place in the new list.
        let mut open: Vec<(u32, usize)> = Vec::new();
        for (at, is_cut) in items {
            let opener = |at: u32| Some(self.openers[at as usize]).filter(|at| *at != NONE);
            let mut chain: Vec<u32> = std::iter::successors(opener(at), |at| opener(*at)).collect();
            chain.reverse();
            let shared = open
                .iter()
                .zip(&chain)
                .take_while(|(a, b)| a.0 == **b)
                .count();
            close(&mut out.items, &mut open, shared);
            let mut is_changed = false;
            for own in &chain {
                let Item::Open(group) = &self.page.items[*own as usize] else {
                    continue;
                };
                is_changed |= self::is_changed(group);
                if open.iter().any(|(known, _)| known == own) {
                    continue;
                }
                let mut group = group.clone();
                if is_cut && self::is_changed(&group) {
                    group.clip = Some(group.clip.map_or(seen, |clip| clip.intersect(&seen)));
                }
                group.bounds.shift(dx, dy);
                let mut item = Item::Open(group);
                place(&mut item, sheet.top, (dx, dy));
                open.push((*own, out.items.len()));
                out.items.push(item);
            }
            let mut item = self.page.items[at as usize].clone();
            if is_cut && !is_changed {
                crop(&mut item, &seen);
            }
            place(&mut item, sheet.top, (dx, dy));
            out.items.push(item);
        }
        close(&mut out.items, &mut open, 0);
        for (area, node) in &sheet.links {
            let mut area = *area;
            area.shift(dx, dy);
            out.links.push((area, *node));
        }
        out
    }
}

/// Ends all open groups but the first ones.
fn close(items: &mut Vec<Item>, open: &mut Vec<(u32, usize)>, keep: usize) {
    for (_, start) in open.split_off(keep.min(open.len())).into_iter().rev() {
        let count = items.len() - start - 1;
        if let Item::Open(group) = &mut items[start] {
            group.count = count;
        }
        items.push(Item::Close);
    }
}

/// Moves an item from the page to its sheet. Pictures that stay in the window stay on paper.
fn place(item: &mut Item, top: f32, (dx, dy): (f32, f32)) {
    let hold = |tile: &mut crate::Tile| {
        if std::mem::replace(&mut tile.fixed, false) {
            tile.rect.y += top;
        }
    };
    match item {
        Item::Shape(shape) => {
            let Shape { paint, .. } = &mut **shape;
            if let Paint::Picture { tile, .. } = paint {
                hold(tile);
            }
        }
        Item::Open(group) => {
            if let Effect::Mix { masks, .. } = &mut group.effect {
                masks.iter_mut().for_each(|(_, tile)| hold(tile));
            }
        }
        _ => {}
    }
    item.shift(dx, dy);
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::NoImages;
    use fang_css::Stylesheet;

    const SIZE: (f32, f32) = (400.0, 300.0);

    fn print(html: &str, css: &str) -> Sheets {
        let doc = fang_html::parse(html);
        let view = Viewport {
            width: SIZE.0,
            height: SIZE.1,
        };
        let css = format!("body,p{{margin:0}} p{{line-height:20px}} {css}");
        let sheet = Stylesheet::parse_for_print(&css, view, &|_| None);
        let mut styles = fang_css::compute(&doc, &[sheet], view);
        sheets(&doc, &mut styles, &Fonts::new(), SIZE, &NoImages, true)
    }

    fn texts(page: &Page) -> Vec<String> {
        let texts = page.items.iter().filter_map(|item| match item {
            Item::Text { text, .. } => Some(text.to_string()),
            _ => None,
        });
        texts.collect()
    }

    fn all(sheets: &Sheets) -> Vec<Vec<String>> {
        let numbers = 0..sheets.len();
        numbers
            .map(|at| texts(&sheets.sheet(at, (0.0, 0.0))))
            .collect()
    }

    fn numbered(count: usize) -> String {
        (0..count).map(|n| format!("<p>l{n}</p>")).collect()
    }

    #[test]
    fn cuts_no_line_and_repeats_none() {
        // 15 lines of 20 pixels fit, but the space above moves them.
        let found = print(
            &format!("<div style='height:10px'></div>{}", numbered(40)),
            "",
        );
        let sheets = all(&found);
        let counts: Vec<usize> = sheets.iter().map(Vec::len).collect();
        assert_eq!(counts, [14, 15, 11]);
        let texts: Vec<String> = sheets.concat();
        let wanted: Vec<String> = (0..40).map(|n| format!("l{n}")).collect();
        assert_eq!(texts, wanted);
        for at in 0..found.len() {
            for item in &found.sheet(at, (5.0, 7.0)).items {
                if let Item::Text { x, baseline, .. } = item {
                    assert_eq!(*x, 5.0);
                    assert!((7.0..=307.0).contains(baseline));
                }
            }
        }
        assert!(found.sheet(99, (0.0, 0.0)).items.is_empty());
    }

    #[test]
    fn long_paragraphs_are_split_between_lines() {
        let found = print(&format!("<p>{}</p>", "word ".repeat(1000)), "");
        let sheets = all(&found);
        assert!(sheets.len() > 2);
        assert!(
            sheets[..sheets.len() - 1]
                .iter()
                .all(|sheet| sheet.len() == 15)
        );
    }

    #[test]
    fn columns_with_different_lines_lose_nothing() {
        let html = format!(
            "<div style='display:flex'><div style='flex:1'>{}</div>\
             <div style='flex:1;padding-top:7px;line-height:33px'>{}</div></div>",
            numbered(30),
            (0..20).map(|n| format!("r{n}<br>")).collect::<String>()
        );
        let found = print(&html, "");
        let mut texts = all(&found).concat();
        assert_eq!(texts.len(), 50);
        texts.sort();
        texts.dedup();
        assert_eq!(texts.len(), 50);
    }

    #[test]
    fn breaks_where_the_page_wants_it() {
        let css = "h1{break-before:page; font-size:20px} .a{page-break-after:always}";
        let found = print("<h1>a</h1><p>b</p><h1>c</h1><p class=a>d</p><p>e</p>", css);
        assert_eq!(all(&found), [vec!["a", "b"], vec!["c", "d"], vec!["e"]]);
        // Two breaks at the same place are one.
        let found = print("<p class=a>a</p><h1>b</h1><p class=a>c</p>", css);
        assert_eq!(all(&found), [["a"].to_vec(), vec!["b", "c"]]);
    }

    #[test]
    fn keeps_together_what_belongs_together() {
        let start = numbered(13);
        let css = "div{break-inside:avoid} h2{margin:0; line-height:20px; font-size:16px}";
        let split = |html: &str| all(&print(&format!("{start}{html}"), css))[1].clone();
        assert_eq!(split(&format!("<div>{}</div>", numbered(4)))[0], "l0");
        // A heading does not stay alone at the end.
        assert_eq!(split("<p>x</p><h2>h</h2><p>y</p>"), ["h", "y"]);
        let row = "<table cellpadding=0 cellspacing=0><tr><td>a<br>b<br>c<br>d<br>e<td>f</table>";
        assert_eq!(split(row), ["a", "b", "c", "d", "e", "f"]);
        // What is higher than a sheet has to be cut anyway.
        let found = print(&format!("<div>{}</div>", numbered(20)), css);
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn cuts_backgrounds() {
        let html = format!("<div>{}</div>", numbered(20));
        let found = print(&html, "div{background:red}");
        let fills = |at| -> Vec<Rect> {
            let page = found.sheet(at, (0.0, 10.0));
            let fills = page.items.iter().filter_map(|item| match item {
                Item::Fill { rect, .. } => Some(*rect),
                _ => None,
            });
            fills.collect()
        };
        let part = |height| Rect {
            x: 0.0,
            y: 10.0,
            width: 400.0,
            height,
        };
        assert_eq!((fills(0), fills(1)), (vec![part(300.0)], vec![part(100.0)]));
        // Without anything on it, a background needs no more paper.
        assert_eq!(
            print("<div style='height:9000px;background:red'>", "").len(),
            1
        );
    }

    #[test]
    fn groups_are_complete_on_every_sheet() {
        let html = format!("<div>{}</div>", numbered(20));
        for css in [
            "div{opacity:.5}",
            "div{border-radius:9px; overflow:hidden}",
            "div{filter:blur(2px)}",
        ] {
            let found = print(&html, css);
            assert_eq!(found.len(), 2, "{css}");
            for at in 0..2 {
                let items = found.sheet(at, (0.0, 0.0)).items;
                let Item::Open(group) = &items[0] else {
                    panic!("{css}: {items:?}");
                };
                assert_eq!(group.count + 2, items.len());
                assert_eq!(items.last(), Some(&Item::Close));
            }
        }
    }

    #[test]
    fn fixed_boxes_hide_no_text() {
        let css = "body{padding-top:30px} header{position:fixed;top:0;left:0;height:30px;width:100%} \
                   footer{position:fixed;bottom:0;height:60px;width:100%}";
        let html = format!("<header>head</header>{}<footer>foot</footer>", numbered(30));
        let texts = all(&print(&html, css)).concat();
        assert_eq!(texts.iter().filter(|text| *text == "head").count(), 1);
        assert_eq!(texts.iter().filter(|text| *text == "foot").count(), 0);
        assert_eq!(texts.len(), 31);
    }

    #[test]
    fn wide_pages_get_smaller() {
        let found = print(
            "<div style='width:600px;height:9px;background:red'></div><p>x",
            "",
        );
        assert!((found.factor - 400.0 / 600.0).abs() < 1e-3);
        assert_eq!(print("<div style='width:9000px'>x</div>", "").factor, 0.5);
        assert_eq!(print("<p>x", "").factor, 1.0);
    }

    #[test]
    fn links_are_on_the_sheet_of_their_text() {
        let html = format!("{}<a href=x>link</a>", numbered(16));
        let found = print(&html, "");
        assert!(found.sheet(0, (0.0, 0.0)).links.is_empty());
        let (area, _) = found.sheet(1, (0.0, 0.0)).links[0];
        assert!(area.y < 40.0);
    }

    #[test]
    fn strange_pages_end() {
        for html in [
            "",
            "<div style='height:1e9px;border:1px solid'>x</div><p>y",
            "<p style='font-size:5000px'>big</p><p>x",
            "<p style='margin-top:-500px'>x</p><p>y",
            "<div style='transform:rotate(30deg);height:4000px'>x</div>",
        ] {
            let found = print(html, "");
            assert!((1..=MAX_SHEETS).contains(&found.len()), "{html}");
            (0..found.len()).for_each(|at| drop(found.sheet(at, (0.0, 0.0))));
        }
        let many = "<p style='break-after:page'>x".repeat(3000);
        assert_eq!(print(&many, "").len(), MAX_SHEETS);
    }
}
