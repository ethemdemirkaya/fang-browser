use crate::parser::{Declaration, Stylesheet, declarations};
use crate::selector::Key;
use crate::value::{Color, Size, Units, Viewport, length};
use fang_dom::{Document, NodeData, NodeId};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    None,
    Block,
    ListItem,
    Inline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    Sans,
    Serif,
    Mono,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineHeight {
    Normal,
    Times(f32),
    Px(f32),
}

/// Values for the top, right, bottom and left side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edges<T> {
    pub top: T,
    pub right: T,
    pub bottom: T,
    pub left: T,
}

impl<T: Copy> Edges<T> {
    pub const fn all(value: T) -> Self {
        Self {
            top: value,
            right: value,
            bottom: value,
            left: value,
        }
    }

    fn side(&mut self, name: &str) -> Option<&mut T> {
        match name {
            "top" => Some(&mut self.top),
            "right" => Some(&mut self.right),
            "bottom" => Some(&mut self.bottom),
            "left" => Some(&mut self.left),
            _ => None,
        }
    }
}

/// Final style of one element. Font sizes and most lengths are already in pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub display: Display,
    pub color: Color,
    pub background: Color,
    pub font_size: f32,
    pub family: Family,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub hidden: bool,
    pub pre: bool,
    pub align: Align,
    pub line_height: LineHeight,
    pub opacity: f32,
    pub width: Size,
    pub max_width: Size,
    pub margin: Edges<Size>,
    pub padding: Edges<Size>,
    pub border: Edges<f32>,
    pub border_color: Option<Color>,
}

impl Style {
    pub fn initial() -> Self {
        Self {
            display: Display::Inline,
            color: Color::BLACK,
            background: Color::TRANSPARENT,
            font_size: 16.0,
            family: Family::Serif,
            bold: false,
            italic: false,
            underline: false,
            hidden: false,
            pre: false,
            align: Align::Left,
            line_height: LineHeight::Normal,
            opacity: 1.0,
            width: Size::Auto,
            max_width: Size::Auto,
            margin: Edges::all(Size::Px(0.0)),
            padding: Edges::all(Size::Px(0.0)),
            border: Edges::all(0.0),
            border_color: None,
        }
    }

    /// Style of a child before any rule applies: inherited values are kept.
    /// Underline and opacity are not inherited in CSS but do affect descendants.
    fn child(&self) -> Self {
        Self {
            color: self.color,
            font_size: self.font_size,
            family: self.family,
            bold: self.bold,
            italic: self.italic,
            underline: self.underline,
            hidden: self.hidden,
            pre: self.pre,
            align: self.align,
            line_height: self.line_height,
            opacity: self.opacity,
            ..Self::initial()
        }
    }

    fn apply(&mut self, property: &str, value: &str, parent: &Self, units: Units) {
        let units = Units {
            em: self.font_size,
            ..units
        };
        let lower = value.to_ascii_lowercase();
        match property {
            "display" => {
                self.display = match lower.as_str() {
                    "none" => Display::None,
                    "list-item" => Display::ListItem,
                    "inline" | "inline-block" | "inline-flex" | "table-cell" | "contents" => {
                        Display::Inline
                    }
                    "block" | "flex" | "grid" | "table" | "table-row" | "flow-root" => {
                        Display::Block
                    }
                    _ => self.display,
                }
            }
            "color" => match Color::parse(&lower) {
                Some(color) => self.color = color,
                None if lower == "inherit" => self.color = parent.color,
                None => {}
            },
            "background-color" => {
                if let Some(color) = Color::parse(&lower) {
                    self.background = color;
                }
            }
            "background" => {
                let color = words(&lower).into_iter().find_map(Color::parse);
                self.background = color.unwrap_or(Color::TRANSPARENT);
            }
            "opacity" => {
                if let Ok(opacity) = lower.parse::<f32>() {
                    self.opacity = parent.opacity * opacity.clamp(0.0, 1.0);
                }
            }
            "visibility" => self.hidden = matches!(lower.as_str(), "hidden" | "collapse"),
            "font-size" => {
                if let Some(size) = font_size(&lower, parent.font_size, units) {
                    self.font_size = size;
                }
            }
            "font-family" => self.font_family(&lower),
            "font-weight" => match lower.as_str() {
                "bold" | "bolder" => self.bold = true,
                "normal" | "lighter" => self.bold = false,
                _ => {
                    self.bold = lower
                        .parse()
                        .map_or(self.bold, |weight: f32| weight >= 600.0)
                }
            },
            "font-style" => {
                self.italic = lower.starts_with("italic") || lower.starts_with("oblique")
            }
            "font" => self.font(&lower, parent, units),
            "line-height" => self.set_line_height(&lower, units),
            "text-align" => {
                self.align = match lower.as_str() {
                    "center" => Align::Center,
                    "right" | "end" => Align::Right,
                    "left" | "start" | "justify" => Align::Left,
                    _ => self.align,
                }
            }
            "text-decoration" | "text-decoration-line" => {
                self.underline = parent.underline || lower.contains("underline");
            }
            "white-space" => self.pre = lower.starts_with("pre") && lower != "pre-line",
            "width" => self.width = size(&lower, units).unwrap_or(self.width),
            "max-width" => {
                self.max_width = match lower.as_str() {
                    "none" => Size::Auto,
                    _ => length(&lower, units).unwrap_or(self.max_width),
                }
            }
            "margin" => box_sides(&mut self.margin, &lower, |word| size(word, units)),
            "padding" => box_sides(&mut self.padding, &lower, |word| length(word, units)),
            "border-width" => box_sides(&mut self.border, &lower, |word| border(word, units)),
            "border-color" => {
                if let Some(color) = words(&lower).into_iter().find_map(Color::parse) {
                    self.border_color = Some(color);
                }
            }
            "border" => {
                let (width, color) = border_line(&lower, units);
                self.border = Edges::all(width);
                self.border_color = color;
            }
            _ => {
                let Some((group, side)) = property.split_once('-') else {
                    return;
                };
                match group {
                    "margin" => set(self.margin.side(side), size(&lower, units)),
                    "padding" => set(self.padding.side(side), length(&lower, units)),
                    "border" => {
                        let (width, color) = border_line(&lower, units);
                        set(self.border.side(side), Some(width));
                        self.border_color = color.or(self.border_color);
                    }
                    _ => {}
                }
            }
        }
    }

    fn font_family(&mut self, value: &str) {
        for name in value.split(',') {
            let name = name.trim().trim_matches(['"', '\'']);
            self.family = match name {
                "serif" | "times" | "times new roman" | "georgia" => Family::Serif,
                "monospace" | "ui-monospace" | "consolas" | "courier" | "courier new" => {
                    Family::Mono
                }
                "sans-serif" | "system-ui" | "ui-sans-serif" | "-apple-system" | "arial"
                | "helvetica" | "segoe ui" | "verdana" | "tahoma" => Family::Sans,
                _ => continue,
            };
            return;
        }
    }

    fn set_line_height(&mut self, value: &str, units: Units) {
        if value == "normal" {
            self.line_height = LineHeight::Normal;
        } else if let Ok(times) = value.parse() {
            self.line_height = LineHeight::Times(times);
        } else {
            match length(value, units) {
                Some(Size::Px(px)) => self.line_height = LineHeight::Px(px),
                Some(Size::Percent(part)) => self.line_height = LineHeight::Px(part * units.em),
                _ => {}
            }
        }
    }

    /// `font: [style] [weight] size[/line-height] family`
    fn font(&mut self, value: &str, parent: &Self, units: Units) {
        let mut rest = value;
        (self.bold, self.italic) = (false, false);
        while let Some((word, tail)) = rest.split_once(char::is_whitespace) {
            let (size, line) = word.split_once('/').unwrap_or((word, "normal"));
            if let Some(size) = font_size(size, parent.font_size, units) {
                self.font_size = size;
                self.set_line_height(line, Units { em: size, ..units });
                self.font_family(tail);
                return;
            }
            match word {
                "italic" | "oblique" => self.italic = true,
                "bold" => self.bold = true,
                _ => self.bold |= word.parse().is_ok_and(|weight: f32| weight >= 600.0),
            }
            rest = tail.trim_start();
        }
    }
}

fn set<T>(target: Option<&mut T>, value: Option<T>) {
    if let (Some(target), Some(value)) = (target, value) {
        *target = value;
    }
}

fn size(text: &str, units: Units) -> Option<Size> {
    match text {
        "auto" => Some(Size::Auto),
        _ => length(text, units),
    }
}

fn font_size(text: &str, parent: f32, units: Units) -> Option<f32> {
    Some(
        match text {
            "xx-small" => 9.0,
            "x-small" => 10.0,
            "small" => 13.0,
            "medium" => 16.0,
            "large" => 18.0,
            "x-large" => 24.0,
            "xx-large" => 32.0,
            "smaller" => parent / 1.2,
            "larger" => parent * 1.2,
            _ => match length(
                text,
                Units {
                    em: parent,
                    ..units
                },
            )? {
                Size::Px(px) if px >= 0.0 => px,
                Size::Percent(part) if part >= 0.0 => part * parent,
                _ => return None,
            },
        }
        .min(1000.0),
    )
}

fn border(text: &str, units: Units) -> Option<f32> {
    match text {
        "thin" => Some(1.0),
        "medium" => Some(3.0),
        "thick" => Some(5.0),
        _ => match length(text, units)? {
            Size::Px(px) => Some(px.max(0.0)),
            _ => None,
        },
    }
}

/// `border: 1px solid red`. A border without a visible style has no width.
fn border_line(text: &str, units: Units) -> (f32, Option<Color>) {
    let words = words(text);
    let visible = [
        "solid", "dashed", "dotted", "double", "inset", "outset", "groove", "ridge",
    ];
    if !words.iter().any(|word| visible.contains(word)) {
        return (0.0, None);
    }
    let width = words.iter().find_map(|word| border(word, units));
    let color = words.iter().find_map(|word| Color::parse(word));
    (width.unwrap_or(3.0), color)
}

/// Splits on spaces outside brackets.
fn words(text: &str) -> Vec<&str> {
    let mut depth = 0i32;
    text.split(|c: char| {
        depth += i32::from(c == '(') - i32::from(c == ')');
        depth <= 0 && c.is_ascii_whitespace()
    })
    .filter(|word| !word.is_empty())
    .collect()
}

fn box_sides<T: Copy>(edges: &mut Edges<T>, text: &str, parse: impl Fn(&str) -> Option<T>) {
    let Some(values) = words(text)
        .into_iter()
        .map(parse)
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let (top, right, bottom, left) = match values[..] {
        [a] => (a, a, a, a),
        [a, b] => (a, b, a, b),
        [a, b, c] => (a, b, c, b),
        [a, b, c, d] => (a, b, c, d),
        _ => return,
    };
    *edges = Edges {
        top,
        right,
        bottom,
        left,
    };
}

/// Styles for a document. Elements with equal styles share one entry.
#[derive(Debug)]
pub struct Styles {
    index: Vec<u32>,
    list: Vec<Style>,
}

impl Styles {
    /// Style of an element. Text nodes get the style of their parent.
    pub fn get(&self, id: NodeId) -> &Style {
        &self.list[self.index[id.index()] as usize]
    }

    pub fn distinct(&self) -> usize {
        self.list.len()
    }
}

/// Position of a rule: the sheet and the rule number in it.
type RuleRef = (usize, usize);

/// Computes the style of every node. `sheets` are the page's own stylesheets, in order.
pub fn compute(doc: &Document, sheets: &[Stylesheet], viewport: Viewport) -> Styles {
    let built_in = Stylesheet::parse(include_str!("ua.css"), viewport);
    let sheets: Vec<&Stylesheet> = std::iter::once(&built_in).chain(sheets).collect();
    let mut rules: HashMap<Key, Vec<RuleRef>> = HashMap::new();
    for (s, sheet) in sheets.iter().enumerate() {
        for (r, rule) in sheet.rules.iter().enumerate() {
            rules.entry(rule.selector.key()).or_default().push((s, r));
        }
    }
    let mut styles = Styles {
        index: vec![0; doc.len()],
        list: vec![Style::initial()],
    };
    let mut rem = 16.0;
    // Parents are always created before their children.
    for id in doc.ids() {
        let Some(parent) = doc.parent(id) else {
            continue;
        };
        let NodeData::Element(element) = doc.data(id) else {
            styles.index[id.index()] = styles.index[parent.index()];
            continue;
        };
        let mut keys = vec![Key::Any, Key::Tag(element.name.clone())];
        keys.extend(element.attr("id").map(|id| Key::Id(id.into())));
        let classes = element.attr("class").unwrap_or("");
        keys.extend(
            classes
                .split_ascii_whitespace()
                .map(|c| Key::Class(c.into())),
        );
        let mut found: Vec<RuleRef> = keys
            .iter()
            .filter_map(|key| rules.get(key))
            .flatten()
            .copied()
            .filter(|(s, r)| sheets[*s].rules[*r].selector.matches(doc, id))
            .collect();
        found.sort_unstable_by_key(|(s, r)| {
            (*s > 0, sheets[*s].rules[*r].selector.specificity, *s, *r)
        });
        found.dedup();
        let inline = element.attr("style").map(declarations).unwrap_or_default();

        let parent_style = styles.get(parent).clone();
        let mut style = parent_style.child();
        let units = Units {
            em: 0.0,
            rem,
            viewport,
        };
        let all: Vec<&Declaration> = found
            .iter()
            .flat_map(|(s, r)| sheets[*s].rules[*r].declarations.iter())
            .chain(&inline)
            .collect();
        // Font size first, because "em" in other properties depends on it.
        for font in [true, false] {
            for important in [false, true] {
                for d in all.iter().filter(|d| d.important == important) {
                    if matches!(d.property, "font" | "font-size") == font {
                        style.apply(d.property, &d.value, &parent_style, units);
                    }
                }
            }
        }
        if parent == doc.root() {
            rem = style.font_size;
        }
        let last = styles.list.len() - 1;
        let shared = [last, styles.index[parent.index()] as usize]
            .into_iter()
            .chain(last.saturating_sub(32)..last)
            .find(|at| styles.list[*at] == style);
        styles.index[id.index()] = shared.unwrap_or_else(|| {
            styles.list.push(style);
            styles.list.len() - 1
        }) as u32;
    }
    styles
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: Viewport = Viewport {
        width: 1000.0,
        height: 500.0,
    };

    fn style(html: &str, css: &str, tag: &str) -> Style {
        let doc = fang_html::parse(html);
        let styles = compute(&doc, &[Stylesheet::parse(css, VIEW)], VIEW);
        styles.get(doc.find(tag).unwrap()).clone()
    }

    #[test]
    fn follows_the_cascade() {
        let html = "<p id=a class=b style='color:navy'>x";
        let color = |css| style(html, css, "p").color;
        assert_eq!(color(""), Color::rgb(0x80));
        assert_eq!(color("p { color: red !important }"), Color::rgb(0xff0000));
        let html = "<p id=a class=b>x";
        let color = |css| style(html, css, "p").color;
        assert_eq!(
            color("#a{color:lime} .b{color:red} p{color:blue}"),
            Color::rgb(0xff00)
        );
        assert_eq!(color("p{color:blue} p{color:red}"), Color::rgb(0xff0000));
        assert_eq!(color("body{color:red}"), Color::rgb(0xff0000));
    }

    #[test]
    fn resolves_relative_units() {
        let found = style(
            "<div><h1>x",
            "div{font-size:20px} h1{margin:1em 5% 0 auto; font-size:1.5em; width:60vw}",
            "h1",
        );
        assert_eq!(found.font_size, 30.0);
        assert_eq!(found.margin.top, Size::Px(30.0));
        assert_eq!(found.margin.right, Size::Percent(0.05));
        assert_eq!(found.margin.left, Size::Auto);
        assert_eq!(found.width, Size::Px(600.0));
    }

    #[test]
    fn reads_shorthands() {
        let found = style(
            "<p>x",
            "p{font:italic bold 20px/1.5 Arial, serif; border:2px solid rgb(1, 2, 3); \
             background:url(x y.png) #eee; border-left:none}",
            "p",
        );
        assert!(found.bold && found.italic);
        assert_eq!((found.font_size, found.family), (20.0, Family::Sans));
        assert_eq!(found.line_height, LineHeight::Times(1.5));
        assert_eq!((found.border.top, found.border.left), (2.0, 0.0));
        assert_eq!(found.border_color, Some(Color::rgb(0x010203)));
        assert_eq!(found.background, Color::rgb(0xeeeeee));
    }

    #[test]
    fn shares_equal_styles() {
        let doc = fang_html::parse(&"<p>a <b>b</b>".repeat(500));
        assert!(compute(&doc, &[], VIEW).distinct() < 10);
    }

    #[test]
    fn hides_and_links() {
        assert_eq!(
            style("<style>x</style>", "", "style").display,
            Display::None
        );
        assert!(style("<a href=x>x", "", "a").underline);
        assert!(!style("<a>x", "", "a").underline);
    }
}
