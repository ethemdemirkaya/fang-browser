//! Places the boxes and text of a page. The result is a flat list that can be painted
//! without the document.
//!
//! Every box is placed once, at its final width. Where a box must move afterwards, for
//! example to center it in a table cell, its finished items are shifted.

mod control;
mod direction;
mod flex;
mod float;
mod flow;
mod grid;
mod image;
mod inline;
mod measure;
mod order;
mod position;
mod table;
#[cfg(all(test, windows))]
mod tests;

pub use control::{Control, line};
use fang_css::{Color, Style, Styles, Viewport};
use fang_dom::{Document, NodeId};
use fang_text::{Font, Fonts};
pub use flow::font;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }

    /// The part that lies inside `other`. It has no size if they do not touch.
    pub fn intersect(&self, other: &Self) -> Self {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        let right = (self.x + self.width).min(other.x + other.width);
        let bottom = (self.y + self.height).min(other.y + other.height);
        Self {
            x,
            y,
            width: (right - x).max(0.0),
            height: (bottom - y).max(0.0),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Fill {
        rect: Rect,
        color: Color,
    },
    Text {
        x: f32,
        baseline: f32,
        text: Box<str>,
        font: Font,
        color: Color,
    },
    /// A picture, stretched to `rect`, or a control. Only the part inside `clip` is visible.
    Image {
        rect: Rect,
        clip: Rect,
        /// The `<img>`, `<input>` or similar.
        node: NodeId,
    },
}

#[derive(Debug)]
pub struct Page {
    pub height: f32,
    pub background: Color,
    pub items: Vec<Item>,
    /// Clickable areas with their link, label or control. Later ones are above earlier ones.
    pub links: Vec<(Rect, NodeId)>,
}

/// Knows the natural size of the pictures of a page.
pub trait Images {
    /// Width and height in CSS pixels, or `None` while the picture is not available.
    fn size(&self, node: NodeId) -> Option<(f32, f32)>;

    /// The content of an `<input>`, `<textarea>` or `<select>`. `None` if it is no control
    /// with a size of its own.
    fn control(&self, node: NodeId, style: &Style, fonts: &Fonts) -> Option<Control> {
        let _ = (node, style, fonts);
        None
    }
}

/// For pages whose pictures are not loaded.
pub struct NoImages;

impl Images for NoImages {
    fn size(&self, _: NodeId) -> Option<(f32, f32)> {
        None
    }
}

/// Lays out a document for the given page area.
pub fn layout(doc: &Document, styles: &Styles, fonts: &Fonts, viewport: Viewport) -> Page {
    layout_with_images(doc, styles, fonts, viewport, &NoImages)
}

/// Like [`layout`], with the natural sizes of pictures.
pub fn layout_with_images(
    doc: &Document,
    styles: &Styles,
    fonts: &Fonts,
    viewport: Viewport,
    images: &dyn Images,
) -> Page {
    flow::run(doc, styles, fonts, viewport, images)
}
