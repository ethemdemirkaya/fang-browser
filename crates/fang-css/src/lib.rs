//! CSS: parsing, selector matching, and computing the style of every element.

mod cascade;
mod color;
mod computed;
mod decor;
mod font;
mod gradient;
mod grid;
mod hints;
mod mix;
mod motion;
mod parser;
mod query;
mod selector;
mod state;
mod style;
mod timeline;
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
pub use motion::{Animation, Curve, Direction, Motion, Timing, Transition};
pub use parser::{Import, Join, Stylesheet, imports, prefer_reduced_motion};
pub use query::{Entry, Selectors, entries, knows, media_matches};
pub use state::{State, States, Untouched};
pub use style::{
    Align, Bidi, Case, Clear, Display, Edges, Float, ItemAlign, Justify, LineHeight, ListStyle,
    Moving, Overflow, OverflowWrap, Position, Rare, Style, TextStyle, VerticalAlign, WhiteSpace,
    WordBreak,
};
pub use timeline::{Changed, MotionEvent, MotionKind, Part, Timeline};
pub use value::{Color, Size, Viewport};
pub use vector::VectorValue;
