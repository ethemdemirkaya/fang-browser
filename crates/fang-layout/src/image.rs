//! Pictures: boxes with a size of their own instead of content.

use crate::decor::{fit, rounded};
use crate::flow::{Elem, Flow, across, along, sides};
use crate::measure::border_box;
use crate::{Effect, Group, Item, Rect};
use fang_css::Size;

/// What is known about a picture before it is drawn.
#[derive(Clone, Copy)]
pub(crate) struct Picture {
    size: (f32, f32),
    /// Width divided by height.
    ratio: Option<f32>,
    /// As wide as there is room, if nothing else is said.
    fills: bool,
}

impl<'a> Flow<'a> {
    /// The picture of an `<img>`. `None` if nothing is known about its size; then the
    /// alternative text is shown.
    pub fn picture(&self, elem: Elem<'a>) -> Option<Picture> {
        if let Some(control) = self.control(elem) {
            return Some(Picture {
                size: (control.width, control.height),
                ratio: None,
                fills: false,
            });
        }
        if elem.name == "svg" {
            return self.drawing(elem);
        }
        if !matches!(elem.name, "img" | "input" | "video") {
            return None;
        }
        let style = elem.style;
        let ratio = |(width, height): (f32, f32)| {
            let ratio = width / height;
            (ratio.is_finite() && ratio > 0.0).then_some(ratio)
        };
        let own = style.rare().aspect_ratio;
        let natural = self
            .images
            .size(elem.id)
            .filter(|(width, height)| width.is_finite() && height.is_finite());
        if let Some(size) = natural {
            return Some(Picture {
                size,
                ratio: ratio(size).or(own),
                fills: false,
            });
        }
        // The attributes keep the right shape free until the picture is loaded.
        let element = self.doc.element(elem.id)?;
        let attribute = |name| element.attr(name)?.trim().parse::<f32>().ok();
        let shape = attribute("width").zip(attribute("height"));
        let sized = style.width != Size::Auto || style.height != Size::Auto;
        (sized || shape.is_some() || elem.name == "video").then(|| Picture {
            size: (0.0, 0.0),
            ratio: own.or_else(|| ratio(shape?)),
            fills: false,
        })
    }

    /// An `<svg>` has the shape of its `viewBox`, but no size of its own.
    fn drawing(&self, elem: Elem<'a>) -> Option<Picture> {
        let view = self.doc.element(elem.id)?.attr("viewBox").unwrap_or("");
        let numbers = view
            .split([' ', ',', '\t', '\n'])
            .filter(|part| !part.is_empty());
        let numbers: Vec<f32> = numbers.map_while(|part| part.parse().ok()).collect();
        let ratio = match numbers[..] {
            [_, _, width, height] => Some(width / height),
            _ => None,
        };
        let ratio = ratio.filter(|ratio| ratio.is_finite() && *ratio > 0.0);
        let ratio = elem.style.rare().aspect_ratio.or(ratio);
        Some(Picture {
            size: (300.0, ratio.map_or(150.0, |ratio| 300.0 / ratio)),
            ratio,
            fills: ratio.is_some(),
        })
    }

    /// Width and height of the border box. `width` is set if it was already decided.
    /// Percentages count only when `base`, the width of the container, is known.
    pub fn picture_size(
        &self,
        elem: Elem<'a>,
        picture: Picture,
        base: Option<f32>,
        width: Option<f32>,
    ) -> (f32, f32) {
        let style = elem.style;
        let sides = sides(style, base.unwrap_or(0.0));
        let (sides_x, sides_y) = (across(sides), along(sides));
        let limit = |size: Size| {
            let size = match base {
                Some(base) => size.resolve(base)?,
                None => size.px()?,
            };
            Some(border_box(style, size, sides_x) - sides_x)
        };
        let forced = width.map(|width| (width - sides_x).max(0.0));
        let width = forced.or_else(|| limit(style.width));
        let height = self.css_height(style, style.height, sides_y);
        let ratio = picture.ratio;
        let (mut w, mut h) = match (width, height) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, ratio.map_or(picture.size.1, |ratio| w / ratio)),
            (None, Some(h)) => (ratio.map_or(picture.size.0, |ratio| h * ratio), h),
            (None, None) => match (picture.fills, base, ratio) {
                (true, Some(base), Some(ratio)) => {
                    let width = (base - sides_x).max(0.0);
                    (width, width / ratio)
                }
                _ => picture.size,
            },
        };
        // Limits on one side keep the shape if the other side is free.
        if forced.is_none() {
            let limited = w
                .min(limit(style.max_width).unwrap_or(f32::INFINITY))
                .max(limit(style.min_width).unwrap_or(0.0));
            if limited != w && height.is_none() {
                h = ratio.map_or(h, |ratio| limited / ratio);
            }
            w = limited;
        }
        let max = self.css_height(style, style.max_height, sides_y);
        let min = self.css_height(style, style.min_height, sides_y);
        let limited = h.min(max.unwrap_or(f32::INFINITY)).max(min.unwrap_or(0.0));
        if limited != h && width.is_none() {
            w = ratio.map_or(w, |ratio| (limited * ratio).min(w.max(1.0)));
        }
        (w + sides_x, limited + sides_y)
    }

    /// Adds the picture itself and makes it clickable.
    pub fn put_picture(&mut self, elem: Elem<'a>, border: Rect) {
        let sides = sides(elem.style, self.cx.width);
        let rect = Rect {
            x: border.x + sides.left,
            y: border.y + sides.top,
            width: (border.width - across(sides)).max(0.0),
            height: (border.height - along(sides)).max(0.0),
        };
        if !elem.style.hidden {
            let style = elem.style;
            let natural = self.images.size(elem.id);
            let item = Item::Image {
                rect: fit(style, rect, natural),
                clip: rect,
                node: elem.id,
            };
            let area = rounded(style, border).shrink(sides);
            let round = area.is_round().then_some(Effect::Round(area));
            // Colours can carry the opacity of the elements around, but pictures cannot.
            let mixed = (style.opacity < 1.0).then(|| Effect::Mix {
                opacity: style.opacity,
                matrix: None,
                filters: [].into(),
                masks: Vec::new(),
            });
            let mut ends = 0;
            for effect in mixed.into_iter().chain(round) {
                let open = Item::Open(Box::new(Group::new(effect)));
                self.page.items.push(open);
                ends += 1;
            }
            self.page.items.push(item);
            self.page
                .items
                .extend(std::iter::repeat_n(Item::Close, ends));
        }
        let own = self.is_target(elem).then_some(elem.id);
        if own.is_none() || !elem.style.hidden {
            self.add_link(border, own.or(self.link));
        }
    }
}
