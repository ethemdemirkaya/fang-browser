//! Places the boxes and text of a page. The result is a flat list that can be painted
//! without the document.

mod flow;

use fang_css::Color;
use fang_text::Font;
pub use flow::layout;

#[derive(Clone, Copy, Debug, PartialEq)]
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
}

#[derive(Debug)]
pub struct Page {
    pub height: f32,
    pub background: Color,
    pub items: Vec<Item>,
    /// Clickable areas and the `href` they lead to.
    pub links: Vec<(Rect, Box<str>)>,
}
