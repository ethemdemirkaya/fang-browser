//! States of elements that selectors such as `:focus` ask for. Most are not in the document.

use fang_dom::{Document, NodeId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Under the mouse, also through something inside.
    Hover,
    /// Pressed with the mouse.
    Active,
    Focus,
    /// Has the focus and should show it.
    FocusVisible,
    /// The focus is on the element or inside it.
    FocusWithin,
    Checked,
    Disabled,
    Enabled,
    Required,
    Optional,
    ReadOnly,
    ReadWrite,
    PlaceholderShown,
    Valid,
    Invalid,
}

/// Knows the states of the elements of a document.
pub trait States {
    fn is(&self, doc: &Document, id: NodeId, state: State) -> bool;
}

/// A page that nobody has touched yet: only what its attributes say.
pub struct Untouched;

impl States for Untouched {
    fn is(&self, doc: &Document, id: NodeId, state: State) -> bool {
        let Some(element) = doc.element(id) else {
            return false;
        };
        let has = |name| element.attr(name).is_some();
        let control = matches!(
            &*element.name,
            "button" | "input" | "select" | "textarea" | "option" | "optgroup" | "fieldset"
        );
        match state {
            State::Checked => has("checked") || has("selected"),
            State::Disabled => control && has("disabled"),
            State::Enabled => control && !has("disabled"),
            _ => false,
        }
    }
}
