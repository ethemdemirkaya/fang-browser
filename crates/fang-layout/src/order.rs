//! Final work on the item list: cutting overflow and sorting overlapping boxes.

use crate::{Effect, Item, Rect};
use fang_css::Color;
use fang_text::Fonts;

/// Items that are painted together, below or above the items around them.
pub(crate) struct Layer {
    pub start: usize,
    pub end: usize,
    /// The first items of the layer, which stay below everything else in it.
    pub head: usize,
    /// The last items of the layer, which stay above everything else in it.
    pub tail: usize,
    /// Position in the stack. The normal content is just below 0.
    pub level: i32,
}

/// Cuts the parts of an item that lie outside `area`.
pub(crate) fn crop(item: &mut Item, area: &Rect, fonts: &Fonts) {
    match item {
        Item::Fill { rect, .. } => *rect = rect.intersect(area),
        Item::Image { clip, .. } => *clip = clip.intersect(area),
        Item::Shape(shape) => shape.clip = shape.clip.intersect(area),
        Item::Open(_) | Item::Close => {}
        Item::Text {
            x,
            baseline,
            text,
            font,
            ..
        } => {
            let metrics = fonts.metrics(*font);
            let bottom = area.y + area.height;
            // Lines are kept or dropped as a whole, whichever is closer to the truth.
            let middle = *baseline - metrics.ascent * 0.35;
            if !(area.y..bottom).contains(&middle) {
                *text = "".into();
                return;
            }
            let clusters = fonts.clusters(*font, text);
            let total: f32 = clusters.iter().map(|cluster| cluster.1).sum();
            if *x >= area.x && *x + total <= area.x + area.width + 0.5 {
                return;
            }
            let (mut start, mut end, mut left) = (None, 0, *x);
            let (mut at, mut pen) = (0, if font.rtl { *x + total } else { *x });
            for (next, width) in clusters {
                let from = if font.rtl { pen - width } else { pen };
                if from + width > area.x && from + width <= area.x + area.width + 0.5 {
                    if start.is_none() || font.rtl {
                        left = from;
                    }
                    start.get_or_insert(at);
                    end = next;
                }
                at = next;
                pen = if font.rtl { from } else { from + width };
            }
            *text = text[start.unwrap_or(end)..end].into();
            *x = left;
        }
    }
}

/// Cuts all items. What `transform` changes is cut afterwards.
pub(crate) fn crop_all(items: &mut [Item], area: &Rect, fonts: &Fonts) {
    let mut turned = 0;
    for item in items {
        match item {
            Item::Open(_) if turned > 0 => turned += 1,
            Item::Open(group) => {
                let is_turned = matches!(
                    group.effect,
                    Effect::Mix {
                        matrix: Some(_),
                        ..
                    }
                );
                // Later there may be more of one that moves.
                if is_turned || group.effect == Effect::None {
                    group.clip = Some(group.clip.map_or(*area, |clip| clip.intersect(area)));
                    turned = i32::from(is_turned);
                }
            }
            Item::Close => turned -= i32::from(turned > 0),
            _ if turned > 0 => {}
            item => crop(item, area, fonts),
        }
    }
}

pub(crate) fn is_visible(item: &Item) -> bool {
    match item {
        Item::Fill { rect, color } => color.a > 0 && rect.width > 0.0 && rect.height > 0.0,
        Item::Image { clip, .. } => clip.width > 0.0 && clip.height > 0.0,
        Item::Text { text, color, .. } => color.a > 0 && !text.is_empty(),
        Item::Shape(shape) => !shape.clip.is_empty(),
        Item::Open(_) | Item::Close => true,
    }
}

/// Puts the items into painting order and removes the ones that draw nothing.
pub(crate) fn sort_items(items: &mut Vec<Item>, mut layers: Vec<Layer>) {
    if !layers.is_empty() {
        // Outer layers come before the layers inside them. If both cover the same items,
        // the outer one was finished last.
        layers.reverse();
        layers.sort_by_key(|layer| (layer.start, std::cmp::Reverse(layer.end)));
        let whole = Layer {
            start: 0,
            end: items.len(),
            head: 0,
            tail: 0,
            level: 0,
        };
        let mut out = Vec::with_capacity(items.len());
        emit(items, &whole, &layers, &mut out);
        *items = out;
    }
    items.retain(is_visible);
    if items.iter().any(|item| matches!(item, Item::Open(_))) {
        *items = finish_groups(std::mem::take(items));
    }
    items.shrink_to_fit();
}

/// Finds the size of all groups, and leaves out those that nobody can see.
fn finish_groups(items: Vec<Item>) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::with_capacity(items.len());
    // Where the open groups begin, and what is in them.
    let mut open: Vec<(usize, Rect)> = Vec::new();
    let mut hidden = 0;
    for item in items {
        match &item {
            Item::Open(_) if hidden > 0 => {
                hidden += 1;
                continue;
            }
            Item::Close if hidden > 0 => {
                hidden -= 1;
                continue;
            }
            _ if hidden > 0 => continue,
            Item::Open(group) => {
                if group.mover.is_none()
                    && matches!(group.effect, Effect::Mix { opacity, .. } if opacity <= 0.0)
                {
                    hidden = 1;
                    continue;
                }
                open.push((out.len(), Rect::default()));
            }
            Item::Close => {
                let Some((start, inside)) = open.pop() else {
                    continue;
                };
                let count = out.len() - start - 1;
                let stays =
                    |item: &Item| matches!(item, Item::Open(own) if own.effect == Effect::None);
                if count == 0 && !stays(&out[start]) {
                    out.pop();
                    continue;
                }
                if let Some(Item::Open(group)) = out.get_mut(start) {
                    (group.count, group.bounds) = (count, inside);
                    if let Some((_, around)) = open.last_mut() {
                        *around = around.join(&group.outside());
                    }
                }
            }
            item => {
                if let Some((_, around)) = open.last_mut() {
                    *around = around.join(&item.bounds());
                }
            }
        }
        out.push(item);
    }
    out
}

fn take(items: &mut [Item], out: &mut Vec<Item>) {
    let empty = Item::Fill {
        rect: Rect::default(),
        color: Color::TRANSPARENT,
    };
    let visible = items.iter_mut().filter(|item| is_visible(item));
    out.extend(visible.map(|item| std::mem::replace(item, empty.clone())));
}

/// `inside` holds all layers within `layer`, at any depth.
fn emit(items: &mut [Item], layer: &Layer, inside: &[Layer], out: &mut Vec<Item>) {
    // Direct children, each with the layers inside it.
    let mut children: Vec<(&Layer, &[Layer])> = Vec::new();
    let mut rest = inside;
    while let Some((child, tail)) = rest.split_first() {
        let count = tail.partition_point(|next| next.start < child.end);
        children.push((child, &tail[..count]));
        rest = &tail[count..];
    }
    let mut order: Vec<usize> = (0..children.len()).collect();
    order.sort_by_key(|at| children[*at].0.level);
    let end = layer.end.saturating_sub(layer.tail).max(layer.start);
    let split = order.partition_point(|at| children[*at].0.level < 0);

    let head = (layer.start + layer.head).min(end);
    take(&mut items[layer.start..head], out);
    for at in &order[..split] {
        emit(items, children[*at].0, children[*at].1, out);
    }
    let mut from = head;
    for (child, _) in &children {
        take(&mut items[from..child.start.max(from)], out);
        from = child.end.max(from);
    }
    take(&mut items[from..end.max(from)], out);
    for at in &order[split..] {
        emit(items, children[*at].0, children[*at].1, out);
    }
    take(&mut items[end..layer.end], out);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(count: u32, layers: Vec<(usize, usize, i32)>) -> Vec<u32> {
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        };
        let mut items: Vec<Item> = (0..count)
            .map(|n| Item::Fill {
                rect,
                color: Color::rgb(n),
            })
            .collect();
        let layers = layers.into_iter().map(|(start, end, level)| Layer {
            start,
            end,
            head: 0,
            tail: 0,
            level,
        });
        sort_items(&mut items, layers.collect());
        let number = |item: &Item| match item {
            Item::Fill { color, .. } => u32::from(color.b),
            _ => 99,
        };
        items.iter().map(number).collect()
    }

    #[test]
    fn paints_layers_in_order() {
        assert_eq!(sorted(4, vec![]), [0, 1, 2, 3]);
        assert_eq!(sorted(4, vec![(1, 2, 0)]), [0, 2, 3, 1]);
        assert_eq!(sorted(4, vec![(1, 2, 5), (2, 3, 1)]), [0, 3, 2, 1]);
        assert_eq!(sorted(4, vec![(3, 4, -1)]), [3, 0, 1, 2]);
        // An inner layer cannot leave the outer one, even with a high level.
        assert_eq!(
            sorted(5, vec![(1, 2, 9), (1, 3, 1), (3, 4, 2)]),
            [0, 4, 2, 1, 3]
        );
        assert_eq!(sorted(3, vec![(0, 2, -1), (0, 2, 3)]), [2, 0, 1]);
    }
}
