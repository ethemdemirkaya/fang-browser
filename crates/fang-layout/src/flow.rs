use crate::{Item, Page, Rect};
use fang_css::{Align, Color, Display, LineHeight, Style, Styles, Viewport};
use fang_dom::{Document, NodeData, NodeId};
use fang_text::{Font, Fonts};

/// Space between a list marker and the text.
const MARKER_GAP: f32 = 8.0;

/// A piece of text on the current line.
struct Piece {
    x: f32,
    width: f32,
    text: String,
    node: NodeId,
    link: Option<NodeId>,
}

struct Flow<'a> {
    doc: &'a Document,
    styles: &'a Styles,
    fonts: &'a Fonts,
    page: Page,
    /// Left edge and width of the current containing block.
    left: f32,
    width: f32,
    y: f32,
    /// Margin that may still collapse with the next one.
    margin: f32,
    /// Top edge of each open block, unknown while its margin can still collapse.
    tops: Vec<Option<f32>>,
    line: Vec<Piece>,
    line_width: f32,
    /// A collapsed space waits here until a word follows it.
    space: bool,
    link: Option<NodeId>,
    marker: Option<String>,
    /// Next number for each open list.
    counters: Vec<usize>,
}

/// Lays out a document for the given page area.
pub fn layout(doc: &Document, styles: &Styles, fonts: &Fonts, viewport: Viewport) -> Page {
    let mut flow = Flow {
        doc,
        styles,
        fonts,
        page: Page {
            height: 0.0,
            background: canvas(doc, styles),
            items: Vec::new(),
            links: Vec::new(),
        },
        left: 0.0,
        width: viewport.width,
        y: 0.0,
        margin: 0.0,
        tops: Vec::new(),
        line: Vec::new(),
        line_width: 0.0,
        space: false,
        link: None,
        marker: None,
        counters: Vec::new(),
    };
    flow.children(doc.root());
    flow.end_line(doc.root());
    flow.commit();
    flow.page.height = flow.y;
    flow.page.items.shrink_to_fit();
    flow.page
}

/// The background of `<html>`, or else of `<body>`, covers the whole window.
fn canvas(doc: &Document, styles: &Styles) -> Color {
    ["html", "body"]
        .into_iter()
        .filter_map(|name| doc.find(name))
        .map(|id| styles.get(id).background)
        .find(|color| color.a > 0)
        .unwrap_or(Color::WHITE)
}

fn font(style: &Style) -> Font {
    Font {
        family: style.family,
        bold: style.bold,
        italic: style.italic,
        size: style.font_size,
    }
}

fn fade(color: Color, opacity: f32) -> Color {
    Color {
        a: (f32::from(color.a) * opacity).round() as u8,
        ..color
    }
}

impl Flow<'_> {
    /// Turns the pending margin into space.
    fn commit(&mut self) {
        self.y += self.margin;
        self.margin = 0.0;
        for top in self.tops.iter_mut().rev() {
            if top.is_some() {
                break;
            }
            *top = Some(self.y);
        }
    }

    fn add_margin(&mut self, margin: f32) {
        self.margin = if margin < 0.0 || self.margin < 0.0 {
            self.margin + margin
        } else {
            self.margin.max(margin)
        };
    }

    fn children(&mut self, id: NodeId) {
        let doc = self.doc;
        for child in doc.children(id) {
            match doc.data(child) {
                NodeData::Text(text) => self.text(child, text),
                NodeData::Element(element) => match self.styles.get(child).display {
                    Display::None => {}
                    display if display.is_inline() || display == Display::TableCell => {
                        self.inline(child, &element.name);
                    }
                    _ => {
                        self.end_line(id);
                        self.block(child);
                    }
                },
                NodeData::Document | NodeData::Comment(_) => {}
            }
        }
    }

    fn inline(&mut self, id: NodeId, name: &str) {
        let element = self.doc.element(id);
        match name {
            "br" => {
                if self.line.is_empty() {
                    self.push_text(id, String::new(), 0.0);
                }
                self.end_line(id);
            }
            "img" => {
                if let Some(alt) = element.and_then(|e| e.attr("alt")) {
                    self.text(id, alt);
                }
            }
            _ => {
                let outer = self.link;
                if name == "a" && element.is_some_and(|e| e.attr("href").is_some()) {
                    self.link = Some(id);
                }
                self.children(id);
                self.link = outer;
                // Cells are not aligned in columns yet; at least keep them apart.
                self.space |= matches!(name, "td" | "th");
            }
        }
    }

    fn block(&mut self, id: NodeId) {
        let style = self.styles.get(id).clone();
        let base = self.width;
        let size = |size: fang_css::Size| size.resolve(base).unwrap_or(0.0);
        let padding = [
            size(style.padding.top).max(0.0),
            size(style.padding.right).max(0.0),
            size(style.padding.bottom).max(0.0),
            size(style.padding.left).max(0.0),
        ];
        let border = style.border;
        let sides = padding[1] + padding[3] + border.left + border.right;
        let mut left = size(style.margin.left);
        let free = base - left - size(style.margin.right) - sides;
        let mut width = style.width.resolve(base).unwrap_or(free);
        if let Some(max) = style.max_width.resolve(base) {
            width = width.min(max);
        }
        let width = width.max(0.0);
        let rest = free - width;
        if rest > 0.0 {
            use fang_css::Size::Auto;
            match (style.margin.left, style.margin.right) {
                (Auto, Auto) => left += rest / 2.0,
                (Auto, _) => left += rest,
                _ => {}
            }
        }

        self.add_margin(size(style.margin.top));
        self.tops.push(None);
        if padding[0] + border.top > 0.0 {
            self.commit();
            self.y += padding[0] + border.top;
        }
        let first = self.page.items.len();
        let boxes = self.reserve(&style);

        let outer = (self.left, self.width);
        let x = self.left + left;
        self.left = x + border.left + padding[3];
        self.width = width;
        let name = self.doc.element(id).map_or("", |e| &e.name);
        let list = matches!(name, "ul" | "ol" | "menu");
        if list {
            self.counters.push(1);
        }
        if style.display == Display::ListItem {
            self.marker = Some(self.next_marker(id));
        }
        self.children(id);
        self.end_line(id);
        if list {
            self.counters.pop();
        }
        (self.left, self.width) = outer;

        if padding[2] + border.bottom > 0.0 {
            self.commit();
            self.y += padding[2] + border.bottom;
        }
        if let Some(Some(top)) = self.tops.pop()
            && boxes > 0
        {
            let rect = Rect {
                x,
                y: top,
                width: width + sides,
                height: self.y - top,
            };
            self.fill_boxes(first, &style, rect);
        }
        self.add_margin(size(style.margin.bottom));
    }

    /// Adds empty items for the background and borders, to keep them below the content.
    fn reserve(&mut self, style: &Style) -> usize {
        let border = style.border;
        let sides = [border.top, border.right, border.bottom, border.left];
        let count = usize::from(style.background.a > 0)
            + sides.iter().filter(|width| **width > 0.0).count();
        if style.hidden {
            return 0;
        }
        let empty = Item::Fill {
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            },
            color: Color::TRANSPARENT,
        };
        self.page.items.extend(std::iter::repeat_n(empty, count));
        count
    }

    fn fill_boxes(&mut self, mut at: usize, style: &Style, rect: Rect) {
        let mut put = |rect, color| {
            self.page.items[at] = Item::Fill {
                rect,
                color: fade(color, style.opacity),
            };
            at += 1;
        };
        if style.background.a > 0 {
            put(rect, style.background);
        }
        let colors = style.border_color;
        let border = style.border;
        let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
        if border.top > 0.0 {
            put(
                Rect {
                    height: border.top,
                    ..rect
                },
                colors.top.unwrap_or(style.color),
            );
        }
        if border.right > 0.0 {
            put(
                Rect {
                    x: right - border.right,
                    width: border.right,
                    ..rect
                },
                colors.right.unwrap_or(style.color),
            );
        }
        if border.bottom > 0.0 {
            put(
                Rect {
                    y: bottom - border.bottom,
                    height: border.bottom,
                    ..rect
                },
                colors.bottom.unwrap_or(style.color),
            );
        }
        if border.left > 0.0 {
            put(
                Rect {
                    width: border.left,
                    ..rect
                },
                colors.left.unwrap_or(style.color),
            );
        }
    }

    fn next_marker(&mut self, id: NodeId) -> String {
        let ordered = self
            .doc
            .parent(id)
            .and_then(|parent| self.doc.element(parent))
            .is_some_and(|parent| &*parent.name == "ol");
        match self.counters.last_mut() {
            Some(next) if ordered => {
                *next += 1;
                format!("{}.", *next - 1)
            }
            _ => "•".into(),
        }
    }

    fn text(&mut self, id: NodeId, text: &str) {
        let style = self.styles.get(id);
        let font = font(style);
        if style.white_space.keeps_spaces() {
            let mut lines = text.split('\n').peekable();
            while let Some(line) = lines.next() {
                let line = line.trim_end_matches('\r').replace('\t', "        ");
                let width = self.fonts.width(font, &line);
                self.push_text(id, line, width);
                if lines.peek().is_some() {
                    self.end_line(id);
                }
            }
            return;
        }
        let space = self.fonts.advance(font, ' ');
        // Split only at ASCII spaces: a non-breaking space must stay inside its word.
        let mut words = text.split(|c: char| c.is_ascii_whitespace()).peekable();
        while let Some(word) = words.next() {
            if !word.is_empty() {
                self.word(id, word, font, space);
            }
            if words.peek().is_some() {
                self.space = true;
            }
        }
    }

    fn word(&mut self, id: NodeId, word: &str, font: Font, space: f32) {
        let width = self.fonts.width(font, word);
        let gap = if self.space && !self.line.is_empty() {
            space
        } else {
            0.0
        };
        // Without a space in between, the word belongs to the one before it.
        if gap > 0.0 && self.line_width + gap + width > self.width {
            self.end_line(id);
        } else if gap > 0.0 {
            self.push_text(id, " ".into(), gap);
        }
        self.space = false;
        if self.line_width + width <= self.width {
            self.push_text(id, word.into(), width);
            return;
        }
        // Too long for any line: break it between characters.
        let mut part = String::new();
        let mut part_width = 0.0;
        for char in word.chars() {
            let advance = self.fonts.advance(font, char);
            let used = self.line_width + part_width;
            if used > 0.0 && used + advance > self.width {
                self.push_text(id, std::mem::take(&mut part), part_width);
                self.end_line(id);
                part_width = 0.0;
            }
            part.push(char);
            part_width += advance;
        }
        self.push_text(id, part, part_width);
    }

    fn push_text(&mut self, node: NodeId, text: String, width: f32) {
        let x = self.line_width;
        self.line_width += width;
        if let Some(last) = self.line.last_mut()
            && last.node == node
            && last.link == self.link
        {
            last.text.push_str(&text);
            last.width += width;
            return;
        }
        self.line.push(Piece {
            x,
            width,
            text,
            node,
            link: self.link,
        });
    }

    /// Finishes the current line. `block` decides the alignment.
    fn end_line(&mut self, block: NodeId) {
        self.space = false;
        if self.line.is_empty() {
            return;
        }
        self.commit();
        let line = std::mem::take(&mut self.line);
        // Either side can be negative when the line height is small.
        let (mut above, mut below) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
        for piece in &line {
            let style = self.styles.get(piece.node);
            let metrics = self.fonts.metrics(font(style));
            let height = match style.line_height {
                LineHeight::Normal => metrics.height,
                LineHeight::Times(times) => times * style.font_size,
                LineHeight::Px(px) => px,
            };
            let lead = (height - metrics.ascent - metrics.descent) / 2.0;
            above = above.max(metrics.ascent + lead);
            below = below.max(metrics.descent + lead);
        }
        let free = (self.width - self.line_width).max(0.0);
        let start = self.left
            + match self.styles.get(block).align {
                Align::Left => 0.0,
                Align::Center => free / 2.0,
                Align::Right => free,
            };
        let baseline = self.y + above;
        if let Some(marker) = self.marker.take() {
            let style = self.styles.get(line[0].node);
            let font = font(style);
            let x = start - MARKER_GAP - self.fonts.width(font, &marker);
            self.put_text(x, baseline, marker, style);
        }
        for piece in line {
            let style = self.styles.get(piece.node);
            let x = start + piece.x;
            if let Some(href) = piece
                .link
                .and_then(|link| self.doc.element(link))
                .and_then(|link| link.attr("href"))
            {
                let rect = Rect {
                    x,
                    y: self.y,
                    width: piece.width,
                    height: above + below,
                };
                self.page.links.push((rect, href.into()));
            }
            if style.underline && !style.hidden && piece.width > 0.0 {
                let thickness = (style.font_size / 16.0).max(1.0);
                self.page.items.push(Item::Fill {
                    rect: Rect {
                        x,
                        y: baseline + thickness,
                        width: piece.width,
                        height: thickness,
                    },
                    color: fade(style.color, style.opacity),
                });
            }
            self.put_text(x, baseline, piece.text, style);
        }
        self.y += (above + below).max(0.0);
        self.line_width = 0.0;
    }

    fn put_text(&mut self, x: f32, baseline: f32, text: String, style: &Style) {
        if !style.hidden && !text.trim().is_empty() {
            self.page.items.push(Item::Text {
                x,
                baseline,
                text: text.into(),
                font: font(style),
                color: fade(style.color, style.opacity),
            });
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use fang_css::Stylesheet;

    const VIEW: Viewport = Viewport {
        width: 400.0,
        height: 300.0,
    };

    fn page(html: &str, css: &str) -> Page {
        let doc = fang_html::parse(html);
        let css = format!("body{{margin:0}} {css}");
        let styles = fang_css::compute(&doc, &[Stylesheet::parse(&css, VIEW)], VIEW);
        layout(&doc, &styles, &Fonts::new(), VIEW)
    }

    fn texts(page: &Page) -> Vec<(&str, f32, f32)> {
        page.items
            .iter()
            .filter_map(|item| match item {
                Item::Text {
                    text, x, baseline, ..
                } => Some((&**text, *x, *baseline)),
                Item::Fill { .. } => None,
            })
            .collect()
    }

    fn fills(page: &Page) -> Vec<Rect> {
        page.items
            .iter()
            .filter_map(|item| match item {
                Item::Fill { rect, .. } => Some(*rect),
                Item::Text { .. } => None,
            })
            .collect()
    }

    #[test]
    fn collapses_spaces_and_wraps() {
        let found = page("<p>  a \n b<b> c</b>  </p>", "");
        assert_eq!(
            texts(&found).iter().map(|t| t.0).collect::<Vec<_>>(),
            ["a b", " c"]
        );
        let long = page(&"word ".repeat(100), "");
        let lines = texts(&long);
        assert!(lines.len() > 5);
        assert!(lines.iter().all(|line| !line.0.starts_with(' ')));
        let unbroken = page(&"x".repeat(500), "");
        assert!(texts(&unbroken).len() > 5);
    }

    #[test]
    fn collapses_margins() {
        let css = "div{background:red} p{margin:20px 0; line-height:10px}";
        let found = page("<div><p>a</p><p>b</p></div>", css);
        // The outer margins leave the box; the inner ones overlap.
        assert_eq!(
            fills(&found),
            [Rect {
                x: 0.0,
                y: 20.0,
                width: 400.0,
                height: 40.0
            }]
        );
        assert_eq!(found.height, 80.0);
    }

    #[test]
    fn centers_blocks_and_text() {
        let css = "div{width:100px; margin:0 auto; padding:5px; border:1px solid; background:red}";
        let found = page("<div>a</div>", css);
        assert_eq!((fills(&found)[0].x, fills(&found)[0].width), (144.0, 112.0));
        assert_eq!(fills(&found).len(), 5);
        assert_eq!(texts(&found)[0].1, 150.0);
        let x = texts(&page("<center>a</center>", ""))[0].1;
        assert!((190.0..200.0).contains(&x));
    }

    #[test]
    fn numbers_lists() {
        let found = page("<ol><li>a<ul><li>b</ul><li>c</ol>", "");
        let all: Vec<_> = texts(&found).iter().map(|t| t.0).collect();
        assert_eq!(all, ["1.", "a", "•", "b", "2.", "c"]);
    }

    #[test]
    fn finds_links_and_keeps_preformatted_lines() {
        let found = page("<a href=/x>go <b>on</b></a> no", "");
        assert_eq!(found.links.len(), 2);
        assert_eq!(&*found.links[0].1, "/x");
        assert!(found.links[0].0.contains(1.0, 5.0));
        let found = page("<pre>a  b\n  c\n</pre>", "");
        assert_eq!(texts(&found)[1].0, "  c");
    }

    #[test]
    fn survives_deep_and_empty_pages() {
        page("", "");
        page(&"<div><b>".repeat(3000), "div{padding:1px; width:0}");
        page("<div>word", "div{width:0}");
        page("<br><br>x", "");
    }
}
