//! Old HTML attributes that change the look of a page, such as `bgcolor`. They count as
//! rules that are weaker than every rule of the page but stronger than the built-in ones.

use crate::parser::{Declaration, Property};
use crate::value::Color;
use crate::vector;
use fang_dom::{Document, Element, Namespace, NodeData, NodeId};

/// Nodes that are searched for the first letter of a text.
const MAX_SEARCH: usize = 1000;

#[derive(Default)]
struct Hints(Vec<Declaration>);

impl Hints {
    fn add(&mut self, property: &'static str, value: impl Into<Box<str>>) {
        self.0.push(Declaration {
            property: Property::Known(property),
            value: value.into(),
            important: false,
        });
    }

    fn color(&mut self, property: &'static str, value: Option<&str>) {
        if let Some(Color { r, g, b, .. }) = value.and_then(Color::legacy) {
            self.add(property, format!("#{r:02x}{g:02x}{b:02x}"));
        }
    }

    fn size(&mut self, property: &'static str, value: Option<&str>) {
        if let Some(size) = value.and_then(dimension) {
            self.add(property, size);
        }
    }

    /// `align` on a block moves its text and its child blocks.
    fn align(&mut self, value: Option<&str>) {
        let value = match value.map(str::to_ascii_lowercase).as_deref() {
            Some("center" | "middle") => "-webkit-center",
            Some("right") => "-webkit-right",
            Some("left" | "justify") => "-webkit-left",
            _ => return,
        };
        self.add("text-align", value);
    }

    fn valign(&mut self, value: Option<&str>) {
        if let Some(value) = value {
            self.add("vertical-align", value.to_ascii_lowercase());
        }
    }
}

/// Reads `100`, `100px` or `85%`. Anything after the number is ignored.
fn dimension(text: &str) -> Option<String> {
    let text = text.trim();
    let end = text
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(text.len());
    let number: f32 = text[..end].parse().ok()?;
    let unit = if text[end..].starts_with('%') {
        "%"
    } else {
        "px"
    };
    Some(format!("{number}{unit}"))
}

/// The table that a cell belongs to.
fn table(doc: &Document, cell: NodeId) -> Option<&Element> {
    std::iter::successors(doc.parent(cell), |id| doc.parent(*id))
        .take(3)
        .filter_map(|id| doc.element(id))
        .find(|element| &*element.name == "table")
}

fn table_border(table: &Element) -> Option<String> {
    let value = table.attr("border")?;
    Some(dimension(value).unwrap_or_else(|| "1px".into())).filter(|width| width != "0px")
}

/// Direction of the first letter inside an element, for `dir=auto`.
fn text_direction(doc: &Document, id: NodeId) -> &'static str {
    // Hebrew, Arabic and their neighbours.
    let is_rtl = |c: char| {
        matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}'
            | '\u{10800}'..='\u{10fff}' | '\u{1e800}'..='\u{1efff}')
    };
    let mut open = vec![id];
    for _ in 0..MAX_SEARCH {
        let Some(id) = open.pop() else {
            break;
        };
        match doc.data(id) {
            NodeData::Text(text) => {
                if let Some(first) = text.chars().find(|c| c.is_alphabetic()) {
                    return if is_rtl(first) { "rtl" } else { "ltr" };
                }
            }
            NodeData::Element(element) if !matches!(&*element.name, "script" | "style") => {
                let start = open.len();
                open.extend(doc.children(id));
                open[start..].reverse();
            }
            _ => {}
        }
    }
    "ltr"
}

pub(crate) fn hints(doc: &Document, id: NodeId, element: &Element) -> Vec<Declaration> {
    let mut out = Hints::default();
    // Most elements have no attributes at all, but cells depend on their table.
    let cell = matches!(&*element.name, "td" | "th");
    let attr = |name| element.attr(name);
    let auto = &*element.name == "bdi" && attr("dir").is_none();
    if element.attrs.is_empty() && !cell && !auto {
        return out.0;
    }
    if element.namespace == Namespace::Svg {
        // The others are read by the painter of the drawing.
        for (name, value) in element
            .attrs
            .iter()
            .filter(|(_, value)| value.contains("var("))
        {
            if let Some(name) = vector::name(name) {
                out.add(name, &**value);
            }
        }
    }
    if let Some(lang) = attr("lang").or_else(|| attr("xml:lang")) {
        out.add("lang", lang);
    }
    let direction = match attr("dir").map(str::to_ascii_lowercase).as_deref() {
        Some("ltr") => Some("ltr"),
        Some("rtl") => Some("rtl"),
        dir if auto || dir == Some("auto") => Some(text_direction(doc, id)),
        _ => None,
    };
    if let Some(direction) = direction {
        out.add("direction", direction);
        let kind = match &*element.name {
            "bdo" => "isolate-override",
            _ => "isolate",
        };
        out.add("unicode-bidi", kind);
    }
    match &*element.name {
        "body" => {
            out.color("background-color", attr("bgcolor"));
            out.color("color", attr("text"));
        }
        "font" => {
            out.color("color", attr("color"));
            if let Some(face) = attr("face") {
                out.add("font-family", face);
            }
            if let Some(size) = attr("size") {
                let size = size.trim();
                let number: i32 = size.trim_start_matches('+').parse().unwrap_or(3);
                let relative = size.starts_with(['+', '-']);
                let step = number.saturating_add(if relative { 3 } else { 0 });
                const SIZES: [&str; 7] = [
                    "x-small",
                    "small",
                    "medium",
                    "large",
                    "x-large",
                    "xx-large",
                    "xxx-large",
                ];
                out.add("font-size", SIZES[step.clamp(1, 7) as usize - 1]);
            }
        }
        "table" => {
            out.size("width", attr("width"));
            out.size("height", attr("height"));
            out.color("background-color", attr("bgcolor"));
            out.size("border-spacing", attr("cellspacing"));
            if let Some(width) = table_border(element) {
                out.add("border", format!("{width} solid gray"));
            }
            out.color("border-color", attr("bordercolor"));
            match attr("align").map(str::to_ascii_lowercase).as_deref() {
                Some("center") => {
                    out.add("margin-left", "auto");
                    out.add("margin-right", "auto");
                }
                Some("left") => out.add("float", "left"),
                Some("right") => out.add("float", "right"),
                _ => {}
            }
        }
        "caption" => {
            if attr("align").is_some_and(|align| align.eq_ignore_ascii_case("bottom")) {
                out.add("caption-side", "bottom");
            }
        }
        "td" | "th" | "tr" | "thead" | "tbody" | "tfoot" | "col" | "colgroup" => {
            if cell && let Some(table) = table(doc, id) {
                out.size("padding", table.attr("cellpadding"));
                if table_border(table).is_some() {
                    out.add("border", "1px solid gray");
                }
            }
            out.size("width", attr("width"));
            out.size("height", attr("height"));
            out.color("background-color", attr("bgcolor"));
            out.align(attr("align"));
            out.valign(attr("valign"));
            if attr("nowrap").is_some() {
                out.add("white-space", "nowrap");
            }
        }
        // Numbers are pixels here, and all units are known.
        "svg" => {
            for name in ["width", "height"] {
                if let Some(value) = attr(name) {
                    let value = value.trim();
                    let unit = if value.parse::<f32>().is_ok() {
                        "px"
                    } else {
                        ""
                    };
                    out.add(name, format!("{value}{unit}"));
                }
            }
        }
        "img" | "video" | "iframe" | "object" | "embed" | "canvas" => {
            out.size("width", attr("width"));
            out.size("height", attr("height"));
            out.size("margin-inline", attr("hspace"));
            out.size("margin-block", attr("vspace"));
            if let Some(width) = attr("border").and_then(dimension) {
                out.add("border", format!("{width} solid"));
            }
            match attr("align").map(str::to_ascii_lowercase).as_deref() {
                Some("left") => out.add("float", "left"),
                Some("right") => out.add("float", "right"),
                align => out.valign(align),
            }
        }
        "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => out.align(attr("align")),
        "br" => {
            if let Some(clear) = attr("clear") {
                let clear = clear.to_ascii_lowercase();
                out.add("clear", if clear == "all" { "both".into() } else { clear });
            }
        }
        "hr" => {
            out.size("width", attr("width"));
            out.size("border-top-width", attr("size"));
            out.color("border-color", attr("color"));
        }
        "ul" | "ol" | "li" => {
            let kind = match attr("type") {
                Some("1") => "decimal",
                Some("a") => "lower-alpha",
                Some("A") => "upper-alpha",
                Some("i") => "lower-roman",
                Some("I") => "upper-roman",
                Some("disc") => "disc",
                Some("circle") => "circle",
                Some("square") => "square",
                _ => return out.0,
            };
            out.add("list-style-type", kind);
        }
        _ => {}
    }
    out.0
}
