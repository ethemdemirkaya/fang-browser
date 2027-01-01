//! Drawings inside a page: `<svg>` elements. Each is written out as a file of its own, with the
//! colours that the style sheets of the page give it, and then treated like a picture.

use fang_css::{Color, Display, Size, Style, Styles};
use fang_dom::{Document, Element, Namespace, NodeData, NodeId};
use fang_layout::{Rect, transform};
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

/// Longer drawings are not shown.
const MAX_LENGTH: usize = 1 << 20;
const MAX_DEPTH: usize = 64;
/// Parts from elsewhere on the page that one drawing can use.
const MAX_PARTS: usize = 200;

/// Where the elements with a name are. Drawings use parts of others by their names.
pub type Names = HashMap<Box<str>, NodeId>;

pub fn names(doc: &Document) -> Names {
    let mut out = Names::new();
    for id in doc.ids() {
        if let Some(element) = doc.element(id)
            && element.namespace == Namespace::Svg
            && let Some(name) = element.attr("id")
        {
            out.entry(name.into()).or_insert(id);
        }
    }
    out
}

/// Writes an `<svg>` element as a file. `size` is its size in device pixels, and `scale` how
/// many of them are in a CSS pixel.
pub fn write(
    doc: &Document,
    styles: &Styles,
    names: &Names,
    id: NodeId,
    size: (u32, u32),
    scale: f32,
) -> Option<String> {
    let mut writer = Writer {
        doc,
        styles,
        out: String::new(),
        inside: HashSet::new(),
        wanted: Vec::new(),
        area: Rect::default(),
    };
    writer.root(doc.element(id)?, id, size, scale)?;
    let mut parts = 0;
    writer.out += "<defs>";
    while let Some(name) = writer.wanted.pop() {
        if let Some(part) = names.get(&*name)
            && !writer.inside.contains(part)
            && parts < MAX_PARTS
        {
            parts += 1;
            writer.node(*part, 1)?;
        }
    }
    writer.out += "</defs></svg>";
    Some(writer.out)
}

struct Writer<'a> {
    doc: &'a Document,
    styles: &'a Styles,
    out: String,
    /// Elements with a name that were written.
    inside: HashSet<NodeId>,
    /// Names of elements that are used.
    wanted: Vec<Box<str>>,
    /// What percentages in `transform` refer to.
    area: Rect,
}

impl Writer<'_> {
    fn root(
        &mut self,
        svg: &Element,
        id: NodeId,
        (width, height): (u32, u32),
        scale: f32,
    ) -> Option<()> {
        let style = self.styles.get(id);
        self.inside.insert(id);
        let _ = write!(
            self.out,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" \
             xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"{width}\" height=\"{height}\""
        );
        let (width, height) = (width as f32 / scale, height as f32 / scale);
        let view = svg.attr("viewBox").map(|view| {
            let sides = view.split([' ', ',']).filter(|side| !side.is_empty());
            let mut sizes = sides.skip(2).map(|side| side.parse().unwrap_or(0.0));
            (sizes.next().unwrap_or(0.0), sizes.next().unwrap_or(0.0))
        });
        (self.area.width, self.area.height) = view.unwrap_or((width, height));
        if view.is_none() {
            self.attribute("viewBox", &format!("0 0 {width} {height}"));
        }
        // The page places the drawing as a box, and has already applied what is for boxes.
        let boxes = [
            "width", "height", "x", "y", "style", "display", "opacity", "color",
        ];
        for (name, value) in &svg.attrs {
            if !boxes.contains(&name.as_str()) {
                self.attribute(name.as_str(), value);
            }
        }
        let mut css = format!("color:{};", hex(style.color));
        for value in &style.text().vector {
            if value.own || svg.attr(value.name).is_none() {
                self.declaration(&mut css, value.name, &value.value);
            }
        }
        self.attribute("style", &css);
        self.out.push('>');
        self.children(id, 0)
    }

    fn children(&mut self, id: NodeId, depth: usize) -> Option<()> {
        for child in self.doc.children(id) {
            self.node(child, depth + 1)?;
        }
        Some(())
    }

    /// `None` if the drawing is too large.
    fn node(&mut self, id: NodeId, depth: usize) -> Option<()> {
        if self.out.len() > MAX_LENGTH {
            return None;
        }
        let NodeData::Element(element) = self.doc.data(id) else {
            return Some(());
        };
        let is_name = |name: &str| {
            name.starts_with(|c: char| c.is_ascii_alphabetic())
                && name.chars().all(|c| c.is_ascii_alphanumeric())
        };
        let name = &*element.name;
        // Style sheets count for the whole page, and elements that move others are not known here.
        let skipped = matches!(
            name,
            "script" | "style" | "title" | "desc" | "metadata" | "foreignObject" | "set"
        ) || name.starts_with("animate");
        let style = self.styles.get(id);
        if element.namespace != Namespace::Svg
            || skipped
            || !is_name(name)
            || depth > MAX_DEPTH
            || style.display == Display::None
        {
            return Some(());
        }
        if element.attr("id").is_some() {
            self.inside.insert(id);
        }
        let _ = write!(self.out, "<{name}");
        let turned = self.transform(style);
        if let Some(matrix) = &turned {
            self.attribute("transform", matrix);
        }
        for (key, value) in &element.attrs {
            let key = key.as_str();
            if matches!(key, "href" | "xlink:href") {
                if name == "a" {
                    continue;
                }
                if let Some(part) = value.trim().strip_prefix('#') {
                    self.wanted.push(part.into());
                }
            }
            if key != "style" && !(key == "transform" && turned.is_some()) {
                self.attribute(key, value);
            }
        }
        let parent = self.doc.parent(id).map(|parent| self.styles.get(parent));
        let css = self.css(element, style, parent);
        if !css.is_empty() {
            self.attribute("style", &css);
        }
        self.out.push('>');
        self.children(id, depth)?;
        let _ = write!(self.out, "</{name}>");
        Some(())
    }

    /// The transform of a style sheet. It counts instead of the attribute.
    fn transform(&self, style: &Style) -> Option<String> {
        let decor = style.decor();
        if decor.transform.is_empty() {
            return None;
        }
        // Without an origin, it is the corner of the drawing and not the middle.
        let mut area = self.area;
        if decor.origin == (Size::Auto, Size::Auto) {
            (area.width, area.height) = (0.0, 0.0);
        }
        let [a, b, c, d, e, f] = transform(style, area).0;
        Some(format!("matrix({a} {b} {c} {d} {e} {f})"))
    }

    /// What the page says about an element beyond its attributes.
    fn css(&mut self, element: &Element, style: &Style, parent: Option<&Style>) -> String {
        // The reader stops at an empty declaration.
        let own = element.attr("style").unwrap_or("").split(';');
        let mut css = String::new();
        for part in own.map(str::trim){
            // The transform is an attribute, see above.
            if part.is_empty() || part.starts_with("transform") {
                continue;
            }
            css += part;
            css.push(';');
        }
        if parent.is_none_or(|parent| parent.color != style.color) {
            let _ = write!(css, "color:{};", hex(style.color));
        }
        let above = parent.map_or(1.0, |parent| parent.opacity);
        if above > 0.0 && style.opacity != above {
            let _ = write!(css, "opacity:{};", style.opacity / above);
        }
        if style.hidden && parent.is_some_and(|parent| !parent.hidden) {
            css += "visibility:hidden;";
        }
        for value in style.text().vector.iter().filter(|value| value.own) {
            self.declaration(&mut css, value.name, &value.value);
        }
        css
    }

    fn declaration(&self, css: &mut String, name: &str, value: &str) {
        match Color::parse(value) {
            Some(color) if !name.starts_with("stroke-") => {
                let _ = write!(css, "{name}:{};", hex(color));
            }
            _ => {
                let _ = write!(css, "{name}:{};", value.replace(';', ""));
            }
        }
    }

    fn attribute(&mut self, name: &str, value: &str) {
        let known = |name: &str| {
            name.starts_with(|c: char| c.is_ascii_alphabetic())
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        };
        if !(known(name) || matches!(name, "xlink:href" | "xml:space")) || name == "xmlns" {
            return;
        }
        // Colours, masks and more can come from other elements: "url(#name)".
        for part in value.split("url(").skip(1) {
            let part = part.trim_start_matches([' ', '"', '\'']);
            if let Some(part) = part.strip_prefix('#')
                && let Some(end) = part.find(['"', '\'', ')'])
            {
                self.wanted.push(part[..end].into());
            }
        }
        let _ = write!(self.out, " {name}=\"");
        for char in value.chars() {
            match char {
                '&' => self.out += "&amp;",
                '<' => self.out += "&lt;",
                '"' => self.out += "&quot;",
                '\0'..' ' | '\u{fffe}' | '\u{ffff}' => self.out.push(' '),
                _ => self.out.push(char),
            }
        }
        self.out.push('"');
    }
}

fn hex(Color { r, g, b, a }: Color) -> String {
    format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
}
