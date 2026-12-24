//! Order of text that mixes scripts written from left to right and from right to left.

use unicode_bidi::{BidiInfo, Level};

/// Whether a text has letters that are written from right to left, or marks that change the
/// direction. Most pages have none and need no further work.
pub fn has_rtl(text: &str) -> bool {
    text.contains(|char| {
        matches!(char, '\u{590}'..='\u{8ff}' | '\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}'
            | '\u{10800}'..='\u{10fff}' | '\u{1e800}'..='\u{1efff}')
    })
}

/// The level of every byte in a paragraph. Even levels go from left to right, odd ones from
/// right to left. Without a direction, the first letter decides.
pub fn levels(text: &str, rtl: Option<bool>) -> Vec<u8> {
    let base = rtl.map(|rtl| if rtl { Level::rtl() } else { Level::ltr() });
    let info = BidiInfo::new(text, base);
    info.levels.iter().map(|level| level.number()).collect()
}

/// Sorts neighbours on one line from left to right.
pub fn reorder<T>(items: &mut [T], level: impl Fn(&T) -> u8) {
    let highest = items.iter().map(&level).max().unwrap_or(0);
    let odd = |item: &T| Some(level(item)).filter(|level| level % 2 == 1);
    let Some(lowest) = items.iter().filter_map(odd).min() else {
        return;
    };
    for wanted in (lowest..=highest).rev() {
        for run in items.chunk_by_mut(|a, b| (level(a) >= wanted) == (level(b) >= wanted)) {
            if level(&run[0]) >= wanted {
                run.reverse();
            }
        }
    }
}

/// Parts of a text with the same direction, from left to right, for text without a page.
pub fn runs(text: &str) -> Vec<(&str, bool)> {
    if !has_rtl(text) {
        return vec![(text, false)];
    }
    let levels = levels(text, None);
    let mut runs = Vec::new();
    let mut start = 0;
    for part in levels.chunk_by(|a, b| a == b) {
        let end = start + part.len();
        runs.push((&text[start..end], part[0]));
        start = end;
    }
    reorder(&mut runs, |run| run.1);
    runs.into_iter()
        .map(|(text, level)| (text, level % 2 == 1))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_mixed_text() {
        assert_eq!(runs("abc"), [("abc", false)]);
        assert_eq!(
            runs("abc אבג 12"),
            [("abc ", false), ("12", false), ("אבג ", true)]
        );
        assert_eq!(
            runs("שלום world!"),
            [("!", true), ("world", false), ("שלום ", true)]
        );
        assert_eq!(levels("a!", Some(true)), [2, 1]);
        let mut items = [1, 2, 2, 1];
        reorder(&mut items, |level| *level);
        assert_eq!(items, [1, 2, 2, 1]);
        let mut items = [(0, 'a'), (1, 'b'), (2, 'c'), (2, 'd'), (1, 'e'), (0, 'f')];
        reorder(&mut items, |item| item.0);
        let order: String = items.iter().map(|item| item.1).collect();
        assert_eq!(order, "aecdbf");
        assert!(!has_rtl("Türkçe 漢字 ไทย") && has_rtl("a\u{202e}b") && has_rtl("ع"));
    }
}
