//! HTML parser: turns text into a [`fang_dom::Document`].
//!
//! This is a first version. It follows the common recovery rules, but it does not
//! implement the adoption agency algorithm or foster parenting yet.

mod entities;
mod tokenizer;
mod tree;

pub use tokenizer::{Token, Tokenizer};
pub use tree::parse;
