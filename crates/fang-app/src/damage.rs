//! Finds out which parts of the window look different after a change, so that only they are
//! painted again.

use fang_css::Color;
use fang_dom::NodeId;
use fang_layout::{Effect, Group, Item, Page, Rect};
use std::collections::HashMap;
use std::fmt::Write;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

/// More areas are painted as fewer larger ones.
const MAX_AREAS: usize = 4;

/// In device pixels from the corner of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

impl Area {
    fn size(&self) -> usize {
        self.width * self.height
    }

    pub fn join(&self, other: &Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        let right = (self.x + self.width).max(other.x + other.width);
        let bottom = (self.y + self.height).max(other.y + other.height);
        Self {
            x,
            y,
            width: right - x,
            height: bottom - y,
        }
    }
}

/// What was painted, without the content itself.
pub struct Prints {
    background: Color,
    /// A hash of each item, and where it is.
    list: Vec<(u64, Rect)>,
}

/// Something that may look different every time.
const UNKNOWN: u64 = 0;

struct Reader<'a> {
    rows: Range<f32>,
    /// A number for the picture in an element, if it is known.
    picture: &'a dyn Fn(NodeId, Rect) -> Option<u64>,
    out: Vec<(u64, Rect)>,
}

struct Text<'a>(&'a mut DefaultHasher);

impl Write for Text<'_> {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        self.0.write(text.as_bytes());
        Ok(())
    }
}

/// Reads the items that can be seen in these rows of the page.
pub fn prints(
    page: &Page,
    rows: Range<f32>,
    picture: &dyn Fn(NodeId, Rect) -> Option<u64>,
) -> Prints {
    let mut reader = Reader {
        rows,
        picture,
        out: Vec::new(),
    };
    reader.items(&page.items, None);
    Prints {
        background: page.background,
        list: reader.out,
    }
}

impl Reader<'_> {
    fn items(&mut self, items: &[Item], clip: Option<Rect>) {
        let mut at = 0;
        while let Some(item) = items.get(at) {
            at += 1;
            let mut area = match item {
                Item::Open(group) => group.outside(),
                item => item.bounds(),
            };
            if let Some(clip) = &clip {
                area = area.intersect(clip);
            }
            let count = match item {
                Item::Open(group) => group.count.min(items.len() - at),
                _ => 0,
            };
            let inside = &items[at..at + count];
            at += count;
            if area.is_empty() || area.y >= self.rows.end || area.y + area.height <= self.rows.start
            {
                continue;
            }
            match item {
                Item::Close => {}
                Item::Open(group) if is_plain(group) => self.items(inside, clip),
                Item::Open(group) => {
                    let mut hasher = DefaultHasher::new();
                    // Only the look counts, not whether it moves.
                    let _ = write!(Text(&mut hasher), "{:?}{:?}", group.effect, group.clip);
                    let mut known = true;
                    for item in inside {
                        known &= self.hash(item, &mut hasher);
                    }
                    let hash = if known { hasher.finish() } else { UNKNOWN };
                    self.out.push((hash, area));
                }
                item => {
                    let mut hasher = DefaultHasher::new();
                    let known = self.hash(item, &mut hasher);
                    if let Some(clip) = &clip {
                        hash_rect(clip, &mut hasher);
                    }
                    let hash = if known { hasher.finish() } else { UNKNOWN };
                    self.out.push((hash, area));
                }
            }
        }
    }

    /// Returns `false` if nobody knows how it looks.
    fn hash(&self, item: &Item, hasher: &mut DefaultHasher) -> bool {
        match item {
            Item::Fill { rect, color } => {
                hash_rect(rect, hasher);
                (color.r, color.g, color.b, color.a).hash(hasher);
            }
            Item::Image { rect, clip, node } => {
                hash_rect(rect, hasher);
                hash_rect(clip, hasher);
                let Some(picture) = (self.picture)(*node, *rect) else {
                    return false;
                };
                picture.hash(hasher);
            }
            Item::Open(group) => {
                let _ = write!(Text(hasher), "{:?}{:?}", group.effect, group.clip);
            }
            item => {
                let _ = write!(Text(hasher), "{item:?}");
            }
        }
        true
    }
}

fn hash_rect(rect: &Rect, hasher: &mut DefaultHasher) {
    let sides = [rect.x, rect.y, rect.width, rect.height];
    sides.map(f32::to_bits).hash(hasher);
}

/// Whether a group looks like its items alone.
fn is_plain(group: &Group) -> bool {
    match &group.effect {
        Effect::None => true,
        Effect::Round(_) => false,
        Effect::Mix {
            opacity,
            matrix,
            filters,
            masks,
        } => *opacity >= 1.0 && matrix.is_none() && filters.is_empty() && masks.is_empty(),
    }
}

/// The places on the page that look different, or `None` if everything may.
pub fn compare(old: &Prints, new: &Prints) -> Option<Vec<Rect>> {
    if old.background != new.background {
        return None;
    }
    let mut left: HashMap<u64, usize> = HashMap::new();
    for (hash, _) in old.list.iter().filter(|(hash, _)| *hash != UNKNOWN) {
        *left.entry(*hash).or_default() += 1;
    }
    let mut out = Vec::new();
    let mut same = Vec::new();
    for (hash, area) in &new.list {
        match left.get_mut(hash).filter(|count| **count > 0) {
            Some(count) => {
                *count -= 1;
                same.push(*hash);
            }
            None => out.push(*area),
        }
    }
    // What stays must also stay above or below the same things.
    let mut order = same.into_iter();
    for (hash, area) in &old.list {
        match left.get_mut(hash).filter(|count| **count > 0) {
            Some(count) => {
                *count -= 1;
                out.push(*area);
            }
            None if *hash == UNKNOWN => out.push(*area),
            None if order.next() == Some(*hash) => {}
            None => return None,
        }
    }
    Some(out)
}

/// The pixels of a window with `width` and `height` that these places cover. `first` is its
/// first row. `None` if it is faster to paint everything.
pub fn areas(places: &[Rect], scale: f32, first: f32, (width, height): (usize, usize)) -> Option<Vec<Area>> {
    let mut out: Vec<Area> = Vec::new();
    for place in places {
        // One more on each side for smooth edges.
        let range = |from: f32, size: f32, limit: usize| {
            let start = ((from.floor() - 1.0).max(0.0) as usize).min(limit);
            start..((from + size).ceil() + 1.0).clamp(0.0, limit as f32) as usize
        };
        let columns = range(place.x * scale, place.width * scale, width);
        let rows = range(place.y * scale - first, place.height * scale, height);
        if columns.is_empty() || rows.is_empty() {
            continue;
        }
        let mut area = Area {
            x: columns.start,
            y: rows.start,
            width: columns.len(),
            height: rows.len(),
        };
        // Those that nearly touch are one.
        while let Some(at) = out.iter().position(|other| {
            let both = area.join(other).size();
            both <= (area.size() + other.size()) * 5 / 4
        }) {
            area = area.join(&out.swap_remove(at));
        }
        out.push(area);
        if out.len() > MAX_AREAS {
            let last = out.swap_remove(MAX_AREAS);
            let waste = |other: &Area| last.join(other).size() - other.size();
            let near = (0..MAX_AREAS).min_by_key(|at| waste(&out[*at])).unwrap_or(0);
            out[near] = out[near].join(&last);
        }
    }
    let sum: usize = out.iter().map(Area::size).sum();
    (sum * 5 <= width * height * 3).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fang_css::{Stylesheet, Viewport, compute};
    use fang_text::Fonts;

    fn page(html: &str) -> Prints {
        let view = Viewport {
            width: 300.0,
            height: 200.0,
        };
        let doc = fang_html::parse(html);
        let css = "body{margin:0} p{margin:0;height:20px} .a{background:red}\
                   .o{opacity:.5} .r{border-radius:4px;overflow:hidden}";
        let styles = compute(&doc, &[Stylesheet::parse(css, view)], view);
        let page = fang_layout::layout(&doc, &styles, &Fonts::new(), view);
        prints(&page, 0.0..200.0, &|_, _| None)
    }

    fn rows(old: &str, new: &str) -> Option<Vec<(f32, f32)>> {
        let found = compare(&page(old), &page(new))?;
        Some(found.iter().map(|area| (area.y, area.y + area.height)).collect())
    }

    #[test]
    fn finds_what_changed() {
        let old = "<p>one<p>two<p class=a>three";
        assert_eq!(rows(old, old), Some(vec![]));
        assert_eq!(rows(old, "<p>one<p class=a>two<p class=a>three"), Some(vec![(20.0, 40.0)]));
        let changed = rows(old, "<p>one<p>2<p class=a>three").unwrap();
        assert!(changed.len() == 2 && changed.iter().all(|row| row.1 < 60.0));
        assert_eq!(rows(old, "<style>body{background:red}</style>").is_none(), false);
        // The same things in another order.
        let layers = |one: u8, other: u8| {
            let p = |level, color| {
                format!("<p style='position:absolute;top:0;width:9px;z-index:{level};background:{color}'>")
            };
            format!("{}{}", p(one, "red"), p(other, "blue"))
        };
        assert_eq!(rows(&layers(1, 2), &layers(2, 1)), None);
        // Groups count as a whole, and what nobody knows has always changed.
        let group = |text: &str| format!("<div class=o><p class=a>{text}<p class=a>x</div>");
        assert_eq!(rows(&group("a"), &group("b")).unwrap().len(), 2);
        assert_eq!(rows("<img width=9 height=9>", "<img width=9 height=9>").unwrap().len(), 2);
    }

    #[test]
    fn joins_areas() {
        let place = |x: f32, y: f32| Rect {
            x,
            y,
            width: 10.0,
            height: 10.0,
        };
        let found = |places: &[Rect]| areas(places, 1.0, 100.0, (200, 200));
        let one = found(&[place(20.0, 120.0), place(25.0, 120.0), place(20.0, 900.0)]).unwrap();
        assert_eq!(one, [Area { x: 19, y: 19, width: 17, height: 12 }]);
        let many: Vec<_> = (0..9).map(|at| place(at as f32 * 20.0, 100.0 + at as f32 * 20.0)).collect();
        assert!(found(&many).unwrap().len() <= MAX_AREAS);
        // Almost everything.
        let large = Rect { x: 0.0, y: 100.0, width: 200.0, height: 150.0 };
        assert_eq!(found(&[large]), None);
        assert_eq!(found(&[place(-50.0, 100.0)]), Some(vec![]));
    }
}
