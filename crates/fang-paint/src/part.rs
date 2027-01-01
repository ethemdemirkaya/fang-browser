//! Pictures of single parts of a page, for files that cannot describe them in another way.

use crate::painter::{Painter, View};
use crate::{Canvas, Pictures, nearest};
use fang_image::Image;
use fang_layout::{Page, Rect};
use fang_text::Fonts;

/// Paints `area` of a page on nothing. The background of the page is left out.
pub fn part(page: &Page, area: Rect, scale: f32, fonts: &Fonts, pictures: &dyn Pictures) -> Image {
    let corner = (nearest(area.x * scale), nearest(area.y * scale));
    let side = |from: f32, size: f32, corner: f32| {
        let end = nearest((from + size) * scale) - corner;
        end.clamp(1.0, 16_384.0) as usize
    };
    let width = side(area.x, area.width, corner.0);
    let height = side(area.y, area.height, corner.1);
    let view = View {
        scale,
        shift: (0.0, 0.0),
        corner,
        window: 0.0,
    };
    let paint = |canvas: &mut Canvas| {
        Painter::new(fonts, pictures, canvas).items(&page.items, view, canvas, 0);
    };
    crate::painter::layer(width, height, paint)
}
