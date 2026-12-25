//! Form controls: what the person entered, whether that is allowed, and what a form sends.
//!
//! Knows nothing about painting, windows or the network. The document stays as the page wrote
//! it; [`Controls`] only holds what is different from it.

mod check;
mod controls;
mod edit;
mod encode;
mod kind;
mod login;
mod send;

pub use check::Fault;
pub use controls::{Controls, File};
pub use edit::{Editor, Step};
pub use encode::{Body, Encoding, Entry, Piece, Value, body, boundary, query};
pub use kind::{
    Kind, Text, form_of, group, is_disabled, label_of, labelled, members, option_text, options,
};
pub use login::{Login, LoginFields};
pub use send::{Method, Plan};
