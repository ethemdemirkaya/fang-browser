//! What is at a place of the page, for the menu of the right mouse button.

use crate::forms::Private;
use crate::message::MAX_URL;
use crate::wire::{Reader, Result, Writer};

/// A name for a file, from `download` of a link.
pub const MAX_SAVE: usize = 1 << 10;
/// Enough of the selected text to search for it. It is copied on its own.
pub const MAX_SELECTED: usize = 2 << 10;

/// A text field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Field {
    /// Something can be typed.
    pub editable: bool,
    /// There is text in it, and some of it is selected.
    pub filled: bool,
    pub selected: bool,
    /// A password, which cannot be copied.
    pub secret: bool,
}

/// Addresses that are too long are left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub link: Option<String>,
    /// The link is meant for saving, with this name if there is one.
    pub save: Option<String>,
    pub picture: Option<String>,
    /// The beginning of the text that is selected on the page.
    pub selected: Private,
    pub field: Option<Field>,
}

impl Default for Target {
    fn default() -> Self {
        Self {
            link: None,
            save: None,
            picture: None,
            selected: Private(String::new()),
            field: None,
        }
    }
}

pub(crate) fn put(out: &mut Writer, text: Option<&str>, max: usize) {
    out.u8(text.is_some().into());
    if let Some(text) = text {
        out.text(&text[..text.floor_char_boundary(max)]);
    }
}

pub(crate) fn take(from: &mut Reader, max: usize) -> Result<Option<String>> {
    from.bool()?.then(|| from.text(max)).transpose()
}

impl Target {
    pub(crate) fn write(&self, out: &mut Writer) {
        // Half an address leads somewhere else.
        let short = |url: &Option<String>| url.clone().filter(|url| url.len() <= MAX_URL);
        put(out, short(&self.link).as_deref(), MAX_URL);
        put(out, self.save.as_deref(), MAX_SAVE);
        put(out, short(&self.picture).as_deref(), MAX_URL);
        put(out, Some(&self.selected.0), MAX_SELECTED);
        out.u8(self.field.is_some().into());
        if let Some(field) = self.field {
            for flag in [field.editable, field.filled, field.selected, field.secret] {
                out.u8(flag.into());
            }
        }
    }

    pub(crate) fn read(from: &mut Reader) -> Result<Self> {
        Ok(Self {
            link: take(from, MAX_URL)?,
            save: take(from, MAX_SAVE)?,
            picture: take(from, MAX_URL)?,
            selected: Private(take(from, MAX_SELECTED)?.unwrap_or_default()),
            field: if from.bool()? {
                Some(Field {
                    editable: from.bool()?,
                    filled: from.bool()?,
                    selected: from.bool()?,
                    secret: from.bool()?,
                })
            } else {
                None
            },
        })
    }
}
