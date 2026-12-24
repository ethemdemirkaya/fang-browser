use crate::selector::Selector;
use crate::value::{Size, Units, Viewport, length};
use std::rc::Rc;

/// Properties we understand. Everything else is dropped while parsing to save memory.
const PROPERTIES: &[&str] = &[
    "background",
    "background-color",
    "border",
    "border-bottom",
    "border-color",
    "border-left",
    "border-right",
    "border-top",
    "border-width",
    "color",
    "display",
    "font",
    "font-family",
    "font-size",
    "font-style",
    "font-weight",
    "line-height",
    "margin",
    "margin-bottom",
    "margin-left",
    "margin-right",
    "margin-top",
    "max-width",
    "opacity",
    "padding",
    "padding-bottom",
    "padding-left",
    "padding-right",
    "padding-top",
    "text-align",
    "text-decoration",
    "text-decoration-line",
    "visibility",
    "white-space",
    "width",
];

/// `@media` nesting deeper than this is ignored.
const MAX_NESTING: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Declaration {
    pub property: &'static str,
    pub value: Box<str>,
    pub important: bool,
}

#[derive(Debug)]
pub(crate) struct Rule {
    pub selector: Selector,
    pub declarations: Rc<[Declaration]>,
}

/// A parsed stylesheet with only the rules that apply to the current viewport.
#[derive(Debug, Default)]
pub struct Stylesheet {
    pub(crate) rules: Vec<Rule>,
}

impl Stylesheet {
    pub fn parse(css: &str, viewport: Viewport) -> Self {
        let css = strip_comments(css);
        let mut sheet = Self::default();
        sheet.rules(&css, viewport, 0);
        sheet
    }

    fn rules(&mut self, mut css: &str, viewport: Viewport, nesting: usize) {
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
                continue;
            }
            let body = &css[end + 1..];
            let close = find(body, b"}");
            let block = &body[..close];
            css = body.get(close + 1..).unwrap_or("");
            if let Some(rule) = prelude.strip_prefix('@') {
                let (name, query) = rule.split_at(
                    rule.find(|c: char| !c.is_ascii_alphabetic())
                        .unwrap_or(rule.len()),
                );
                if name.eq_ignore_ascii_case("media")
                    && nesting < MAX_NESTING
                    && query.split(',').any(|query| media(query, viewport))
                {
                    self.rules(block, viewport, nesting + 1);
                }
                continue;
            }
            let declarations: Rc<[Declaration]> = declarations(block).into();
            if declarations.is_empty() {
                continue;
            }
            for selector in split(prelude, b',').into_iter().filter_map(Selector::parse) {
                self.rules.push(Rule {
                    selector,
                    declarations: declarations.clone(),
                });
            }
        }
    }
}

pub(crate) fn declarations(block: &str) -> Vec<Declaration> {
    split(block, b';')
        .into_iter()
        .filter_map(|text| {
            let (name, value) = text.split_once(':')?;
            let name = name.trim();
            let property = *PROPERTIES
                .iter()
                .find(|property| property.eq_ignore_ascii_case(name))?;
            let value = value.trim();
            let (value, important) = match value.rsplit_once('!') {
                Some((value, word)) if word.trim().eq_ignore_ascii_case("important") => {
                    (value.trim_end(), true)
                }
                _ => (value, false),
            };
            Some(Declaration {
                property,
                value: value.into(),
                important,
            })
        })
        .collect()
}

fn strip_comments(css: &str) -> String {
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
fn find(text: &str, stops: &[u8]) -> usize {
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

fn split(text: &str, separator: u8) -> Vec<&str> {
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

fn media(query: &str, viewport: Viewport) -> bool {
    let query = query.trim().to_ascii_lowercase();
    let units = Units {
        em: 16.0,
        rem: 16.0,
        viewport,
    };
    query.split(" and ").all(|part| {
        let part = part.trim();
        let part = part.strip_prefix("only ").unwrap_or(part);
        let Some(feature) = part.strip_prefix('(').and_then(|p| p.strip_suffix(')')) else {
            return matches!(part, "all" | "screen" | "");
        };
        let Some((name, value)) = feature.split_once(':') else {
            return false;
        };
        let value = value.trim();
        let px = match length(value, units) {
            Some(Size::Px(px)) => px,
            _ => return name.trim() == "prefers-color-scheme" && value == "light",
        };
        match name.trim() {
            "min-width" => viewport.width >= px,
            "max-width" => viewport.width <= px,
            "min-height" => viewport.height >= px,
            "max-height" => viewport.height <= px,
            _ => false,
        }
    })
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
            "/* x } */ a, b:hover, c { color: red !important; nope: 1; font-family: 'a;b}' } d{}",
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
}
