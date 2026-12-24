//! CSS: parsing, selector matching, and computing the style of every element.

mod parser;
mod selector;
mod style;
mod value;

pub use parser::Stylesheet;
pub use style::{Align, Display, Edges, Family, LineHeight, Style, Styles, compute};
pub use value::{Color, Size, Viewport};
