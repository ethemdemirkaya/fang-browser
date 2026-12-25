//! CSS: parsing, selector matching, and computing the style of every element.

mod cascade;
mod color;
mod computed;
mod decor;
mod font;
mod gradient;
mod grid;
mod hints;
mod paper;
mod parser;
mod query;
mod selector;
mod state;
mod style;
mod value;
mod vars;
mod vector;

pub use cascade::{Styles, compute, compute_with};
pub use computed::computed;
pub use decor::{
    Area as BoxArea, Decor, Filter, Fit, Layer, LayerSize, LineKind, Picture, Repeat, Shadow, Step,
};
pub use font::{Family, FontFace, FontSource, Lang};
pub use gradient::{Extent, Gradient, Shape as GradientShape, Stop};
pub use grid::{Area, Line, MAX_LINES, Track, TrackSize, Tracks};
pub use paper::{PaperSize, PaperStyle, paper};
pub use parser::{Import, Join, Stylesheet, imports};
pub use query::{Entry, Selectors, entries, knows, media_matches};
pub use state::{State, States, Untouched};
pub use style::{
    Align, Bidi, Break, Breaks, Case, Clear, Display, Edges, Float, ItemAlign, Justify, LineHeight,
    ListStyle, Overflow, OverflowWrap, Position, Rare, Style, TextStyle, VerticalAlign, WhiteSpace,
    WordBreak,
};
pub use value::{Color, Size, Viewport};
pub use vector::VectorValue;
