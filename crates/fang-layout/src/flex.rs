//! Flexible boxes: items in rows or columns that share the free space.

use crate::Rect;
use crate::flow::{Elem, Flow, Placed, across, along, ends, margins, sides};
use crate::inline::SLACK;
use crate::measure::Widths;
use fang_css::{Edges, ItemAlign, Justify, Overflow, Size, Style};

/// Rounds to divide free space. Each one settles at least one item, but a page with
/// thousands of limited items must not take quadratic time.
const MAX_ROUNDS: usize = 32;

#[derive(Clone, Copy)]
struct FlexItem<'a> {
    elem: Elem<'a>,
    margin: Edges<f32>,
    /// Width of the border box before growing or shrinking, and its limits.
    base: f32,
    min: f32,
    max: f32,
    size: f32,
    settled: bool,
}

impl FlexItem<'_> {
    fn outer(&self) -> f32 {
        self.size + across(self.margin)
    }
}

/// Space before the first item and between items.
pub(crate) fn distribute(justify: Justify, free: f32, count: usize) -> (f32, f32) {
    let count = count as f32;
    // Items that do not fit stay reachable: they never start before the container.
    let room = free.max(0.0);
    match justify {
        Justify::Normal | Justify::Start => (0.0, 0.0),
        Justify::Center => (room / 2.0, 0.0),
        Justify::End => (room, 0.0),
        Justify::Between if count > 1.0 => (0.0, room / (count - 1.0)),
        Justify::Between => (0.0, 0.0),
        Justify::Around => (room / count / 2.0, room / count),
        Justify::Evenly => (room / (count + 1.0), room / (count + 1.0)),
    }
}

/// Position of an item in a space with `free` pixels left. `None` means `stretch`.
pub(crate) fn align_offset(align: ItemAlign, start: Size, end: Size, free: f32) -> Option<f32> {
    let room = free.max(0.0);
    match (start, end) {
        (Size::Auto, Size::Auto) => Some(room / 2.0),
        (Size::Auto, _) => Some(room),
        (_, Size::Auto) => Some(0.0),
        _ => match align {
            ItemAlign::Stretch => None,
            ItemAlign::Start | ItemAlign::Baseline => Some(0.0),
            ItemAlign::Center => Some(free / 2.0),
            ItemAlign::End => Some(free),
        },
    }
}

/// The part of the free space before an item with this alignment.
pub(crate) fn share(align: ItemAlign) -> f32 {
    match align {
        ItemAlign::Center => 0.5,
        ItemAlign::End => 1.0,
        _ => 0.0,
    }
}

fn cross_align(style: &Style, container: &Style) -> ItemAlign {
    let own = style.rare().align_self;
    own.unwrap_or(container.rare().align_items)
}

/// Gives every item its final width, by growing or shrinking them to fill `space`.
fn resolve(items: &mut [FlexItem], space: f32) {
    let wanted: f32 = items.iter().map(|item| item.size).sum();
    let grow = wanted < space;
    let factor = |item: &FlexItem| {
        let rare = item.elem.style.rare();
        if grow {
            rare.flex_grow
        } else {
            rare.flex_shrink * item.base
        }
    };
    for item in items.iter_mut() {
        let limited = if grow {
            item.base > item.size
        } else {
            item.base < item.size
        };
        item.settled = factor(item) <= 0.0 || limited;
    }
    for _ in 0..MAX_ROUNDS {
        let used = |item: &FlexItem| if item.settled { item.size } else { item.base };
        let mut free = space - items.iter().map(used).sum::<f32>();
        let open = || items.iter().filter(|item| !item.settled);
        let total: f32 = open().map(factor).sum();
        if total <= 0.0 {
            return;
        }
        // Factors that sum to less than 1 take only that part of the space.
        if grow {
            free *= total.min(1.0);
        }
        // Positive if the limits make items bigger than planned.
        let mut change = 0.0;
        for item in items.iter_mut().filter(|item| !item.settled) {
            let size = item.base + free * factor(item) / total;
            item.size = size.min(item.max).max(item.min);
            change += item.size - size;
        }
        if change == 0.0 {
            return;
        }
        for item in items.iter_mut().filter(|item| !item.settled) {
            item.settled = if change > 0.0 {
                item.size <= item.min
            } else {
                item.size >= item.max
            };
        }
    }
}

impl<'a> Flow<'a> {
    /// Boxes inside a flex or grid container. Bare text becomes a box of its own.
    pub fn items(&mut self, elem: Elem<'a>) -> Vec<Elem<'a>> {
        if elem.text.is_some() {
            let text = Elem {
                kind: crate::flow::Kind::Text,
                style: self.blank(),
                ..elem
            };
            return vec![text];
        }
        let mut items = self.kids(elem);
        items.retain(|kid| {
            !kid.is_text()
                || kid
                    .text
                    .is_some_and(|(text, _)| text.bytes().any(|byte| !byte.is_ascii_whitespace()))
        });
        items.sort_by_key(|kid| kid.style.rare().order);
        items
    }

    /// Takes the absolutely positioned boxes out of a list of items.
    pub fn split_absolute(&mut self, items: &mut Vec<Elem<'a>>) {
        items.retain(|item| {
            let absolute = item.style.is_absolute();
            if absolute {
                self.absolute(*item);
            }
            !absolute
        });
    }

    pub fn gaps(&self, style: &Style) -> (f32, f32) {
        let rare = style.rare();
        let gap = |size: Size, base: f32| size.resolve(base).unwrap_or(0.0).max(0.0);
        (
            gap(rare.column_gap, self.cx.width),
            gap(rare.row_gap, self.cx.height.unwrap_or(0.0)),
        )
    }

    /// Content widths of a flex box, without its edges.
    pub fn flex_widths(&mut self, elem: Elem<'a>) -> Widths {
        let rare = elem.style.rare();
        let gap = rare.column_gap.px().unwrap_or(0.0);
        let mut all = Widths::default();
        let mut count = 0.0f32;
        for item in self.items(elem) {
            if item.style.is_absolute() {
                continue;
            }
            let margin = across(margins(item.style, 0.0));
            let widths = self.outer_widths(item).add(margin);
            count += 1.0;
            if rare.flex_column {
                all.min = all.min.max(widths.min);
                all.max = all.max.max(widths.max);
                continue;
            }
            all.max += widths.max;
            all.min = if rare.flex_wrap {
                all.min.max(widths.min)
            } else {
                all.min + widths.min
            };
        }
        if !rare.flex_column {
            let gaps = gap * (count - 1.0).max(0.0);
            all.max += gaps;
            if !rare.flex_wrap {
                all.min += gaps;
            }
        }
        all
    }

    /// Puts the absolutely positioned boxes between two places of the list where they would be
    /// if each one were the only item. `shares` tells where that is.
    pub fn align_absolute(
        &mut self,
        range: std::ops::Range<usize>,
        area: Rect,
        shares: impl Fn(&Style) -> (f32, f32),
    ) {
        for waiting in &mut self.waiting[range] {
            waiting.share = shares(waiting.elem.style);
            waiting.x = area.x + area.width * waiting.share.0;
            waiting.y = area.y + area.height * waiting.share.1;
        }
    }

    /// Lays out the content of a flex box.
    pub fn flex(&mut self, elem: Elem<'a>) {
        let mut items = self.items(elem);
        let first = self.waiting.len();
        self.split_absolute(&mut items);
        let absolute = first..self.waiting.len();
        let top = self.cx.y;
        self.flex_items(elem, items);
        let area = Rect {
            x: self.cx.left,
            y: top,
            width: self.cx.width,
            height: self.cx.y - top,
        };
        let container = elem.style;
        self.align_absolute(absolute, area, |style| {
            let rare = container.rare();
            let flip = |share: f32, flip: bool| if flip { 1.0 - share } else { share };
            let main = match rare.justify_content {
                Justify::Center | Justify::Around | Justify::Evenly => 0.5,
                Justify::End => 1.0,
                _ => 0.0,
            };
            let main = flip(main, rare.flex_reverse);
            let cross = share(cross_align(style, container));
            if rare.flex_column {
                (flip(cross, container.rtl), main)
            } else {
                (flip(main, container.rtl), cross)
            }
        });
    }

    fn flex_items(&mut self, elem: Elem<'a>, items: Vec<Elem<'a>>) {
        if elem.style.rare().flex_column {
            self.flex_column(elem.style, items);
        } else {
            self.flex_rows(elem.style, items);
        }
    }

    fn flex_item(&mut self, elem: Elem<'a>) -> FlexItem<'a> {
        let style = elem.style;
        let base = self.cx.width;
        let margin = margins(style, base);
        let free = base - across(margin);
        let sides = across(sides(style, base));
        let picture = self.picture(elem);
        let own = match picture {
            Some(picture) => Some(self.picture_size(elem, picture, Some(base), None).0),
            None => self.css_width(elem, style.width, base, free),
        };
        let size = match style.rare().flex_basis {
            Size::Auto => own,
            basis => self.css_width(elem, basis, base, free),
        };
        let size = size.unwrap_or_else(|| self.content_widths(elem).max);
        let max = self.css_width(elem, style.max_width, base, free);
        let max = max.unwrap_or(f32::INFINITY);
        let min = match self.css_width(elem, style.min_width, base, free) {
            Some(min) => min,
            // Items do not get narrower than their longest word, unless they may hide it.
            None if elem.overflow() > Overflow::Clip => sides,
            None => {
                let content = self.content_widths(elem).min;
                own.map_or(content, |own| own.min(content)).min(max)
            }
        };
        FlexItem {
            elem,
            margin,
            base: size.max(sides),
            min,
            max,
            size: size.min(max).max(min).max(sides),
            settled: false,
        }
    }

    fn flex_rows(&mut self, style: &'a Style, elems: Vec<Elem<'a>>) {
        let rare = style.rare();
        let (gap, row_gap) = self.gaps(style);
        let width = self.cx.width;
        let mut items: Vec<_> = elems.into_iter().map(|item| self.flex_item(item)).collect();

        let mut lines = Vec::new();
        let (mut start, mut used) = (0, 0.0);
        for (at, item) in items.iter().enumerate() {
            if rare.flex_wrap && at > start && used + item.outer() > width + SLACK {
                lines.push(start..at);
                (start, used) = (at, 0.0);
            }
            used += item.outer() + gap;
        }
        lines.push(start..items.len());

        // With one line, its height is already known if the container has one.
        let single = !rare.flex_wrap;
        let known = self.cx.height.filter(|_| single);
        let mut rows = Vec::with_capacity(lines.len());
        for line in &lines {
            let items = &mut items[line.clone()];
            let edges: f32 = items.iter().map(|item| across(item.margin)).sum();
            let gaps = gap * items.len().saturating_sub(1) as f32;
            resolve(items, width - edges - gaps);
            let attempt = self.attempt();
            let mut row = self.flex_line(style, items, gap, known);
            if known.is_none() {
                let mut height = row.height;
                if lines.len() == 1 {
                    height = height.max(self.cx.height.unwrap_or(self.cx.min_height));
                }
                let changes = row.placed.iter().any(|(placed, margin, _, stretches)| {
                    *stretches
                        && height - along(*margin) - placed.rect.height > 0.5
                        && self.uses_height(placed.elem)
                });
                if changes && self.undo(&attempt) {
                    row = self.flex_line(style, items, gap, Some(height));
                }
            }
            rows.push(row);
        }

        let gaps = row_gap * (rows.len() - 1) as f32;
        let total: f32 = rows.iter().map(|row| row.height).sum::<f32>() + gaps;
        let wanted = self.cx.height.unwrap_or(total.max(self.cx.min_height));
        let free = wanted - total;
        let (mut y, mut between, mut extra) = (self.cx.y, 0.0, 0.0);
        if single || rare.align_content == Justify::Normal {
            extra = free.max(0.0) / rows.len() as f32;
        } else {
            let (first, rest) = distribute(rare.align_content, free, rows.len());
            y += first;
            between = rest;
        }
        for mut row in rows {
            let mut height = row.height + extra;
            if single && self.cx.height.is_some() {
                height = wanted;
            }
            self.align_line(&mut row, y, height);
            y += height + row_gap + between;
        }
        self.cx.y += total.max(wanted);
    }

    /// Lays out the items of one line next to each other, all at the same height.
    fn flex_line(
        &mut self,
        style: &'a Style,
        items: &[FlexItem<'a>],
        gap: f32,
        known: Option<f32>,
    ) -> FlexLine<'a> {
        let rare = style.rare();
        let used: f32 = items.iter().map(|item| item.outer() + gap).sum::<f32>() - gap;
        let mut free = self.cx.width - used;
        let is_auto = |size: Size| usize::from(size == Size::Auto);
        let autos: usize = items
            .iter()
            .map(|item| item.elem.style.margin)
            .map(|margin| is_auto(margin.left) + is_auto(margin.right))
            .sum();
        let mut auto = 0.0;
        if autos > 0 && free > 0.0 {
            auto = free / autos as f32;
            free = 0.0;
        }
        let (first, between) = distribute(rare.justify_content, free, items.len());
        let mut x = first;
        let mut line = FlexLine {
            placed: Vec::with_capacity(items.len()),
            height: 0.0,
            baseline: 0.0,
        };
        let mut below = 0.0f32;
        for item in items {
            let own = item.elem.style;
            let from_right = rare.flex_reverse != style.rtl;
            let (before, after) = ends(item.margin, from_right);
            let autos = ends(own.margin, from_right);
            x += before + auto * is_auto(autos.0) as f32;
            let left = if from_right {
                self.cx.width - x - item.size
            } else {
                x
            };
            let align = cross_align(own, style);
            let stretches = own.height == Size::Auto
                && !self.is_rigid(item.elem)
                && align_offset(align, own.margin.top, own.margin.bottom, 0.0).is_none();
            let height = known
                .filter(|_| stretches)
                .map(|height| self.limited(own, (height - along(item.margin)).max(0.0)));
            let placed = self.boxed(item.elem, self.cx.left + left, 0.0, item.size, height);
            x += item.size + after + gap + between;
            x += auto * is_auto(autos.1) as f32;
            let outer = placed.rect.height + along(item.margin);
            if align == ItemAlign::Baseline {
                let line_above = placed.baseline.unwrap_or(placed.rect.height) + item.margin.top;
                line.baseline = line.baseline.max(line_above);
                below = below.max(outer - line_above);
            }
            line.height = line.height.max(outer);
            line.placed.push((placed, item.margin, align, stretches));
        }
        line.height = line.height.max(line.baseline + below);
        line
    }

    /// Moves the items of a line to their final height.
    fn align_line(&mut self, line: &mut FlexLine<'a>, y: f32, height: f32) {
        for (placed, margin, align, stretches) in &mut line.placed {
            let own = placed.elem.style;
            let free = height - placed.rect.height - along(*margin);
            let down = if *align == ItemAlign::Baseline {
                line.baseline - margin.top - placed.baseline.unwrap_or(placed.rect.height)
            } else {
                align_offset(*align, own.margin.top, own.margin.bottom, free).unwrap_or(0.0)
            };
            self.move_box(placed, 0.0, y + margin.top + down);
            if *stretches && free > 0.0 {
                self.stretch_item(placed, height - along(*margin));
            }
            if let Some(baseline) = placed.baseline {
                self.cx.baseline.get_or_insert(placed.rect.y + baseline);
            }
        }
        self.cx.last_baseline = self.cx.baseline;
    }

    /// Applies `min-height` and `max-height` to the height of a border box.
    pub fn limited(&self, style: &Style, height: f32) -> f32 {
        let sides = along(sides(style, self.cx.width));
        let max = self.css_height(style, style.max_height, sides);
        let min = self.css_height(style, style.min_height, sides);
        height
            .min(max.map_or(f32::INFINITY, |max| max + sides))
            .max(min.map_or(0.0, |min| min + sides))
    }

    /// Makes a finished item higher, within its own limits.
    pub fn stretch_item(&mut self, placed: &mut Placed<'a>, height: f32) {
        let height = self.limited(placed.elem.style, height);
        if height > placed.rect.height {
            let rect = Rect {
                height,
                ..placed.rect
            };
            self.stretch(placed, rect);
        }
    }

    fn flex_column(&mut self, style: &'a Style, elems: Vec<Elem<'a>>) {
        let (_, gap) = self.gaps(style);
        let attempt = self.attempt();
        // The content decides the height of most items, so these are laid out first.
        let mut columns: Vec<ColumnItem> = elems
            .into_iter()
            .map(|elem| self.column_item(style, elem))
            .collect();
        let gaps = gap * columns.len().saturating_sub(1) as f32;
        let edges: f32 = columns.iter().map(|item| along(item.item.margin)).sum();
        let used: f32 = columns.iter().map(|item| item.item.size).sum();
        let used = used + gaps + edges;
        let wanted = self.cx.height.unwrap_or(used.max(self.cx.min_height));
        let mut items: Vec<_> = columns.iter().map(|item| item.item).collect();
        resolve(&mut items, wanted - gaps - edges);

        let changes =
            |item: &FlexItem, placed: &Placed| (item.size - placed.rect.height).abs() > 0.5;
        let mut again = false;
        for (item, column) in items.iter().zip(&columns) {
            again |= match &column.placed {
                Some(placed) => {
                    changes(item, placed)
                        && (item.size < placed.rect.height || self.uses_height(item.elem))
                }
                None => true,
            };
        }
        let known = columns.iter().any(|column| column.placed.is_some());
        if again && (!known || self.undo(&attempt)) {
            for (item, column) in items.iter().zip(&mut columns) {
                let same = column
                    .placed
                    .as_ref()
                    .is_some_and(|placed| !changes(item, placed));
                let height = (!same).then_some(item.size);
                column.placed = Some(self.boxed(item.elem, column.x, 0.0, column.width, height));
            }
        }
        let mut placed = Vec::with_capacity(columns.len());
        for (item, column) in items.iter().zip(columns) {
            let done = match column.placed {
                Some(mut done) => {
                    self.stretch_item(&mut done, item.size);
                    done
                }
                None => self.boxed(item.elem, column.x, 0.0, column.width, Some(item.size)),
            };
            placed.push((done, item.margin));
        }
        self.place_column(style, placed, gap, wanted);
    }

    /// Finds the width of an item in a column, and how high it wants to be.
    fn column_item(&mut self, style: &'a Style, elem: Elem<'a>) -> ColumnItem<'a> {
        let own = elem.style;
        let margin = margins(own, self.cx.width);
        let free = self.cx.width - across(margin);
        let align = cross_align(own, style);
        let fixed = align_offset(align, own.margin.left, own.margin.right, 0.0).is_some();
        let width = self.item_width(elem, free, fixed);
        let room = free - width;
        let own_ends = ends(own.margin, style.rtl);
        let shift = align_offset(align, own_ends.0, own_ends.1, room).unwrap_or(0.0);
        let x = self.cx.left + margin.left + if style.rtl { room - shift } else { shift };

        let sides = along(sides(own, self.cx.width));
        let basis = self.css_height(own, own.rare().flex_basis, sides);
        let basis = basis.map(|basis| basis + sides);
        let min = self.css_height(own, own.min_height, sides);
        // An item that hides or scrolls its content can get lower than that.
        let min = min.map(|min| min + sides).or_else(|| {
            let hides = elem.overflow_y() > Overflow::Clip && own.min_height == Size::Auto;
            hides.then_some(sides)
        });
        let max = self.css_height(own, own.max_height, sides);
        let max = max.map_or(f32::INFINITY, |max| max + sides);
        let placed = match (basis, min) {
            (Some(_), Some(_)) if self.cx.height.is_some() => None,
            _ => Some(self.boxed(elem, x, 0.0, width, None)),
        };
        let natural = placed.as_ref().map_or(0.0, |placed| placed.rect.height);
        let base = basis.unwrap_or(natural);
        let min = min.unwrap_or(natural).min(max);
        ColumnItem {
            item: FlexItem {
                elem,
                margin,
                base,
                min,
                max,
                size: base.min(max).max(min),
                settled: false,
            },
            x,
            width,
            placed,
        }
    }

    /// Moves the finished items of a column to their places.
    fn place_column(
        &mut self,
        style: &'a Style,
        mut placed: Vec<(Placed<'a>, Edges<f32>)>,
        gap: f32,
        wanted: f32,
    ) {
        let rare = style.rare();
        let heights = placed
            .iter()
            .map(|(item, margin)| item.rect.height + along(*margin));
        let used = heights.sum::<f32>() + gap * placed.len().saturating_sub(1) as f32;
        let mut free = (wanted - used).max(0.0);
        let sides = placed.iter().flat_map(|(item, _)| {
            let margin = item.elem.style.margin;
            [margin.top, margin.bottom]
        });
        let autos = sides.filter(|side| *side == Size::Auto).count();
        let mut auto = 0.0;
        if autos > 0 {
            auto = free / autos as f32;
            free = 0.0;
        }
        let (first, between) = distribute(rare.justify_content, free, placed.len());
        let end = wanted.max(used);
        let mut y = first;
        for (item, margin) in &mut placed {
            let own = item.elem.style;
            let height = item.rect.height;
            y += margin.top;
            if own.margin.top == Size::Auto {
                y += auto;
            }
            let top = if rare.flex_reverse {
                end - y - height
            } else {
                y
            };
            self.move_box(item, 0.0, self.cx.y + top);
            y += height + margin.bottom + gap + between;
            if own.margin.bottom == Size::Auto {
                y += auto;
            }
            if let Some(baseline) = item.baseline {
                self.cx.baseline.get_or_insert(item.rect.y + baseline);
            }
        }
        self.cx.last_baseline = self.cx.baseline;
        self.cx.y += end;
    }
}

/// An item of a column. Its sizes are heights.
struct ColumnItem<'a> {
    item: FlexItem<'a>,
    x: f32,
    width: f32,
    /// The finished box, if its content was needed to find the height.
    placed: Option<Placed<'a>>,
}

struct FlexLine<'a> {
    /// Items with their margins, alignment, and whether they fill the line.
    placed: Vec<(Placed<'a>, Edges<f32>, ItemAlign, bool)>,
    height: f32,
    /// Distance from the top to the shared baseline.
    baseline: f32,
}
