//! Selecting the text of a laid out page with the mouse.
//!
//! A position is the number of visible characters before it, without spaces. So it stays at the
//! same letter when the lines are broken in other places, or when pictures and more of the
//! page arrive below.

use fang_css::Color;
use fang_layout::{End, Item, Page, Rect};
use fang_paint::Canvas;
use fang_text::{Font, Fonts};
use std::ops::Range;

/// Lies above the text, so letters of any color stay readable.
const SELECTED: Color = Color {
    a: 90,
    ..Color::rgb(0x2080ff)
};
/// Text that is so far away was not meant, in CSS pixels.
const NEAR: f32 = 400.0;

/// The selected part of a page.
#[derive(Clone, Copy, Debug, Default)]
pub struct Selection {
    /// Where it began, and where the mouse was last.
    anchor: usize,
    cursor: usize,
    /// The place of the mouse in the window while its button is down.
    pub mouse: Option<(f32, f32)>,
}

impl Selection {
    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.cursor
    }

    pub fn set(&mut self, range: Range<usize>) {
        (self.anchor, self.cursor) = (range.start, range.end);
    }

    /// Moves the end that follows the mouse. Returns whether that changed something.
    pub fn extend(&mut self, to: usize) -> bool {
        std::mem::replace(&mut self.cursor, to) != to
    }
}

fn visible(char: char) -> bool {
    !char.is_whitespace()
}

struct Line<'a> {
    page: &'a Page,
    item: usize,
    x: f32,
    baseline: f32,
    text: &'a str,
    font: Font,
    end: End,
}

fn lines(page: &Page) -> impl Iterator<Item = Line<'_>> {
    let items = page.items.iter().enumerate();
    items.filter_map(move |(at, item)| match item {
        Item::Text {
            x,
            baseline,
            text,
            font,
            end,
            ..
        } => Some(Line {
            page,
            item: at,
            x: *x,
            baseline: *baseline,
            text,
            font: *font,
            end: *end,
        }),
        _ => None,
    })
}

impl Line<'_> {
    fn count(&self) -> usize {
        self.text.chars().filter(|char| visible(*char)).count()
    }

    /// Where the text can be seen. In a box that scrolls it can be hidden.
    fn area(&self, fonts: &Fonts) -> Rect {
        self.seen(fonts, self.x, fonts.width(self.font, self.text))
    }

    fn seen(&self, fonts: &Fonts, x: f32, width: f32) -> Rect {
        let metrics = fonts.metrics(self.font);
        let area = Rect {
            x,
            y: self.baseline - metrics.ascent,
            width,
            height: metrics.ascent + metrics.descent,
        };
        area.intersect(&self.page.clip_of(self.item))
    }

    /// The byte of the visible character with this number, or the end.
    fn byte(&self, number: usize) -> usize {
        let mut chars = self.text.char_indices().filter(|(_, char)| visible(*char));
        chars.nth(number).map_or(self.text.len(), |(at, _)| at)
    }

    /// The bytes from the first to behind the last of these visible characters.
    fn bytes(&self, range: Range<usize>) -> Range<usize> {
        let last = self.byte(range.end - 1);
        let length = self.text[last..].chars().next().map_or(0, char::len_utf8);
        self.byte(range.start)..last + length
    }

    /// How many visible characters are before the place `x`.
    fn before(&self, fonts: &Fonts, x: f32) -> usize {
        let x = x - self.x;
        let (mut start, mut left) = (0, 0.0);
        let clusters = fonts.clusters(self.font, self.text);
        let all: f32 = clusters.iter().map(|(_, width)| width).sum();
        // From right to left, everything is mirrored.
        let x = if self.font.rtl { all - x } else { x };
        for (end, width) in clusters {
            if x < left + width / 2.0 {
                break;
            }
            left += width;
            start = end;
        }
        self.text[..start].chars().filter(|c| visible(*c)).count()
    }
}

/// How far a number is outside of a range.
fn away(at: f32, from: f32, size: f32) -> f32 {
    (from - at).max(at - from - size).max(0.0)
}

/// The position nearest to a place of the page. `None` if there is no text.
pub fn at(page: &Page, fonts: &Fonts, (x, y): (f32, f32)) -> Option<usize> {
    // The nearest line at this height, and the nearest one above or below this place.
    let mut beside: Option<(f32, usize, Rect, Line)> = None;
    let mut column: Option<(f32, usize, Rect, Line)> = None;
    // For places far away from all text.
    let mut far: Option<(f32, usize, Line)> = None;
    let mut count = 0;
    for line in lines(page) {
        let before = count;
        count += line.count();
        let about = away(y, line.baseline, 0.0);
        if about > NEAR {
            if far.as_ref().is_none_or(|(old, ..)| about < *old) {
                far = Some((about, before, line));
            }
            continue;
        }
        let area = line.area(fonts);
        if area.height <= 0.0 && !line.text.is_empty() {
            continue;
        }
        let (dx, dy) = (
            away(x, area.x, area.width),
            away(y, area.y, area.height.max(1.0)),
        );
        if dy == 0.0 && beside.as_ref().is_none_or(|(old, ..)| dx < *old) {
            beside = Some((dx, before, area, line));
        } else if dx == 0.0 && dy > 0.0 && column.as_ref().is_none_or(|(old, ..)| dy < *old) {
            column = Some((dy, before, area, line));
        } else if far.as_ref().is_none_or(|(old, ..)| dx + dy < *old) {
            far = Some((dx + dy, before, line));
        }
    }
    let nearest = match (beside, column) {
        // Next to a short line, that line is meant, but not a line of another column.
        (Some(beside), Some(column)) => {
            let (own, other) = (&beside.2, &column.2);
            let same = own.x < other.x + other.width && other.x < own.x + own.width;
            if beside.0 == 0.0 || same || beside.0 <= column.0 {
                Some((beside.1, beside.3))
            } else {
                Some((column.1, column.3))
            }
        }
        (Some((_, before, _, line)), None) | (None, Some((_, before, _, line))) => {
            Some((before, line))
        }
        (None, None) => far.map(|(_, before, line)| (before, line)),
    };
    nearest.map(|(before, line)| before + line.before(fonts, x))
}

/// Whether there is text exactly at this place.
pub fn is_text(page: &Page, fonts: &Fonts, (x, y): (f32, f32)) -> bool {
    lines(page)
        .filter(|line| (line.baseline - y).abs() < NEAR)
        .any(|line| line.area(fonts).contains(x, y))
}

/// The positions of everything.
pub fn all(page: &Page) -> Range<usize> {
    0..lines(page).map(|line| line.count()).sum()
}

/// The text of the page as it is copied.
fn text(page: &Page, fonts: &Fonts) -> String {
    let mut all = String::new();
    let mut last: Option<Line> = None;
    for line in lines(page) {
        if let Some(last) = &last {
            let small = line.font.size.min(last.font.size);
            if (line.baseline - last.baseline).abs() > small / 2.0 {
                match last.end {
                    End::Line => all.push('\n'),
                    End::Space => all.push(' '),
                    End::Nothing => {}
                }
            } else {
                // Links and bold words are texts of their own. From right to left, the next
                // one is on the left.
                let right = line.x - last.x - fonts.width(last.font, last.text);
                let left = last.x - line.x - fonts.width(line.font, line.text);
                if right.abs().min(left.abs()) > small * 0.1 {
                    all.push(' ');
                }
            }
        }
        all.push_str(line.text);
        last = Some(line);
    }
    all
}

/// The part of the text between two positions.
fn part(all: &str, range: Range<usize>) -> &str {
    if range.is_empty() {
        return "";
    }
    let mut chars = all.char_indices().filter(|(_, char)| visible(*char));
    let Some((start, _)) = chars.nth(range.start) else {
        return "";
    };
    let more = range.len() - 1;
    let last = match more {
        0 => Some(start),
        more => chars.nth(more - 1).map(|(at, _)| at),
    };
    let last = last.and_then(|at| Some(at + all[at..].chars().next()?.len_utf8()));
    &all[start..last.unwrap_or(all.len())]
}

/// What is selected, for the clipboard.
pub fn copy(page: &Page, fonts: &Fonts, range: Range<usize>) -> String {
    let all = text(page, fonts);
    let mut text = String::new();
    for line in part(&all, range).split('\n') {
        if !text.is_empty() {
            text.push('\n');
        }
        // Several spaces come from tables and from code.
        text.push_str(line.trim_end());
    }
    text.replace('\u{a0}', " ").replace('\u{ad}', "")
}

/// Extends a position to everything around it that `belongs` together.
fn around(all: &str, at: usize, belongs: fn(char) -> bool) -> Range<usize> {
    // Behind the last letter, the letter before counts.
    let mut chars = all.char_indices().filter(|(_, char)| visible(*char));
    let before = at.checked_sub(1).and_then(|before| chars.nth(before));
    let after = chars.next().filter(|(_, char)| belongs(*char));
    let before = before.filter(|(_, char)| belongs(*char));
    let Some((byte, _)) = after.or(before) else {
        // A sign on its own.
        let count = all.chars().filter(|char| visible(*char)).count();
        return at.min(count)..(at + 1).min(count);
    };
    let start = all[..byte].rfind(|char| !belongs(char));
    let start = start.map_or(0, |at| {
        at + all[at..].chars().next().map_or(0, char::len_utf8)
    });
    let end = all[byte..].find(|char| !belongs(char));
    let end = end.map_or(all.len(), |length| byte + length);
    let count = |text: &str| text.chars().filter(|char| visible(*char)).count();
    let from = count(&all[..start]);
    from..from + count(&all[start..end])
}

pub fn word(page: &Page, fonts: &Fonts, at: usize) -> Range<usize> {
    let belongs = |char: char| char.is_alphanumeric() || matches!(char, '_' | '\u{ad}');
    around(&text(page, fonts), at, belongs)
}

pub fn paragraph(page: &Page, fonts: &Fonts, at: usize) -> Range<usize> {
    around(&text(page, fonts), at, |char| char != '\n')
}

/// The areas of the selected text between two heights.
fn areas(page: &Page, fonts: &Fonts, range: Range<usize>, view: Range<f32>) -> Vec<Rect> {
    let mut areas = Vec::new();
    let mut count = 0;
    for line in lines(page) {
        let start = count;
        count += line.count();
        let from = range.start.max(start);
        let to = range.end.min(count);
        // Large pages have many lines, and only some of them can be seen.
        let near = line.baseline > view.start - NEAR && line.baseline < view.end + NEAR;
        if from >= to || !near {
            continue;
        }
        // A space between two texts belongs to the one that has it.
        let mut part = line.bytes(from - start..to - start);
        if range.start < start {
            part.start = 0;
        }
        if range.end > count {
            part.end = line.text.len();
        }
        let place = fonts.place(line.font, line.text, part);
        areas.push(line.seen(fonts, line.x + place.start, place.end - place.start));
    }
    areas
}

/// Whether this place of the page is selected.
pub fn contains(page: &Page, fonts: &Fonts, range: Range<usize>, (x, y): (f32, f32)) -> bool {
    let areas = areas(page, fonts, range, y..y);
    areas.iter().any(|area| area.contains(x, y))
}

pub fn draw(
    page: &Page,
    fonts: &Fonts,
    range: Range<usize>,
    scroll: f32,
    zoom: f32,
    canvas: &mut Canvas,
) {
    let view = canvas.height as f32 / zoom;
    let first = fang_paint::first_row(scroll, zoom);
    for area in areas(page, fonts, range, scroll..scroll + view) {
        let area = Rect {
            x: area.x * zoom,
            y: area.y * zoom - first,
            width: area.width * zoom,
            height: area.height * zoom,
        };
        if area.y + area.height > 0.0 {
            canvas.fill(area, SELECTED);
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

    /// Selects from one place to another, given as a text and a distance from its start.
    fn drag(html: &str, from: (&str, f32, f32), to: (&str, f32, f32)) -> String {
        let fonts = Fonts::new();
        let page = page(html, &fonts);
        let place = |(text, dx, dy): (&str, f32, f32)| {
            let mut all = lines(&page);
            let line = all.find(|line| line.text.starts_with(text)).unwrap();
            let area = line.area(&fonts);
            (area.x + dx, area.y + area.height / 2.0 + dy)
        };
        let from = at(&page, &fonts, place(from)).unwrap();
        let to = at(&page, &fonts, place(to)).unwrap();
        let mut selection = Selection::default();
        selection.set(from..from);
        selection.extend(to);
        copy(&page, &fonts, selection.range())
    }

    fn everything(html: &str) -> String {
        let fonts = Fonts::new();
        let page = page(html, &fonts);
        copy(&page, &fonts, all(&page))
    }

    #[test]
    fn copies_text_as_it_reads() {
        assert_eq!(
            everything("<p>one <a href=x>tw</a>o&nbsp;x<p>three"),
            "one two x\nthree"
        );
        assert_eq!(everything("<p>a<br>b<ul><li>c</ul>"), "a\nb\n• c");
        // Lines that are only full are one line.
        let long = "word ".repeat(100);
        assert_eq!(everything(&long), long.trim_end());
        let long = "x".repeat(100);
        assert_eq!(everything(&long), long);
        assert_eq!(everything("<pre>a  b\n  c</pre>"), "a  b\n  c");
        assert_eq!(
            everything("<table><tr><td>a<td>b<tr><td>c</table>"),
            "a b\nc"
        );
        assert_eq!(everything(""), "");
    }

    #[test]
    fn selects_between_two_places() {
        let html = "<p>first line<p>second line<p>third";
        assert_eq!(
            drag(html, ("first", -5.0, 0.0), ("second", 500.0, 0.0)),
            "first line\nsecond line"
        );
        // Backwards it is the same.
        assert_eq!(
            drag(html, ("second", 500.0, 0.0), ("first", -5.0, 0.0)),
            "first line\nsecond line"
        );
        // Far below all text is its end, far above is the start.
        assert_eq!(
            drag(html, ("third", -5.0, 0.0), ("third", 100.0, 2000.0)),
            "third"
        );
        assert_eq!(
            drag(html, ("first", 0.0, -900.0), ("first", 500.0, 0.0)),
            "first line"
        );
        assert_eq!(drag(html, ("first", 2.0, 0.0), ("first", 2.0, 0.0)), "");
    }

    #[test]
    fn stays_in_its_column() {
        let html = "<table style='width:300px'>\
            <tr><td width=150 style='line-height:40px'>left<br>last<td width=150>\
            <p style='margin:0;line-height:10px'>one<br>two<br>four<br>five<br>six<br>right</table>";
        // Between two lines on the left, there is a line on the right.
        assert_eq!(drag(html, ("left", 0.0, 0.0), ("left", 5.0, 17.0)), "l");
    }

    #[test]
    fn finds_words_and_paragraphs() {
        let fonts = Fonts::new();
        let html = "<p>Işık <b>gü</b>zel-dir, ok<p>son";
        let page = page(html, &fonts);
        let word = |at| copy(&page, &fonts, word(&page, &fonts, at));
        assert_eq!(
            (word(0), word(4), word(6)),
            ("Işık".into(), "güzel".into(), "güzel".into())
        );
        // Behind the last letter, and on a sign.
        assert_eq!((word(9), word(12)), ("güzel".into(), "dir".into()));
        assert_eq!(word(100), "");
        let all = copy(&page, &fonts, paragraph(&page, &fonts, 6));
        assert_eq!(all, "Işık güzel-dir, ok");
    }

    #[test]
    fn selects_only_what_a_box_shows() {
        let html = "<div style='overflow:auto; height:20px; line-height:20px'>\
                    one<br>two<br>three</div><p>below";
        let fonts = Fonts::new();
        let mut page = page(html, &fonts);
        let area = lines(&page).next().unwrap().area(&fonts);
        let place = (area.x + 1.0, area.y + 5.0);
        assert_eq!(at(&page, &fonts, place), Some(0));
        assert!(!is_text(&page, &fonts, (place.0, place.1 + 20.0)));
        let (node, _) = page.wheel(place.0, place.1, 1.0).unwrap();
        page.scroll_box(node, (0.0, 20.0));
        assert_eq!(at(&page, &fonts, place), Some(3));
        // All of it is copied, but nothing is painted over the text below.
        let seen = areas(&page, &fonts, 0..11, 0.0..300.0);
        let seen: Vec<_> = seen.iter().filter(|area| !area.is_empty()).collect();
        assert_eq!(seen.len(), 1);
        assert_eq!(copy(&page, &fonts, 0..11), "one\ntwo\nthree");
    }

    #[test]
    fn selects_from_right_to_left() {
        let html = "<p dir=rtl>אחת שתיים";
        let fonts = Fonts::new();
        let page = page(html, &fonts);
        let area = lines(&page).next().unwrap().area(&fonts);
        let y = area.y + area.height / 2.0;
        assert_eq!(at(&page, &fonts, (area.x + area.width + 50.0, y)), Some(0));
        assert_eq!(at(&page, &fonts, (area.x - 5.0, y)), Some(8));
        let first = areas(&page, &fonts, 0..3, 0.0..300.0)[0];
        assert!(first.x > area.x + area.width / 3.0);
        assert!(contains(&page, &fonts, 0..3, (first.x + 1.0, y)));
        assert!(!contains(&page, &fonts, 0..3, (area.x + 1.0, y)));
    }

    #[test]
    fn paints_strips_like_the_whole() {
        let fonts = Fonts::new();
        let page = page(&"<p>one <b>two</b> three".repeat(9), &fonts);
        let paint = |scroll: f32, height: usize, zoom: f32| {
            let mut pixels = vec![0xffffff; 400 * height];
            let mut canvas = Canvas {
                pixels: &mut pixels,
                width: 400,
                height,
            };
            draw(&page, &fonts, 5..60, scroll, zoom, &mut canvas);
            pixels
        };
        for zoom in [1.0, 1.25, 1.5] {
            let whole = paint(10.0 / zoom, 240, zoom);
            assert!(whole.iter().any(|pixel| *pixel != 0xffffff));
            for from in 0..220 {
                let strip = paint((10 + from) as f32 / zoom, 20, zoom);
                assert!(strip == whole[400 * from..][..400 * 20], "{from} at {zoom}");
            }
        }
    }

    #[test]
    fn stays_at_its_letters_in_another_window() {
        let fonts = Fonts::new();
        let html = "one two three four five six seven eight nine ten eleven twelve ".repeat(9);
        let doc = fang_html::parse(&html);
        let copied = |width| {
            let viewport = Viewport {
                width,
                height: 300.0,
            };
            let styles = fang_css::compute(&doc, &[], viewport);
            let page = fang_layout::layout(&doc, &styles, &fonts, viewport);
            copy(&page, &fonts, 40..80)
        };
        assert_eq!(copied(150.0), copied(700.0));
    }
}
