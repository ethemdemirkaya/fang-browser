//! Finds and marks text in a laid out page.

use fang_css::Color;
use fang_layout::{Item, Page, Rect};
use fang_paint::Canvas;
use fang_store::fold;
use fang_text::Fonts;

const FOUND: Color = Color::rgb(0xffeb3b);
const CURRENT: Color = Color::rgb(0xff9632);

/// A place in the page: an item, and a byte offset in its text.
type Place = (usize, usize);

/// From the first character to behind the last one. A match can go over several items, because
/// lines and links are items of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    start: Place,
    end: Place,
}

/// The form in which text is compared. Works on single characters, so that offsets in the
/// result can be traced back.
fn normal(text: &str, match_case: bool) -> String {
    let text = if match_case {
        text.to_owned()
    } else {
        fold(text)
    };
    text.replace('\u{a0}', " ")
}

fn texts(page: &Page) -> impl Iterator<Item = (usize, f32, f32, &str, fang_text::Font)> {
    let items = page.items.iter().enumerate();
    items.filter_map(|(index, item)| match item {
        Item::Text {
            x,
            baseline,
            text,
            font,
            ..
        } => Some((index, *x, *baseline, &**text, *font)),
        _ => None,
    })
}

/// All matches from top to bottom of the document. Without `match_case`, accents do not matter
/// either: "sis" finds "Şiş".
pub fn search(page: &Page, fonts: &Fonts, wanted: &str, match_case: bool) -> Vec<Match> {
    let wanted = normal(wanted, match_case);
    if wanted.trim().is_empty() {
        return Vec::new();
    }
    // The text of the page, and where each item starts and ends in it.
    let mut all = String::new();
    let mut items: Vec<(usize, usize, usize)> = Vec::new();
    let mut last: Option<(f32, f32, &str, fang_text::Font)> = None;
    for (index, x, baseline, text, font) in texts(page) {
        let joined = last.is_some_and(|(last_x, last_baseline, last_text, last_font)| {
            (baseline - last_baseline).abs() < font.size / 2.0 && {
                // In text from right to left, the next item is on the left.
                let right = x - last_x - fonts.width(last_font, last_text);
                let left = last_x - x - fonts.width(font, text);
                right.abs().min(left.abs()) < font.size * 0.1
            }
        });
        if !joined && !all.ends_with(' ') && !text.starts_with(' ') {
            all.push(' ');
        }
        let start = all.len();
        all.push_str(&normal(text, match_case));
        items.push((start, all.len(), index));
        last = Some((x, baseline, text, font));
    }
    let locate = |at: usize| items.partition_point(|(start, ..)| *start <= at).max(1) - 1;
    let text_of = |index: usize| match &page.items[index] {
        Item::Text { text, .. } => &**text,
        _ => "",
    };
    let found = all.match_indices(&wanted).filter_map(|(from, part)| {
        // A match may begin or end with the space between two items.
        let mut first = locate(from);
        if from >= items[first].1 {
            first += 1;
        }
        let last = locate(from + part.len() - 1);
        let (first, last) = (items.get(first)?, items[last]);
        let start = offset(
            text_of(first.2),
            from.saturating_sub(first.0),
            match_case,
            false,
        );
        let end = offset(
            text_of(last.2),
            (from + part.len()).min(last.1) - last.0,
            match_case,
            true,
        );
        let found = Match {
            start: (first.2, start),
            end: (last.2, end),
        };
        (found.start < found.end).then_some(found)
    });
    found.collect()
}

/// Where the first `length` bytes of the compared form end in the text itself. A character that
/// is only partly inside counts for `after`.
fn offset(text: &str, length: usize, match_case: bool, after: bool) -> usize {
    let mut used = 0;
    let mut buffer = [0; 4];
    for (at, char) in text.char_indices() {
        if used >= length {
            return at;
        }
        used += normal(char.encode_utf8(&mut buffer), match_case).len();
        if used > length && !after {
            return at;
        }
    }
    text.len()
}

/// The pieces of a match: the visible area, the text, and the item it is from.
fn pieces<'a>(
    page: &'a Page,
    fonts: &'a Fonts,
    found: Match,
) -> impl Iterator<Item = (Rect, &'a str, &'a Item)> {
    let items = page.items.iter().enumerate();
    items
        .take(found.end.0 + 1)
        .skip(found.start.0)
        .filter_map(move |(index, item)| {
            let Item::Text {
                x,
                baseline,
                text,
                font,
                ..
            } = item
            else {
                return None;
            };
            let from = if index == found.start.0 {
                found.start.1
            } else {
                0
            };
            let to = if index == found.end.0 {
                found.end.1
            } else {
                text.len()
            };
            let piece = text.get(from..to)?;
            let metrics = fonts.metrics(*font);
            let place = fonts.place(*font, text, from..to);
            let area = Rect {
                x: x + place.start,
                y: baseline - metrics.ascent,
                width: place.end - place.start,
                height: metrics.ascent + metrics.descent,
            };
            Some((area.intersect(&page.clip_of(index)), piece, item))
        })
}

/// Where a match starts.
pub fn place(page: &Page, fonts: &Fonts, found: Match) -> Option<Rect> {
    pieces(page, fonts, found).next().map(|(area, ..)| area)
}

/// Paints the matches: a coloured area with the same text on it again. `current` is the
/// position of the one that is painted differently.
pub fn draw(
    page: &Page,
    fonts: &Fonts,
    (matches, current): (&[Match], usize),
    scroll: f32,
    zoom: f32,
    canvas: &mut Canvas,
) {
    let view = canvas.height as f32;
    let first = fang_paint::first_row(scroll, zoom);
    for (index, found) in matches.iter().enumerate() {
        for (area, _, item) in pieces(page, fonts, *found) {
            let y = area.y * zoom - first;
            let Item::Text {
                x,
                baseline,
                text,
                font,
                ..
            } = item
            else {
                continue;
            };
            if y > view || y + area.height * zoom < 0.0 || area.height <= 0.0 {
                continue;
            }
            let area = Rect {
                x: area.x * zoom,
                y,
                width: area.width * zoom,
                height: area.height * zoom,
            };
            let color = if index == current { CURRENT } else { FOUND };
            canvas.fill(area, color);
            // Letters can be joined to those outside the match, so the whole text is drawn.
            let place = (x * zoom, baseline * zoom - first);
            canvas.part_of_text(fonts, place, text, font.scaled(zoom), Color::BLACK, area);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fang_css::Viewport;

    fn page(html: &str, fonts: &Fonts) -> Page {
        let doc = fang_html::parse(html);
        let viewport = Viewport {
            width: 300.0,
            height: 300.0,
        };
        let styles = fang_css::compute(&doc, &[], viewport);
        fang_layout::layout(&doc, &styles, fonts, viewport)
    }

    fn find(html: &str, wanted: &str, match_case: bool) -> Vec<String> {
        let fonts = Fonts::new();
        let page = page(html, &fonts);
        let found = search(&page, &fonts, wanted, match_case);
        found
            .into_iter()
            .map(|found| {
                let pieces: Vec<_> = pieces(&page, &fonts, found)
                    .map(|(area, piece, _)| {
                        assert!(area.width > 0.0 && area.height > 0.0);
                        piece
                    })
                    .collect();
                pieces.join("|")
            })
            .collect()
    }

    #[test]
    fn finds_turkish_text() {
        let html = "<p>Şiş ISPARTA ısparta İsparta isparta &lt;b&gt;";
        assert_eq!(find(html, "sis", false), ["Şiş"]);
        assert_eq!(find(html, "ısparta", false).len(), 4);
        assert_eq!(find(html, "ısparta", true), ["ısparta"]);
        assert_eq!(find(html, "<b>", true), ["<b>"]);
        assert_eq!(find("Straße", "strasse", false), ["Straße"]);
        assert_eq!(find("Straße", "stras", false), ["Straß"]);
    }

    #[test]
    fn finds_text_across_links_and_lines() {
        let html = "<p>one <a href=x>two</a>three <b>four</b><p>five";
        assert_eq!(find(html, "two", true), ["two"]);
        assert_eq!(find(html, "twothree f", true), ["two|three |f"]);
        assert_eq!(find(html, "four five", true), ["four|five"]);
        assert_eq!(find(html, "e t", true), ["e |t"]);
        let long = "word ".repeat(100);
        assert_eq!(find(&long, "word word", false).len(), 50);
    }

    #[test]
    fn finds_nothing_without_a_word() {
        for wanted in ["", " ", "x", "\u{a0}"] {
            assert!(find("<p>a b<p>c", wanted, false).is_empty());
        }
        assert!(find("", "a", false).is_empty());
        assert_eq!(find("a&nbsp;b", "a b", true), ["a\u{a0}b"]);
        assert_eq!(find("aaaa", "aa", true).len(), 2);
    }

    #[test]
    fn measures_the_place() {
        let fonts = Fonts::new();
        let page = page("<p>aaa bbb", &fonts);
        let found = search(&page, &fonts, "bbb", true);
        let (area, _, item) = pieces(&page, &fonts, found[0]).next().unwrap();
        let Item::Text { x, font, .. } = item else {
            panic!("not text");
        };
        assert!((area.x - x - fonts.width(*font, "aaa ")).abs() < 0.01);
    }

    #[test]
    fn finds_text_from_right_to_left() {
        let html = "<p dir=rtl>אחת <a href=x>שתיים</a>שלוש abc <b>ארבע";
        assert_eq!(find(html, "שתייםשלוש", true), ["שתיים|שלוש"]);
        assert_eq!(find(html, "שלוש abc ארבע", true).len(), 1);
        let fonts = Fonts::new();
        let page = page("<p dir=rtl>אחת שתיים", &fonts);
        let place = |wanted| {
            let found = search(&page, &fonts, wanted, true);
            pieces(&page, &fonts, found[0]).next().unwrap().0
        };
        let (first, second) = (place("אחת"), place("שתיים"));
        assert!(second.x + second.width < first.x);
        assert!(first.x + first.width <= 300.0);
    }
}
