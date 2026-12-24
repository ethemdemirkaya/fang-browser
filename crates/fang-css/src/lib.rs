//! CSS: parsing, selector matching, and computing the style of every element.

mod cascade;
mod grid;
mod hints;
mod parser;
mod selector;
mod style;
mod value;
mod vars;

pub use cascade::{Styles, compute};
pub use grid::{Area, Line, MAX_LINES, Track, TrackSize, Tracks};
pub use parser::Stylesheet;
pub use style::{
    Align, Clear, Display, Edges, Family, Float, ItemAlign, Justify, LineHeight, ListStyle,
    Overflow, Position, Rare, Style, VerticalAlign, WhiteSpace,
};
pub use value::{Color, Size, Viewport};
