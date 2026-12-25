//! Boxes that move: what is painted for them can be renewed without a new layout.

use crate::decor::{Look, matrix};
use crate::order::{crop, is_visible};
use crate::{Effect, Group, Images, Item, Matrix, Page, Rect};
use fang_css::{Style, Viewport};
use fang_text::Fonts;
use std::collections::HashMap;

/// The groups around an item, from the outermost one.
#[derive(Default)]
struct Around {
    /// Where each of them ends, and which part of what is inside can be seen.
    open: Vec<(usize, Option<Matrix>, Option<Rect>)>,
}

impl Around {
    /// Goes on to the item at this place.
    fn go_to(&mut self, at: usize) {
        while self.open.last().is_some_and(|(end, ..)| *end <= at) {
            self.open.pop();
        }
    }

    /// Goes into the group at this place.
    fn enter(&mut self, at: usize, group: &Group) {
        let (matrix, clip) = match &group.effect {
            Effect::None => (None, None),
            Effect::Round(area) => (None, Some(area.rect)),
            Effect::Mix { matrix, .. } => (*matrix, None),
        };
        let clip = match (clip, group.clip) {
            (Some(clip), Some(own)) => Some(clip.intersect(&own)),
            (clip, own) => clip.or(own),
        };
        self.open.push((at + group.count + 1, matrix, clip));
    }

    /// Where this area can be seen on the page.
    fn seen(&self, mut area: Rect) -> Rect {
        for (_, matrix, clip) in self.open.iter().rev() {
            if let Some(matrix) = matrix {
                area = matrix.bounds(area);
            }
            if let Some(clip) = clip {
                area = area.intersect(clip);
            }
        }
        area
    }
}

/// Where boxes that move can be seen on their way. `poses` are the styles that they get.
pub(crate) fn places<'a>(
    items: &[Item],
    poses: impl Iterator<Item = (u16, &'a Style)>,
) -> HashMap<u16, Rect> {
    let mut styles: HashMap<u16, Vec<&Style>> = HashMap::new();
    poses.for_each(|(tag, style)| styles.entry(tag).or_default().push(style));
    let mut found: HashMap<u16, Rect> = HashMap::new();
    let mut around = Around::default();
    for (at, item) in items.iter().enumerate() {
        around.go_to(at);
        let Item::Open(group) = item else { continue };
        if let Some(mover) = &group.mover {
            let inside = group.bounds.join(&mover.rect);
            let mut area = group.outside().join(&inside);
            for style in styles.get(&mover.tag).into_iter().flatten() {
                if let Some(matrix) = matrix(style, mover.rect) {
                    area = area.join(&matrix.bounds(inside));
                }
            }
            if let Some(clip) = &group.clip {
                area = area.intersect(clip);
            }
            let place = found.entry(mover.tag).or_default();
            *place = place.join(&around.seen(area));
        }
        around.enter(at, group);
    }
    found
}

/// The first group of a moving box that is painted again, and the areas that look different.
pub(crate) fn refresh<'a>(
    page: &mut Page,
    style: &dyn Fn(u16) -> Option<&'a Style>,
    (images, fonts, view): (&dyn Images, &Fonts, Viewport),
) -> Vec<Rect> {
    let mut areas = Vec::new();
    let mut around = Around::default();
    let mut grown = false;
    let mut at = 0;
    while at < page.items.len() {
        around.go_to(at);
        let Item::Open(group) = &mut page.items[at] else {
            at += 1;
            continue;
        };
        let mover = group.mover;
        if let Some(mover) = mover
            && let Some(style) = style(mover.tag)
        {
            let look = Look {
                images,
                window: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: view.width,
                    height: view.height,
                },
                width: mover.width,
            };
            let old = group.outside();
            if group.effect == Effect::None {
                let mut new = Vec::new();
                if !style.hidden {
                    look.box_items(style, mover.rect, &mut new);
                }
                if let Some(clip) = &group.clip {
                    new.iter_mut().for_each(|item| crop(item, clip, fonts));
                }
                new.retain(is_visible);
                let bounds = new.iter().map(Item::bounds);
                group.bounds = bounds.fold(Rect::default(), |all, own| all.join(&own));
                let count = std::mem::replace(&mut group.count, new.len());
                let new_area = group.outside();
                let is_same = new[..] == page.items[at + 1..at + 1 + count];
                if !is_same {
                    let new_count = new.len();
                    page.items.splice(at + 1..at + 1 + count, new);
                    resize(&mut page.items, &mut around, at, count, new_count);
                    areas.push(around.seen(old.join(&new_area)));
                    grown = true;
                }
            } else {
                group.effect = look.mix(style, mover.rect).effect;
                areas.push(around.seen(old.join(&group.outside())));
                grown = true;
            }
        }
        if let Item::Open(group) = &page.items[at] {
            around.enter(at, group);
        }
        at += 1;
    }
    if grown {
        measure(&mut page.items);
    }
    areas
}

/// The groups around `at` have another number of items now.
fn resize(items: &mut [Item], around: &mut Around, at: usize, old: usize, new: usize) {
    if old == new {
        return;
    }
    let ends: Vec<usize> = around.open.iter().map(|(end, ..)| *end).collect();
    for (end, ..) in &mut around.open {
        *end = *end + new - old;
    }
    // Those that are open now began before, and ended behind this place.
    let mut from = 0;
    for end in ends {
        while from < at {
            from += 1;
            if let Item::Open(group) = &mut items[from - 1]
                && from + group.count == end
            {
                group.count = group.count + new - old;
                break;
            }
        }
    }
}

/// Finds the size of groups again.
fn measure(items: &mut [Item]) {
    let mut open: Vec<(usize, usize, Rect)> = Vec::new();
    for at in 0..=items.len() {
        while let Some((start, end, inside)) = open.last().copied()
            && end <= at
        {
            open.pop();
            if let Item::Open(group) = &mut items[start] {
                group.bounds = inside;
                if let Some((.., around)) = open.last_mut() {
                    *around = around.join(&group.outside());
                }
            }
        }
        match items.get(at) {
            Some(Item::Open(group)) => open.push((at, at + group.count + 1, Rect::default())),
            Some(item) => {
                if let Some((.., around)) = open.last_mut() {
                    *around = around.join(&item.bounds());
                }
            }
            None => {}
        }
    }
}

impl Page {
    /// Where boxes that move can be seen on their way, by their number. `poses` are the styles
    /// that they get.
    pub fn movers<'a>(&self, poses: impl Iterator<Item = (u16, &'a Style)>) -> HashMap<u16, Rect> {
        places(&self.items, poses)
    }

    /// Gives boxes that move their new look. `style` knows those that changed. Returns the areas
    /// of the page that are different now.
    pub fn move_boxes<'a>(
        &mut self,
        style: &dyn Fn(u16) -> Option<&'a Style>,
        images: &dyn Images,
        fonts: &Fonts,
        viewport: Viewport,
    ) -> Vec<Rect> {
        refresh(self, style, (images, fonts, viewport))
    }
}
