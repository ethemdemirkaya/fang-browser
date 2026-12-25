use std::borrow::Cow;

const DOT: char = '•';

/// A single line of editable text. Positions are byte offsets on character borders.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TextField {
    text: String,
    cursor: usize,
    /// The other end of the selection; equal to `cursor` when nothing is selected.
    anchor: usize,
    /// It is a password: only dots are visible, and nothing can be copied.
    secret: bool,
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
    pub fn secret() -> Self {
        Self {
            secret: true,
            ..Self::default()
        }
    }

    /// What is drawn.
    pub(crate) fn shown(&self) -> Cow<'_, Self> {
        if !self.secret {
            return Cow::Borrowed(self);
        }
        let dots = |end: usize| self.text[..end].chars().count() * DOT.len_utf8();
        Cow::Owned(Self {
            text: self.text.chars().map(|_| DOT).collect(),
            cursor: dots(self.cursor),
            anchor: dots(self.anchor),
            secret: false,
        })
    }

    /// The place in the text for one in [`TextField::shown`].
    pub(crate) fn behind(&self, at: usize) -> usize {
        if !self.secret {
            return at;
        }
        let mut places = self.text.char_indices().map(|(at, _)| at);
        places.nth(at / DOT.len_utf8()).unwrap_or(self.text.len())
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

    /// Empty for a password.
    pub fn selected(&self) -> &str {
        if self.secret {
            return "";
        }
        &self.text[self.selection()]
    }

    /// Replaces the selection. Line breaks and other control characters are left out.
    pub fn insert(&mut self, text: &str) {
        let range = self.selection();
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        self.cursor = range.start + clean.len();
        self.anchor = self.cursor;
        self.text.replace_range(range, &clean);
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
    fn keeps_a_password_to_itself() {
        let mut field = TextField::secret();
        field.insert("aış1");
        field.go(Move::Left, false);
        let shown = field.shown();
        assert_eq!((shown.text(), shown.cursor()), ("••••", 9));
        assert_eq!(field.behind(3), 1);
        assert_eq!(field.behind(6), 3);
        assert_eq!(field.behind(12), field.text().len());
        field.select_all();
        assert_eq!((field.selected(), field.text()), ("", "aış1"));
    }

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
    fn arrow_leaves_the_selection() {
        let mut field = TextField::default();
        field.set("abc");
        field.select_all();
        field.go(Move::Left, false);
        assert_eq!((field.cursor(), field.selection()), (0, 0..0));
    }
}
