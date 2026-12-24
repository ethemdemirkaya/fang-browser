//! Places where a word may continue on the next line.

use fang_css::WordBreak;
use icu_segmenter::options::{LineBreakOptions, LineBreakStrictness, LineBreakWordOption};
use icu_segmenter::{LineSegmenter, iterators::LineBreakIterator, scaffold::Utf8};

/// The parts of a word between which the line may be broken. Invisible hyphens belong to
/// the part before them.
pub fn parts(word: &str, how: WordBreak) -> impl Iterator<Item = &str> {
    let complex =
        how == WordBreak::BreakAll || word.contains(|char| char >= '\u{250}' && !is_plain(char));
    let mut breaks = if complex {
        Breaks::Unicode(Box::new(segmenter(how).segment_str(word)))
    } else {
        Breaks::Simple(word)
    };
    let mut start = 0;
    std::iter::from_fn(move || {
        let end = breaks.after(start).filter(|_| start < word.len())?;
        let part = &word[start..end];
        start = end;
        Some(part)
    })
}

enum Breaks<'a> {
    /// Latin text, by far the most common one.
    Simple(&'a str),
    /// By the rules of Unicode, with dictionaries for languages like Thai.
    Unicode(Box<LineBreakIterator<'static, 'a, Utf8>>),
}

impl Breaks<'_> {
    fn after(&mut self, start: usize) -> Option<usize> {
        match self {
            Self::Simple(word) => Some(start + first_part(&word[start..])),
            // The first break is at the beginning of the text.
            Self::Unicode(breaks) => breaks.find(|at| *at > start),
        }
    }
}

fn segmenter(how: WordBreak) -> icu_segmenter::LineSegmenterBorrowed<'static> {
    let mut options = LineBreakOptions::default();
    options.strictness = Some(LineBreakStrictness::Normal);
    options.word_option = Some(match how {
        WordBreak::Normal => LineBreakWordOption::Normal,
        WordBreak::BreakAll => LineBreakWordOption::BreakAll,
        WordBreak::KeepAll => LineBreakWordOption::KeepAll,
    });
    LineSegmenter::new_dictionary(options)
}

/// Greek, Cyrillic, Hebrew and Arabic letters, and common punctuation.
fn is_plain(char: char) -> bool {
    matches!(char, '\u{370}'..='\u{77f}' | '\u{1e00}'..='\u{1fff}' | '\u{200b}'
        | '\u{2010}'..='\u{2027}' | '\u{2030}'..='\u{205e}' | '\u{20a0}'..='\u{20bf}')
}

/// Length of the first part of a word in a script that has spaces between words.
fn first_part(word: &str) -> usize {
    let mut before = None;
    let mut last = None::<char>;
    for (at, char) in word.char_indices() {
        if let Some(last) = last {
            let hidden = matches!(last, '\u{ad}' | '\u{200b}');
            let hyphen = matches!(last, '-' | '‐' | '–' | '—');
            if hidden || hyphen && char.is_alphabetic() && before.is_some() {
                return at;
            }
        }
        before = last;
        last = Some(char);
    }
    word.len()
}

/// Whether the line may be broken between two neighbouring letters of different elements.
/// Only scripts without spaces need this.
pub fn breaks_between(before: char, after: char, how: WordBreak) -> bool {
    if before.max(after) < '\u{e00}' {
        return false;
    }
    let mut both = String::from(before);
    both.push(after);
    parts(&both, how).count() > 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(word: &str, how: WordBreak) -> Vec<&str> {
        parts(word, how).collect()
    }

    #[test]
    fn breaks_words_like_browsers() {
        let normal = |word| split(word, WordBreak::Normal);
        assert_eq!(normal("word"), ["word"]);
        assert_eq!(normal("İstanbul'un"), ["İstanbul'un"]);
        assert_eq!(normal("well-known"), ["well-", "known"]);
        assert_eq!(normal("-x"), ["-x"]);
        assert_eq!(normal("10-20"), ["10-20"]);
        assert_eq!(normal("a\u{ad}b\u{200b}c"), ["a\u{ad}", "b\u{200b}", "c"]);
        assert_eq!(normal("a\u{a0}b"), ["a\u{a0}b"]);
        assert_eq!(normal("漢字、仮名。"), ["漢", "字、", "仮", "名。"]);
        assert_eq!(normal("「東京」へ"), ["「東", "京」", "へ"]);
        assert_eq!(normal("ภาษาไทย"), ["ภาษา", "ไทย"]);
        assert_eq!(normal("العربية"), ["العربية"]);
        assert_eq!(normal("👩‍👩‍👧👍🏽"), ["👩‍👩‍👧", "👍🏽"]);
        assert!(normal("").is_empty());
        assert_eq!(split("ab1", WordBreak::BreakAll), ["a", "b", "1"]);
        assert_eq!(
            split("한국어 漢字", WordBreak::KeepAll).concat(),
            "한국어 漢字"
        );
        assert_eq!(split("漢字", WordBreak::KeepAll), ["漢字"]);
    }

    #[test]
    fn breaks_between_elements() {
        let between = |a, b| breaks_between(a, b, WordBreak::Normal);
        assert!(between('漢', '字') && between('a', '字'));
        assert!(!between('a', 'b') && !between('字', '。'));
    }

    #[test]
    fn survives_long_hostile_words() {
        for part in [
            "ก", "\u{e31}", "漢", "\u{200d}", "a\u{ad}", "\u{202e}", "-", "\u{301}",
        ] {
            let word = part.repeat(20_000);
            assert_eq!(split(&word, WordBreak::Normal).concat(), word);
        }
    }
}
