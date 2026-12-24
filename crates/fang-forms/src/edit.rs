//! Text that is being edited.

use std::ops::Range;

/// Limits what can be undone, because every step is a copy of the text.
const MAX_UNDO: usize = 100;
const MAX_UNDO_BYTES: usize = 256 << 10;

/// Where the cursor can go without knowing how the lines look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Left,
    Right,
    WordLeft,
    WordRight,
    Start,
    End,
}

/// What the last change was. Letters that are typed one after the other are undone together.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    None,
    Typed,
    Deleted,
    Other,
}

/// Editable text. Positions are byte offsets on character borders. It has no `Debug`, because
/// it can hold a password.
#[derive(Clone)]
pub struct Editor {
    text: String,
    cursor: usize,
    /// The other end of the selection; equal to `cursor` when nothing is selected.
    anchor: usize,
    lines: bool,
    /// `maxlength`, in UTF-16 units like in scripts.
    max: Option<usize>,
    undo: Vec<(Box<str>, usize)>,
    redo: Vec<(Box<str>, usize)>,
    last: Change,
}

/// Leaves out what a field cannot hold.
pub(crate) fn clean(text: &str, lines: bool) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let keep = |c: &char| match c {
        '\n' | '\t' => lines,
        c => !c.is_control(),
    };
    text.chars().filter(keep).collect()
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

impl Editor {
    /// `lines`: the text can have several lines.
    pub fn new(text: &str, lines: bool, max: Option<usize>) -> Self {
        let text = clean(text, lines);
        Self {
            cursor: text.len(),
            anchor: text.len(),
            text,
            lines,
            max,
            undo: Vec::new(),
            redo: Vec::new(),
            last: Change::None,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn selection(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    pub fn selected(&self) -> &str {
        &self.text[self.selection()]
    }

    pub fn select_all(&mut self) {
        self.last = Change::None;
        (self.anchor, self.cursor) = (0, self.text.len());
    }

    /// Selects the word at this place.
    pub fn select_word(&mut self, at: usize) {
        self.place(at, false);
        let (before, after) = self.text.split_at(self.cursor);
        let word = |c: char| c.is_alphanumeric() || c == '_';
        // Next to a word, a click between two signs selects the sign.
        let start = before.trim_end_matches(word).len();
        let mut end = self.text.len() - after.trim_start_matches(word).len();
        if start == end {
            end += self.text[end..].chars().next().map_or(0, char::len_utf8);
        }
        (self.anchor, self.cursor) = (start, end);
    }

    fn remember(&mut self, change: Change) {
        self.redo.clear();
        let joined = change != Change::Other && change == self.last;
        self.last = change;
        if joined {
            return;
        }
        self.undo.push((self.text.as_str().into(), self.cursor));
        let mut size: usize = self.undo.iter().map(|(text, _)| text.len()).sum();
        while self.undo.len() > MAX_UNDO || size > MAX_UNDO_BYTES {
            size -= self.undo.remove(0).0.len();
        }
    }

    /// Replaces the selection, as far as there is room.
    pub fn insert(&mut self, text: &str) {
        let range = self.selection();
        let mut new = clean(text, self.lines);
        if let Some(max) = self.max {
            let used = units(&self.text) - units(&self.text[range.clone()]);
            let mut room = max.saturating_sub(used);
            let end = new.char_indices().find(|(_, char)| {
                let fits = char.len_utf16() <= room;
                room = room.saturating_sub(char.len_utf16());
                !fits
            });
            if let Some((end, _)) = end {
                new.truncate(end);
            }
        }
        if new.is_empty() && range.is_empty() {
            return;
        }
        let single = range.is_empty() && new.chars().count() == 1;
        // Every word can be undone on its own.
        let typed = single && !new.contains(char::is_whitespace);
        self.remember(if typed { Change::Typed } else { Change::Other });
        self.cursor = range.start + new.len();
        self.anchor = self.cursor;
        self.text.replace_range(range, &new);
    }

    /// Deletes the selection, or else everything up to `to`.
    pub fn delete(&mut self, to: Step) {
        let mut range = self.selection();
        let single = range.is_empty();
        if single {
            let to = self.target(to);
            range = to.min(self.cursor)..to.max(self.cursor);
        }
        if range.is_empty() {
            return;
        }
        self.remember(if single {
            Change::Deleted
        } else {
            Change::Other
        });
        self.text.replace_range(range.clone(), "");
        (self.cursor, self.anchor) = (range.start, range.start);
    }

    /// Goes back to before the last change, or forward again.
    pub fn undo(&mut self, back: bool) {
        self.last = Change::None;
        let (from, to) = if back {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        if let Some((text, cursor)) = from.pop() {
            to.push((self.text.as_str().into(), self.cursor));
            self.text = text.into();
            (self.cursor, self.anchor) = (cursor, cursor);
        }
    }

    pub fn go(&mut self, to: Step, extend: bool) {
        let selection = self.selection();
        let at = match to {
            Step::Left if !extend && !selection.is_empty() => selection.start,
            Step::Right if !extend && !selection.is_empty() => selection.end,
            _ => self.target(to),
        };
        self.place(at, extend);
    }

    pub fn place(&mut self, at: usize, extend: bool) {
        self.last = Change::None;
        self.cursor = self.text.floor_char_boundary(at);
        if !extend {
            self.anchor = self.cursor;
        }
    }

    fn target(&self, to: Step) -> usize {
        let (before, after) = self.text.split_at(self.cursor);
        let word = |c: char| c.is_alphanumeric();
        match to {
            Step::Start => 0,
            Step::End => self.text.len(),
            Step::Left => before.char_indices().next_back().map_or(0, |(at, _)| at),
            Step::Right => self.cursor + after.chars().next().map_or(0, char::len_utf8),
            Step::WordLeft => before
                .trim_end_matches(|c| !word(c))
                .trim_end_matches(word)
                .len(),
            Step::WordRight => {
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
    fn keeps_or_drops_lines() {
        let mut area = Editor::new("a\r\nb\rc\0", true, None);
        assert_eq!(area.text(), "a\nb\nc");
        area.insert("\tx\n");
        assert_eq!(area.text(), "a\nb\nc\tx\n");
        let mut line = Editor::new("a\nb", false, None);
        line.insert("c\r\nd");
        assert_eq!(line.text(), "abcd");
    }

    #[test]
    fn respects_the_maximum() {
        let mut field = Editor::new("", false, Some(4));
        field.insert("ışık!");
        assert_eq!(field.text(), "ışık");
        field.place(1, false);
        field.go(Step::End, true);
        field.insert("😀b");
        // An emoji counts as two.
        assert_eq!(field.text(), "😀b");
        field.insert("cd");
        assert_eq!(field.text(), "😀bc");
        // Too long from the start: nothing more fits, but it is not cut.
        let mut full = Editor::new("abcdef", false, Some(2));
        full.insert("x");
        assert_eq!(full.text(), "abcdef");
    }

    #[test]
    fn undoes_words() {
        let mut field = Editor::new("", false, None);
        "ab cd".chars().for_each(|c| field.insert(&c.to_string()));
        field.delete(Step::WordLeft);
        assert_eq!(field.text(), "ab ");
        let mut seen = Vec::new();
        for _ in 0..4 {
            field.undo(true);
            seen.push(field.text().to_owned());
        }
        assert_eq!(seen, ["ab cd", "ab ", "ab", ""]);
        field.undo(false);
        field.undo(false);
        assert_eq!(field.text(), "ab ");
        field.insert("x");
        field.undo(false);
        assert_eq!(field.text(), "ab x");
    }

    #[test]
    fn limits_the_memory_for_undo() {
        let mut area = Editor::new("", true, None);
        for _ in 0..50 {
            area.insert(&"x".repeat(20_000));
        }
        let size: usize = area.undo.iter().map(|(text, _)| text.len()).sum();
        assert!(size <= MAX_UNDO_BYTES);
    }

    #[test]
    fn selects_words() {
        let word = |at| {
            let mut field = Editor::new("bir, iki_üç", false, None);
            field.select_word(at);
            field.selected().to_owned()
        };
        assert_eq!(
            (word(1), word(3), word(8)),
            ("bir".into(), "bir".into(), "iki_üç".into())
        );
        assert_eq!((word(4), word(99)), (" ".into(), "iki_üç".into()));
    }
}
