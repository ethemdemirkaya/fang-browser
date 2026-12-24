//! CSS: parsing, selector matching, and computing the style of every element.

mod cascade;
mod font;
mod grid;
mod hints;
mod parser;
mod selector;
mod style;
mod value;
mod vars;

pub use cascade::{Styles, compute};
pub use font::{Family, FontFace, FontSource, Lang};
pub use grid::{Area, Line, MAX_LINES, Track, TrackSize, Tracks};
pub use parser::Stylesheet;
pub use style::{
    Align, Bidi, Case, Clear, Display, Edges, Float, ItemAlign, Justify, LineHeight, ListStyle,
    Overflow, OverflowWrap, Position, Rare, Style, TextStyle, VerticalAlign, WhiteSpace, WordBreak,
};
pub use value::{Color, Size, Viewport};
