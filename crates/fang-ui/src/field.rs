use std::fmt;
use zeroize::Zeroize;

/// What a hidden letter looks like.
const DOT: &str = "•";
/// Text that grows beyond the memory that was reserved would leave a copy behind.
const ROOM: usize = 1 << 10;

/// A single line of editable text. Positions are byte offsets on character borders.
#[derive(Default, Clone, PartialEq, Eq)]
pub struct TextField {
    text: String,
    cursor: usize,
    /// The other end of the selection; equal to `cursor` when nothing is selected.
    anchor: usize,
    /// This is a password.
    secret: bool,
    /// It is drawn as dots.
    hidden: bool,
}

impl fmt::Debug for TextField {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let text = if self.secret { DOT } else { &self.text };
        f.debug_tuple("TextField").field(&text).finish()
    }
}

impl Drop for TextField {
    fn drop(&mut self) {
        if self.secret {
            self.text.zeroize();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Left,
    Right,
    WordLeft,
    WordRight,
    Start,
    End,
}

impl TextField {
    /// A field for a password. It shows dots until [`Self::hide`] says something else, and is
    /// overwritten when it is dropped.
    pub fn secret(text: &str) -> Self {
        let mut field = Self {
            text: String::with_capacity(ROOM.max(text.len())),
            secret: true,
            hidden: true,
            ..Self::default()
        };
        field.insert(text);
        field
    }

    pub fn is_secret(&self) -> bool {
        self.secret
    }

    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    pub fn hide(&mut self, hidden: bool) {
        self.hidden = hidden;
    }

    /// The same field with a dot for every letter, if that is all that may be seen.
    pub(crate) fn dots(&self) -> Option<Self> {
        let at = |end: usize| self.text[..end].chars().count() * DOT.len();
        self.hidden.then(|| Self {
            text: DOT.repeat(self.text.chars().count()),
            cursor: at(self.cursor),
            anchor: at(self.anchor),
            ..Self::default()
        })
    }

    /// The position in the text for one in [`Self::dots`].
    pub(crate) fn behind_dots(&self, at: usize) -> usize {
        let mut letters = self.text.char_indices();
        let letter = letters.nth(at / DOT.len());
        letter.map_or(self.text.len(), |(at, _)| at)
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn set(&mut self, text: &str) {
        self.text = text.chars().filter(|c| !c.is_control()).collect();
        self.cursor = self.text.len();
        self.anchor = self.cursor;
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.text.len();
    }

    pub fn selection(&self) -> std::ops::Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    pub fn selected(&self) -> &str {
        &self.text[self.selection()]
    }

    /// Replaces the selection. Line breaks and other control characters are left out.
    pub fn insert(&mut self, text: &str) {
        let range = self.selection();
        let mut clean = String::with_capacity(text.len());
        clean.extend(text.chars().filter(|c| !c.is_control()));
        self.cursor = range.start + clean.len();
        self.anchor = self.cursor;
        self.text.replace_range(range, &clean);
        if self.secret {
            clean.zeroize();
        }
    }

    /// Deletes the selection, or else everything up to `to`.
    pub fn delete(&mut self, to: Move) {
        if self.selection().is_empty() {
            self.cursor = self.target(to);
        }
        self.insert("");
    }

    pub fn go(&mut self, to: Move, extend: bool) {
        let selection = self.selection();
        self.cursor = match to {
            Move::Left if !extend && !selection.is_empty() => selection.start,
            Move::Right if !extend && !selection.is_empty() => selection.end,
            _ => self.target(to),
        };
        if !extend {
            self.anchor = self.cursor;
        }
    }

    pub fn place(&mut self, at: usize, extend: bool) {
        let mut at = at.min(self.text.len());
        while !self.text.is_char_boundary(at) {
            at -= 1;
        }
        self.cursor = at;
        if !extend {
            self.anchor = at;
        }
    }

    fn target(&self, to: Move) -> usize {
        let (before, after) = self.text.split_at(self.cursor);
        let word = |c: char| c.is_alphanumeric();
        match to {
            Move::Start => 0,
            Move::End => self.text.len(),
            Move::Left => before.char_indices().next_back().map_or(0, |(at, _)| at),
            Move::Right => self.cursor + after.chars().next().map_or(0, char::len_utf8),
            // Words of a password are nobody's business.
            Move::WordLeft if self.secret => 0,
            Move::WordRight if self.secret => self.text.len(),
            Move::WordLeft => before
                .trim_end_matches(|c| !word(c))
                .trim_end_matches(word)
                .len(),
            Move::WordRight => {
                let rest = after
                    .trim_start_matches(word)
                    .trim_start_matches(|c| !word(c));
                self.text.len() - rest.len()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_turkish_text() {
        let mut field = TextField::default();
        field.insert("ışık\n");
        field.go(Move::Left, false);
        field.delete(Move::Left);
        assert_eq!((field.text(), field.cursor()), ("ışk", 4));
        field.go(Move::Start, true);
        assert_eq!(field.selected(), "ış");
        field.insert("ğ");
        assert_eq!((field.text(), field.cursor()), ("ğk", 2));
        field.place(1, false);
        assert_eq!(field.cursor(), 0);
        field.delete(Move::Right);
        assert_eq!(field.text(), "k");
    }

    #[test]
    fn moves_by_word() {
        let mut field = TextField::default();
        field.set("https://a.test/şu yol");
        field.go(Move::WordLeft, false);
        assert_eq!(&field.text()[field.cursor()..], "yol");
        field.delete(Move::WordLeft);
        assert_eq!(field.text(), "https://a.test/yol");
        field.go(Move::Start, false);
        field.go(Move::WordRight, false);
        assert_eq!(&field.text()[field.cursor()..], "a.test/yol");
        for to in [Move::Left, Move::WordLeft, Move::Start] {
            let mut empty = TextField::default();
            empty.delete(to);
            empty.go(to, true);
        }
    }

    #[test]
    fn a_password_is_only_dots() {
        let mut field = TextField::secret("gizli şifre");
        assert!(!format!("{field:?}").contains("gizli"));
        assert_eq!(field.dots().unwrap().text(), DOT.repeat(11));
        field.place(9, false);
        let dots = field.dots().unwrap();
        assert_eq!(field.behind_dots(dots.cursor()), 9);
        assert_eq!(field.behind_dots(dots.text().len()), field.text().len());
        field.go(Move::WordLeft, true);
        assert_eq!(field.selection(), 0..9);
        field.hide(false);
        assert_eq!(field.dots(), None);
    }

    #[test]
    fn arrow_leaves_the_selection() {
        let mut field = TextField::default();
        field.set("abc");
        field.select_all();
        field.go(Move::Left, false);
        assert_eq!((field.cursor(), field.selection()), (0, 0..0));
    }
}
