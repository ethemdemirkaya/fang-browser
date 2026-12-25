//! Final work on the item list: sorting overlapping boxes.

use crate::{Effect, Item, Rect};
use fang_css::Color;
use std::ops::Range;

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

fn is_visible(item: &Item) -> bool {
    match item {
        Item::Fill { rect, color } => color.a > 0 && rect.width > 0.0 && rect.height > 0.0,
        Item::Image { clip, .. } => clip.width > 0.0 && clip.height > 0.0,
        Item::Text { text, color, .. } => color.a > 0 && !text.is_empty(),
        Item::Shape(shape) => !shape.clip.is_empty(),
        Item::Open(_) | Item::Close => true,
    }
}

/// Puts the items into painting order and removes the ones that draw nothing. `panes` is either
/// empty or has the pane of every item, and stays that way.
pub(crate) fn sort_items(items: &mut Vec<Item>, panes: &mut Vec<u32>, mut layers: Vec<Layer>) {
    let has_groups = items.iter().any(|item| matches!(item, Item::Open(_)));
    if layers.is_empty() && panes.is_empty() && !has_groups {
        items.retain(is_visible);
        items.shrink_to_fit();
        return;
    }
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
    let mut order = Vec::with_capacity(items.len());
    emit(items, &whole, &layers, &mut order);
    if has_groups {
        order = finish_groups(items, order);
    }
    let empty = Item::Fill {
        rect: Rect::default(),
        color: Color::TRANSPARENT,
    };
    let sorted = order.iter().map(|at| {
        let item = &mut items[*at as usize];
        std::mem::replace(item, empty.clone())
    });
    *items = sorted.collect();
    if !panes.is_empty() {
        *panes = order.iter().map(|at| panes[*at as usize]).collect();
    }
}

/// Counts what is in the groups, and leaves out those that nobody can see.
fn finish_groups(items: &mut [Item], order: Vec<u32>) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::with_capacity(order.len());
    // Where the open groups begin.
    let mut open: Vec<usize> = Vec::new();
    let mut hidden = 0;
    for at in order {
        match &items[at as usize] {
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
                if matches!(group.effect, Effect::Mix { opacity, .. } if opacity <= 0.0) {
                    hidden = 1;
                    continue;
                }
                open.push(out.len());
            }
            Item::Close => {
                let Some(start) = open.pop() else {
                    continue;
                };
                let count = out.len() - start - 1;
                if count == 0 {
                    out.pop();
                    continue;
                }
                if let Item::Open(group) = &mut items[out[start] as usize] {
                    group.count = count;
                }
            }
            _ => {}
        }
        out.push(at);
    }
    out
}

fn take(items: &[Item], range: Range<usize>, out: &mut Vec<u32>) {
    let visible = range.filter(|at| is_visible(&items[*at]));
    out.extend(visible.map(|at| at as u32));
}

/// `inside` holds all layers within `layer`, at any depth.
fn emit(items: &[Item], layer: &Layer, inside: &[Layer], out: &mut Vec<u32>) {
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
    take(items, layer.start..head, out);
    for at in &order[..split] {
        emit(items, children[*at].0, children[*at].1, out);
    }
    let mut from = head;
    for (child, _) in &children {
        take(items, from..child.start.max(from), out);
        from = child.end.max(from);
    }
    take(items, from..end.max(from), out);
    for at in &order[split..] {
        emit(items, children[*at].0, children[*at].1, out);
    }
    take(items, end..layer.end, out);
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
        sort_items(&mut items, &mut Vec::new(), layers.collect());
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
