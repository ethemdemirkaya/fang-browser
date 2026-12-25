use crate::decor::url;
use crate::font::{FontFace, add_face};
use crate::motion::{AllKeyframes, is_motion, keyframes};
use crate::selector::Selector;
use crate::value::{Size, Units, Viewport, length};
use crate::vars::{Registered, Registry};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Properties we understand, sorted for binary search. Everything else is dropped while
/// parsing to save memory.
const PROPERTIES: &[&str] = &[
    "-webkit-box-orient",
    "-webkit-line-clamp",
    "-webkit-text-fill-color",
    "align-content",
    "align-items",
    "align-self",
    "animation",
    "animation-delay",
    "animation-direction",
    "animation-duration",
    "animation-fill-mode",
    "animation-iteration-count",
    "animation-name",
    "animation-play-state",
    "animation-timing-function",
    "appearance",
    "aspect-ratio",
    "backface-visibility",
    "background",
    "background-attachment",
    "background-clip",
    "background-color",
    "background-image",
    "background-origin",
    "background-position",
    "background-position-x",
    "background-position-y",
    "background-repeat",
    "background-size",
    "border",
    "border-bottom",
    "border-bottom-color",
    "border-bottom-left-radius",
    "border-bottom-right-radius",
    "border-bottom-style",
    "border-bottom-width",
    "border-collapse",
    "border-color",
    "border-end-end-radius",
    "border-end-start-radius",
    "border-inline-end",
    "border-inline-end-color",
    "border-inline-end-style",
    "border-inline-end-width",
    "border-inline-start",
    "border-inline-start-color",
    "border-inline-start-style",
    "border-inline-start-width",
    "border-left",
    "border-left-color",
    "border-left-style",
    "border-left-width",
    "border-radius",
    "border-right",
    "border-right-color",
    "border-right-style",
    "border-right-width",
    "border-spacing",
    "border-start-end-radius",
    "border-start-start-radius",
    "border-style",
    "border-top",
    "border-top-color",
    "border-top-left-radius",
    "border-top-right-radius",
    "border-top-style",
    "border-top-width",
    "border-width",
    "bottom",
    "box-shadow",
    "box-sizing",
    "caption-side",
    "clear",
    "clip",
    "clip-path",
    "clip-rule",
    "color",
    "column-gap",
    "content",
    "direction",
    "display",
    "fill",
    "fill-opacity",
    "fill-rule",
    "filter",
    "flex",
    "flex-basis",
    "flex-direction",
    "flex-flow",
    "flex-grow",
    "flex-shrink",
    "flex-wrap",
    "float",
    "font",
    "font-family",
    "font-size",
    "font-style",
    "font-weight",
    "gap",
    "grid",
    "grid-area",
    "grid-auto-columns",
    "grid-auto-flow",
    "grid-auto-rows",
    "grid-column",
    "grid-column-end",
    "grid-column-start",
    "grid-row",
    "grid-row-end",
    "grid-row-start",
    "grid-template",
    "grid-template-areas",
    "grid-template-columns",
    "grid-template-rows",
    "height",
    "inset",
    "inset-block",
    "inset-inline",
    "inset-inline-end",
    "inset-inline-start",
    "justify-content",
    "justify-items",
    "justify-self",
    "left",
    "letter-spacing",
    "line-height",
    "list-style",
    "list-style-type",
    "margin",
    "margin-block",
    "margin-bottom",
    "margin-inline",
    "margin-inline-end",
    "margin-inline-start",
    "margin-left",
    "margin-right",
    "margin-top",
    "mask",
    "mask-clip",
    "mask-image",
    "mask-origin",
    "mask-position",
    "mask-repeat",
    "mask-size",
    "max-height",
    "max-width",
    "min-height",
    "min-width",
    "object-fit",
    "object-position",
    "opacity",
    "order",
    "outline",
    "outline-style",
    "outline-width",
    "overflow",
    "overflow-wrap",
    "overflow-x",
    "overflow-y",
    "padding",
    "padding-block",
    "padding-bottom",
    "padding-inline",
    "padding-inline-end",
    "padding-inline-start",
    "padding-left",
    "padding-right",
    "padding-top",
    "place-content",
    "place-items",
    "place-self",
    "position",
    "right",
    "rotate",
    "row-gap",
    "scale",
    "stop-color",
    "stop-opacity",
    "stroke",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-opacity",
    "stroke-width",
    "table-layout",
    "text-align",
    "text-anchor",
    "text-decoration",
    "text-decoration-color",
    "text-decoration-line",
    "text-decoration-style",
    "text-decoration-thickness",
    "text-indent",
    "text-overflow",
    "text-shadow",
    "text-transform",
    "text-underline-offset",
    "top",
    "transform",
    "transform-origin",
    "transition",
    "transition-delay",
    "transition-duration",
    "transition-property",
    "transition-timing-function",
    "translate",
    "unicode-bidi",
    "vertical-align",
    "visibility",
    "white-space",
    "width",
    "word-break",
    "word-spacing",
    "z-index",
];

/// Other names for known properties. Text always runs from top to bottom, so the sides of
/// the block axis are fixed.
const ALIASES: &[(&str, &str)] = &[
    ("-moz-animation", "animation"),
    ("-moz-appearance", "appearance"),
    ("-moz-border-radius", "border-radius"),
    ("-moz-box-shadow", "box-shadow"),
    ("-moz-box-sizing", "box-sizing"),
    ("-moz-transform", "transform"),
    ("-moz-transition", "transition"),
    ("-ms-transform", "transform"),
    ("-webkit-align-content", "align-content"),
    ("-webkit-align-items", "align-items"),
    ("-webkit-align-self", "align-self"),
    ("-webkit-animation", "animation"),
    ("-webkit-animation-delay", "animation-delay"),
    ("-webkit-animation-direction", "animation-direction"),
    ("-webkit-animation-duration", "animation-duration"),
    ("-webkit-animation-fill-mode", "animation-fill-mode"),
    (
        "-webkit-animation-iteration-count",
        "animation-iteration-count",
    ),
    ("-webkit-animation-name", "animation-name"),
    ("-webkit-animation-play-state", "animation-play-state"),
    (
        "-webkit-animation-timing-function",
        "animation-timing-function",
    ),
    ("-webkit-appearance", "appearance"),
    ("-webkit-backface-visibility", "backface-visibility"),
    ("-webkit-background-clip", "background-clip"),
    ("-webkit-background-origin", "background-origin"),
    ("-webkit-background-size", "background-size"),
    (
        "-webkit-border-bottom-left-radius",
        "border-bottom-left-radius",
    ),
    (
        "-webkit-border-bottom-right-radius",
        "border-bottom-right-radius",
    ),
    ("-webkit-border-radius", "border-radius"),
    ("-webkit-border-top-left-radius", "border-top-left-radius"),
    ("-webkit-border-top-right-radius", "border-top-right-radius"),
    ("-webkit-box-shadow", "box-shadow"),
    ("-webkit-box-sizing", "box-sizing"),
    ("-webkit-filter", "filter"),
    ("-webkit-flex", "flex"),
    ("-webkit-flex-basis", "flex-basis"),
    ("-webkit-flex-direction", "flex-direction"),
    ("-webkit-flex-flow", "flex-flow"),
    ("-webkit-flex-grow", "flex-grow"),
    ("-webkit-flex-shrink", "flex-shrink"),
    ("-webkit-flex-wrap", "flex-wrap"),
    ("-webkit-justify-content", "justify-content"),
    ("-webkit-mask", "mask"),
    ("-webkit-mask-clip", "mask-clip"),
    ("-webkit-mask-image", "mask-image"),
    ("-webkit-mask-origin", "mask-origin"),
    ("-webkit-mask-position", "mask-position"),
    ("-webkit-mask-repeat", "mask-repeat"),
    ("-webkit-mask-size", "mask-size"),
    ("-webkit-order", "order"),
    ("-webkit-transform", "transform"),
    ("-webkit-transform-origin", "transform-origin"),
    ("-webkit-transition", "transition"),
    ("-webkit-transition-delay", "transition-delay"),
    ("-webkit-transition-duration", "transition-duration"),
    ("-webkit-transition-property", "transition-property"),
    (
        "-webkit-transition-timing-function",
        "transition-timing-function",
    ),
    ("block-size", "height"),
    ("grid-column-gap", "column-gap"),
    ("grid-gap", "gap"),
    ("grid-row-gap", "row-gap"),
    ("inline-size", "width"),
    ("inset-block-end", "bottom"),
    ("inset-block-start", "top"),
    ("margin-block-end", "margin-bottom"),
    ("margin-block-start", "margin-top"),
    ("max-block-size", "max-height"),
    ("max-inline-size", "max-width"),
    ("min-block-size", "min-height"),
    ("min-inline-size", "min-width"),
    ("padding-block-end", "padding-bottom"),
    ("padding-block-start", "padding-top"),
    ("word-wrap", "overflow-wrap"),
];

/// The person wants little movement.
static CALM: AtomicBool = AtomicBool::new(false);

/// Tells pages that the person has turned off animations.
pub fn prefer_reduced_motion(reduced: bool) {
    CALM.store(reduced, Ordering::Relaxed);
}

/// `@media` nesting deeper than this is ignored.
const MAX_NESTING: usize = 16;
/// Rules in more layers than this belong to the last one.
const MAX_LAYERS: usize = 1000;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Property {
    Known(&'static str),
    /// A name that starts with `--`.
    Custom(Box<str>),
}

impl Property {
    pub fn parse(name: &str) -> Option<Self> {
        // The names of custom properties are case sensitive.
        if name.starts_with("--") {
            return Some(Self::Custom(name.into()));
        }
        let name = name.to_ascii_lowercase();
        let name = match ALIASES.binary_search_by_key(&name.as_str(), |(alias, _)| alias) {
            Ok(at) => ALIASES[at].1,
            Err(_) => &name,
        };
        let at = PROPERTIES.binary_search(&name).ok()?;
        Some(Self::Known(PROPERTIES[at]))
    }

    pub fn is(&self, name: &str) -> bool {
        matches!(self, Self::Known(own) if *own == name)
    }

    /// Whether it says how something moves.
    pub fn is_motion(&self) -> bool {
        matches!(self, Self::Known(name) if is_motion(name))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Declaration {
    pub property: Property,
    pub value: Box<str>,
    pub important: bool,
}

#[derive(Debug)]
pub(crate) struct Rule {
    pub selector: Selector,
    pub declarations: Rc<[Declaration]>,
    /// Place in [`Stylesheet::layers`], plus one. 0 is outside all layers.
    pub layer: u16,
}

/// A parsed stylesheet with only the rules that apply to the current viewport.
#[derive(Debug, Default)]
pub struct Stylesheet {
    pub(crate) rules: Vec<Rule>,
    faces: Vec<FontFace>,
    /// Custom properties from `@property`.
    pub(crate) registry: Registry,
    /// Full names of the layers, such as "base.links", in the order they were first seen.
    pub(crate) layers: Vec<Box<str>>,
    pub(crate) keyframes: AllKeyframes,
}

/// Where a list of rules stands.
#[derive(Clone, Copy, Default)]
struct Place {
    nesting: usize,
    layer: u16,
}

impl Stylesheet {
    pub fn parse(css: &str, viewport: Viewport) -> Self {
        Self::parse_from(css, viewport, &|_| None)
    }

    /// Like [`Stylesheet::parse`], with a function that completes the addresses of pictures,
    /// which are relative to the sheet.
    pub fn parse_from(css: &str, viewport: Viewport, join: Join) -> Self {
        let css = strip_comments(css);
        let mut sheet = Self::default();
        sheet.rules(&css, viewport, join, Place::default());
        sheet
    }

    /// Fonts that the sheet defines with `@font-face`.
    pub fn faces(&self) -> &[FontFace] {
        &self.faces
    }

    /// Finds or adds a layer inside another one.
    fn layer(&mut self, name: &str, parent: u16) -> u16 {
        let mut name = name.trim().to_owned();
        if name.is_empty() {
            // Every layer without a name is one of its own.
            name = format!("?{}", self.layers.len());
        }
        if let Some(parent) = usize::from(parent).checked_sub(1) {
            name = format!("{}.{name}", self.layers[parent]);
        }
        let at = self.layers.iter().position(|layer| **layer == *name);
        let at = at.unwrap_or_else(|| {
            if self.layers.len() < MAX_LAYERS && name.len() < 1024 {
                self.layers.push(name.into());
            }
            self.layers.len() - 1
        });
        at as u16 + 1
    }

    fn register(&mut self, name: &str, block: &str) {
        let mut known = Registered::default();
        for (key, value) in split(block, b';').iter().filter_map(|d| d.split_once(':')) {
            match key.trim() {
                "inherits" => known.inherits = value.trim() == "true",
                "initial-value" => known.initial = Some(value.trim().into()),
                _ => {}
            }
        }
        if name.starts_with("--") {
            self.registry.insert(name.into(), known);
        }
    }

    fn rules(&mut self, mut css: &str, viewport: Viewport, join: Join, place: Place) {
        loop {
            css = css.trim_start();
            css = css
                .strip_prefix("<!--")
                .or_else(|| css.strip_prefix("-->"))
                .unwrap_or(css);
            if css.is_empty() {
                return;
            }
            let end = find(css, b"{;");
            let prelude = css[..end].trim();
            if !css[end..].starts_with('{') {
                // An at-rule without a block, such as @import, or the end of the input.
                css = css.get(end + 1..).unwrap_or("");
                if let Some(names) = prelude.strip_prefix("@layer") {
                    for name in names.split(',') {
                        self.layer(name, place.layer);
                    }
                }
                continue;
            }
            let body = &css[end + 1..];
            let close = find(body, b"}");
            let block = &body[..close];
            css = body.get(close + 1..).unwrap_or("");
            if let Some(rule) = prelude.strip_prefix('@') {
                let (name, query) = rule.split_at(
                    rule.find(|c: char| !(c.is_ascii_alphabetic() || c == '-'))
                        .unwrap_or(rule.len()),
                );
                let mut inside = Place {
                    nesting: place.nesting + 1,
                    ..place
                };
                let applies = match name.to_ascii_lowercase().as_str() {
                    "font-face" => {
                        add_face(&mut self.faces, block);
                        false
                    }
                    "property" => {
                        self.register(query.trim(), block);
                        false
                    }
                    "keyframes" | "-webkit-keyframes" => {
                        let name = query.trim().trim_matches(['"', '\'']);
                        let frames = keyframes(block, |block| completed(block, join));
                        self.keyframes.insert(name.into(), frames);
                        false
                    }
                    "media" => media_list(query, viewport),
                    "supports" => supports(query, 0),
                    "layer" => {
                        inside.layer = self.layer(query, place.layer);
                        true
                    }
                    _ => false,
                };
                if applies && place.nesting < MAX_NESTING {
                    self.rules(block, viewport, join, inside);
                }
                continue;
            }
            let declarations: Rc<[Declaration]> = completed(block, join).into();
            if declarations.is_empty() {
                continue;
            }
            for selector in split(prelude, b',').into_iter().filter_map(Selector::parse) {
                self.rules.push(Rule {
                    selector,
                    declarations: declarations.clone(),
                    layer: place.layer,
                });
            }
        }
    }
}

/// An `@import` at the start of a style sheet.
#[derive(Debug, PartialEq, Eq)]
pub struct Import {
    pub url: String,
    /// At-rules that the imported rules belong in, such as `@media print`.
    pub inside: Vec<String>,
}

/// The sheets that this one builds on.
pub fn imports(mut css: &str) -> Vec<Import> {
    let mut out = Vec::new();
    loop {
        css = css.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
        if let Some(comment) = css.strip_prefix("/*") {
            let end = comment.find("*/").map_or(comment.len(), |end| end + 2);
            css = &comment[end..];
            continue;
        }
        let end = find(css, b"{;");
        let rule = css[..end].trim();
        // They only count before all other rules.
        let first = ["@import", "@charset", "@layer"].into_iter();
        let Some(name) = first.into_iter().find(|name| rule.starts_with(name)) else {
            return out;
        };
        if css[end..].starts_with('{') {
            return out;
        }
        css = css.get(end + 1..).unwrap_or("");
        if name == "@import" {
            out.extend(import(rule[name.len()..].trim()));
        }
    }
}

fn import(text: &str) -> Option<Import> {
    let end = find(text, b" \t\r\n");
    let (first, mut rest) = text.split_at(end);
    let quoted = || first.strip_prefix(['"', '\''])?.strip_suffix(['"', '\'']);
    let address = url(first).map(|url| url.to_string());
    let url = address.or_else(|| quoted().map(str::to_owned))?;
    let mut inside = Vec::new();
    rest = rest.trim();
    for name in ["layer", "supports"] {
        let Some(tail) = rest.strip_prefix(name) else {
            continue;
        };
        if let Some(body) = tail.strip_prefix('(') {
            let end = find(body, b")");
            let body_text = &body[..end];
            rest = body.get(end + 1..).unwrap_or("").trim_start();
            inside.push(match name {
                "layer" => format!("@layer {body_text}"),
                _ => format!("@supports ({body_text})"),
            });
        } else if name == "layer" && (tail.is_empty() || tail.starts_with(' ')) {
            rest = tail.trim_start();
            inside.push("@layer".into());
        }
    }
    if !rest.is_empty() {
        inside.push(format!("@media {rest}"));
    }
    Some(Import { url, inside })
}

/// Completes an address, or leaves it as it is.
pub type Join<'a> = &'a dyn Fn(&str) -> Option<String>;

/// A value with complete addresses, if it has any.
fn complete(value: &str, join: Join) -> Option<String> {
    let start = value.find("url(")?;
    let mut out = value[..start].to_owned();
    let mut rest = &value[start..];
    while let Some(start) = rest.find("url(") {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = 4 + find(&rest[4..], b")");
        let whole = &rest[..(end + 1).min(rest.len())];
        let address = url(whole).filter(|url| !url.starts_with(['#']) && !url.contains("data:"));
        match address.and_then(join) {
            Some(address) => {
                out.push_str("url(\"");
                out.push_str(&address);
                out.push_str("\")");
            }
            None => out.push_str(whole),
        }
        rest = &rest[whole.len()..];
    }
    out.push_str(rest);
    Some(out)
}

/// Declarations with complete addresses.
fn completed(block: &str, join: Join) -> Vec<Declaration> {
    let mut declarations = declarations(block);
    for declaration in &mut declarations {
        if let Some(value) = complete(&declaration.value, join) {
            declaration.value = value.into();
        }
    }
    declarations
}

pub(crate) fn declarations(block: &str) -> Vec<Declaration> {
    split(block, b';')
        .into_iter()
        .filter_map(|text| {
            let (name, value) = text.split_once(':')?;
            let name = name.trim();
            let property = Property::parse(name)?;
            let value = value.trim();
            let (value, important) = important(value);
            Some(Declaration {
                property,
                value: value.into(),
                important,
            })
        })
        .collect()
}

/// Splits `!important` from a value.
pub(crate) fn important(value: &str) -> (&str, bool) {
    match value.rsplit_once('!') {
        Some((value, word)) if word.trim().eq_ignore_ascii_case("important") => {
            (value.trim_end(), true)
        }
        _ => (value, false),
    }
}

pub(crate) fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        rest = match rest[start + 2..].find("*/") {
            Some(end) => &rest[start + end + 4..],
            None => "",
        };
    }
    out.push_str(rest);
    out
}

/// Position of the first byte from `stops` outside strings and brackets, or the length.
pub(crate) fn find(text: &str, stops: &[u8]) -> usize {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        if depth == 0 && stops.contains(&byte) {
            return at;
        }
        match byte {
            b'\\' => at += 1,
            b'"' | b'\'' => {
                at += 1;
                while at < bytes.len() && bytes[at] != byte && bytes[at] != b'\n' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        at += 1;
    }
    text.len()
}

pub(crate) fn split(text: &str, separator: u8) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    loop {
        let end = find(rest, &[separator]);
        out.push(&rest[..end]);
        match rest.get(end + 1..) {
            Some(next) => rest = next,
            None => return out,
        }
    }
}

pub(crate) fn media_list(list: &str, viewport: Viewport) -> bool {
    list.split(',').any(|query| media(query, viewport))
}

fn media(query: &str, viewport: Viewport) -> bool {
    let query = query.trim().to_ascii_lowercase();
    if let Some(query) = query.strip_prefix("not ") {
        return !media(query, viewport);
    }
    // Some pages forget the spaces, as in "(a)and (b)".
    let query = query.replace(")and", ") and").replace("and(", "and (");
    query.split(" and ").all(|part| {
        let part = part.trim();
        let part = part.strip_prefix("only ").unwrap_or(part);
        match part.strip_prefix('(').and_then(|p| p.strip_suffix(')')) {
            Some(feature) => media_feature(feature, viewport).unwrap_or(false),
            None => matches!(part, "all" | "screen" | ""),
        }
    })
}

fn media_feature(feature: &str, viewport: Viewport) -> Option<bool> {
    let px = |text: &str| {
        let units = Units {
            em: 16.0,
            rem: 16.0,
            viewport,
        };
        length(text, units).and_then(Size::px)
    };
    if let Some((name, value)) = feature.split_once(':') {
        let value = value.trim();
        return Some(match name.trim() {
            "min-width" => viewport.width >= px(value)?,
            "max-width" => viewport.width <= px(value)?,
            "min-height" => viewport.height >= px(value)?,
            "max-height" => viewport.height <= px(value)?,
            "orientation" => (value == "portrait") == (viewport.height >= viewport.width),
            "prefers-color-scheme" => value == "light",
            "prefers-reduced-motion" => (value == "reduce") == CALM.load(Ordering::Relaxed),
            "hover" | "any-hover" => value == "hover",
            "pointer" | "any-pointer" => value == "fine",
            _ => false,
        });
    }
    // "width >= 600px" or "400px <= width < 900px".
    let compare = |left: &str, sign: &str, right: &str| {
        let side = |text: &str| match text.trim() {
            "width" => Some(viewport.width),
            "height" => Some(viewport.height),
            text => px(text),
        };
        let (left, right) = (side(left)?, side(right)?);
        Some(match sign {
            "<" => left < right,
            "<=" => left <= right,
            ">" => left > right,
            ">=" => left >= right,
            _ => left == right,
        })
    };
    let is_sign = |c: char| matches!(c, '<' | '>' | '=');
    let mut rest = feature;
    let mut result = None;
    while let Some(start) = rest.find(is_sign) {
        let (left, tail) = rest.split_at(start);
        let (sign, tail) = tail.split_at(tail.find(|c| !is_sign(c))?);
        let right = &tail[..tail.find(is_sign).unwrap_or(tail.len())];
        result = Some(result.unwrap_or(true) && compare(left, sign, right)?);
        rest = tail;
    }
    result
}

/// Evaluates the condition of `@supports`.
fn supports(mut text: &str, nesting: usize) -> bool {
    if nesting > MAX_NESTING {
        return false;
    }
    text = text.trim();
    let word = |text: &str| {
        let end = text.find(|c: char| !c.is_ascii_alphabetic());
        text[..end.unwrap_or(text.len())].to_ascii_lowercase()
    };
    if word(text) == "not" {
        return !supports(&text[3..], nesting + 1);
    }
    let mut result = None;
    loop {
        let name = word(text);
        text = text[name.len()..].trim_start();
        if name == "and" && result == Some(false) || name == "or" && result == Some(true) {
            return result == Some(true);
        }
        // "and" and "or" stand between two conditions; "selector" is a function.
        if matches!(name.as_str(), "and" | "or") {
            continue;
        }
        let Some(inner) = text.strip_prefix('(') else {
            return result.unwrap_or(false);
        };
        let end = find(inner, b")");
        text = inner.get(end + 1..).unwrap_or("").trim_start();
        let inner = inner[..end].trim();
        result = Some(if name == "selector" {
            Selector::parse(inner).is_some()
        } else if inner.starts_with('(') || word(inner) == "not" {
            supports(inner, nesting + 1)
        } else {
            name.is_empty()
                && inner
                    .split_once(':')
                    .is_some_and(|(name, _)| Property::parse(name.trim()).is_some())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: Viewport = Viewport {
        width: 800.0,
        height: 600.0,
    };

    fn count(css: &str) -> usize {
        Stylesheet::parse(css, VIEW).rules.len()
    }

    #[test]
    fn parses_rules() {
        let sheet = Stylesheet::parse(
            "/* x } */ a, b:nope, c { color: red !important; nope: 1; font-family: 'a;b}' } d{}",
            VIEW,
        );
        assert_eq!(sheet.rules.len(), 2);
        let declarations = &sheet.rules[0].declarations;
        assert_eq!(declarations.len(), 2);
        assert!(declarations[0].important);
        assert_eq!(&*declarations[1].value, "'a;b}'");
    }

    #[test]
    fn applies_media_queries() {
        assert_eq!(count("@media (max-width: 900px) { a { color: red } }"), 1);
        assert_eq!(count("@media (max-width: 700px) { a { color: red } }"), 0);
        assert_eq!(
            count("@media screen and (min-width:5px)and (max-width:900px){a{color:red}}"),
            1
        );
        assert_eq!(
            count("@media print, screen and (min-width:50em){a{color:red}}"),
            1
        );
        assert_eq!(
            count("@media print { a { color: red } } b { color: red }"),
            1
        );
        assert_eq!(
            count("@import 'x'; @font-face { font-family: x } a{color:red}"),
            1
        );
        let faces = |css: &str| Stylesheet::parse(css, VIEW).faces().len();
        let rule = "@font-face { font-family: x; src: url(y) }";
        assert_eq!(faces(&format!("{rule} @media print {{ {rule} }}")), 1);
    }

    #[test]
    fn checks_support_and_ranges() {
        for (rule, expected) in [
            ("@supports (display: grid)", 1),
            ("@supports (nope: x)", 0),
            ("@supports not (nope: x)", 1),
            ("@supports not ((nope: x) or (color: red))", 0),
            ("@supports (color:red) and (nope:x)", 0),
            ("@supports selector(a:hover)", 1),
            ("@supports ((", 0),
            ("@layer base", 1),
            ("@media (width >= 600px)", 1),
            ("@media (900px < width <= 1000px)", 0),
            ("@media not print", 1),
            ("@media (max-width: calc(640px - 1px))", 0),
            ("@media (ğ < 5px)", 0),
        ] {
            assert_eq!(
                count(&format!("{rule}{{a{{color:red}}}}")),
                expected,
                "{rule}"
            );
        }
    }

    #[test]
    fn finds_every_property() {
        assert!(PROPERTIES.is_sorted());
        assert!(ALIASES.is_sorted());
        for (alias, name) in ALIASES {
            assert_eq!(Property::parse(alias), Some(Property::Known(name)));
        }
        assert_eq!(
            Property::parse("--Ab"),
            Some(Property::Custom("--Ab".into()))
        );
    }

    #[test]
    fn broken_input_never_panics() {
        for css in [
            "a",
            "a{",
            "a{color",
            "a{color:",
            "}",
            "@",
            "@media",
            "@media{",
            "/*",
            "a{b:'",
            "a\\",
            "a{color:red\\",
            "ğ{ü:ş}",
            "'",
            "a{color:red}}b{color:red}",
            "\\ğ{",
        ] {
            count(css);
        }
        count(&"@media screen{".repeat(10_000));
    }
    #[test]
    fn completes_addresses_of_pictures() {
        let join = |url: &str| (url != "bad").then(|| format!("https://a.test/{url}"));
        let css = "p{background:url(x.png) red;-webkit-mask-image:url('y.svg')}";
        let sheet = Stylesheet::parse_from(css, VIEW, &join);
        let values: Vec<_> = sheet.rules[0]
            .declarations
            .iter()
            .map(|d| &*d.value)
            .collect();
        assert!(values[0].contains("https://a.test/x.png") && values[0].contains("red"));
        assert!(values[1].contains("https://a.test/y.svg"));
    }

    #[test]
    fn finds_imports() {
        let css = "/* a; */@charset 'x'; @import url(a.css); @import \"b.css\" print;\
                   @import 'c.css' layer(base) supports(display:grid) screen;p{} @import 'd';";
        let found = imports(css);
        let urls: Vec<_> = found.iter().map(|import| &*import.url).collect();
        assert_eq!(urls, ["a.css", "b.css", "c.css"]);
        assert_eq!(found[1].inside, ["@media print"]);
        assert_eq!(
            found[2].inside,
            ["@layer base", "@supports (display:grid)", "@media screen"]
        );
        assert!(imports("@import").is_empty() && imports("/*").is_empty());
    }

    #[test]
    fn limits_layers() {
        let css: String = (0..70_000).map(|n| format!("@layer l{n};")).collect();
        let sheet = Stylesheet::parse(&(css + "@layer x{a{color:red}}"), VIEW);
        assert_eq!(sheet.layers.len(), MAX_LAYERS);
        assert_eq!(usize::from(sheet.rules[0].layer), MAX_LAYERS);
    }
}
