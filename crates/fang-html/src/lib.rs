//! HTML parser: turns text into a [`fang_dom::Document`].
//!
//! It follows the parsing chapter of the HTML standard. Known differences:
//! - Elements deeper than [`MAX_DEPTH`] are added next to their parent, and very long
//!   lists of open formatting elements are cut, so hostile pages cannot use up the stack,
//!   the memory or the time of later stages.
//! - Parse errors are not reported.
//! - Declarative shadow roots and `<template for>` are kept as normal templates.

mod entities;
mod tokenizer;
mod tree;
mod xml;

pub use tokenizer::{DoctypeToken, State, Tag, Token, Tokenizer};
pub use tree::{MAX_DEPTH, Parser, Progress, parse, parse_fragment, parse_with_scripting};
pub use xml::from_xml;
