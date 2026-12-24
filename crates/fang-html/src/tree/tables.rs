//! Fixed tables of the tree construction rules.

use fang_dom::{Attribute, Element, Name, Namespace, QuirksMode};

/// Properties of an open element, computed once when it is opened.
pub mod flag {
    pub const SPECIAL: u16 = 1;
    /// Ends the search for an open element "in scope".
    pub const SCOPE: u16 = 1 << 1;
    pub const LIST_SCOPE: u16 = 1 << 2;
    pub const BUTTON_SCOPE: u16 = 1 << 3;
    pub const TABLE_SCOPE: u16 = 1 << 4;
    /// Its end tag is often left out.
    pub const IMPLIED_END: u16 = 1 << 5;
    /// Like `IMPLIED_END`, for the end of a template.
    pub const IMPLIED_END_ALL: u16 = 1 << 6;
    /// Content that does not belong directly in this table part moves out of the table.
    pub const FOSTER: u16 = 1 << 7;
    /// Text and most tags in this foreign element are HTML.
    pub const MATH_TEXT: u16 = 1 << 8;
    pub const HTML_POINT: u16 = 1 << 9;
}

pub fn flags(element: &Element) -> u16 {
    use flag::*;
    let in_all_scopes = SCOPE | LIST_SCOPE | BUTTON_SCOPE;
    match (element.namespace, &*element.name) {
        (Namespace::Html, name) => match name {
            "html" | "table" => {
                let foster = if name == "table" { FOSTER } else { 0 };
                SPECIAL | in_all_scopes | TABLE_SCOPE | foster
            }
            "template" => SPECIAL | in_all_scopes | TABLE_SCOPE,
            "applet" | "marquee" | "object" | "select" => SPECIAL | in_all_scopes,
            "caption" | "td" | "th" => SPECIAL | in_all_scopes | IMPLIED_END_ALL,
            "ol" | "ul" => SPECIAL | LIST_SCOPE,
            "button" => SPECIAL | BUTTON_SCOPE,
            "tbody" | "tfoot" | "thead" | "tr" => SPECIAL | IMPLIED_END_ALL | FOSTER,
            "colgroup" => SPECIAL | IMPLIED_END_ALL,
            "dd" | "dt" | "li" | "p" => SPECIAL | IMPLIED_END | IMPLIED_END_ALL,
            "optgroup" | "option" | "rb" | "rp" | "rt" | "rtc" => IMPLIED_END | IMPLIED_END_ALL,
            "address" | "area" | "article" | "aside" | "base" | "basefont" | "bgsound"
            | "blockquote" | "body" | "br" | "center" | "col" | "details" | "dir" | "div"
            | "dl" | "embed" | "fieldset" | "figcaption" | "figure" | "footer" | "form"
            | "frame" | "frameset" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "head"
            | "header" | "hgroup" | "hr" | "iframe" | "img" | "input" | "keygen" | "link"
            | "listing" | "main" | "menu" | "meta" | "nav" | "noembed" | "noframes"
            | "noscript" | "param" | "plaintext" | "pre" | "script" | "search" | "section"
            | "source" | "style" | "summary" | "textarea" | "title" | "track" | "wbr" | "xmp" => {
                SPECIAL
            }
            _ => 0,
        },
        (Namespace::MathMl, "mi" | "mo" | "mn" | "ms" | "mtext") => {
            SPECIAL | in_all_scopes | MATH_TEXT
        }
        (Namespace::MathMl, "annotation-xml") => {
            let html = element.attr("encoding").is_some_and(|encoding| {
                ["text/html", "application/xhtml+xml"]
                    .iter()
                    .any(|html| encoding.eq_ignore_ascii_case(html))
            });
            SPECIAL | in_all_scopes | if html { HTML_POINT } else { 0 }
        }
        (Namespace::Svg, "foreignObject" | "desc" | "title") => {
            SPECIAL | in_all_scopes | HTML_POINT
        }
        _ => 0,
    }
}

/// Start tags that end SVG or MathML content, because they are clearly HTML.
pub fn leaves_foreign(name: &str, attrs: &[Attribute]) -> bool {
    match name {
        "font" => attrs
            .iter()
            .any(|(name, _)| matches!(&**name, "color" | "face" | "size")),
        "b" | "big" | "blockquote" | "body" | "br" | "center" | "code" | "dd" | "div" | "dl"
        | "dt" | "em" | "embed" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "head" | "hr" | "i"
        | "img" | "li" | "listing" | "menu" | "meta" | "nobr" | "ol" | "p" | "pre" | "ruby"
        | "s" | "small" | "span" | "strong" | "strike" | "sub" | "sup" | "table" | "tt" | "u"
        | "ul" | "var" => true,
        _ => false,
    }
}

/// The tokenizer makes names lower case, but some SVG names have capital letters.
pub fn svg_tag(name: &str) -> &str {
    with_capitals(SVG_TAGS, name).unwrap_or(name)
}

/// Gives attributes of a foreign element their right case and namespace.
pub fn adjust_attributes(namespace: Namespace, attrs: &mut [Attribute]) {
    for (name, _) in attrs {
        let fixed = match namespace {
            Namespace::Svg => with_capitals(SVG_ATTRS, name),
            Namespace::MathMl if *name == "definitionurl" => Some("definitionURL"),
            _ => None,
        };
        if let Some(new) = fixed.map(Name::from).or_else(|| Name::namespaced(name)) {
            *name = new;
        }
    }
}

fn with_capitals(table: &[&'static str], name: &str) -> Option<&'static str> {
    let key = |entry: &&str| {
        entry
            .bytes()
            .map(|b| b.to_ascii_lowercase())
            .cmp(name.bytes())
    };
    table.binary_search_by(key).ok().map(|at| table[at])
}

/// Chooses the layout mode from a doctype.
pub fn quirks_mode(name: &str, public: Option<&str>, system: Option<&str>) -> QuirksMode {
    let starts = |prefixes: &[&str]| {
        public.is_some_and(|id| {
            prefixes.iter().any(|prefix| {
                id.get(..prefix.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
            })
        })
    };
    let is = |id: Option<&str>, value: &str| id.is_some_and(|id| id.eq_ignore_ascii_case(value));
    let html_4_01 = starts(&[
        "-//W3C//DTD HTML 4.01 Frameset//",
        "-//W3C//DTD HTML 4.01 Transitional//",
    ]);
    if name != "html"
        || is(public, "-//W3O//DTD W3 HTML Strict 3.0//EN//")
        || is(public, "-/W3C/DTD HTML 4.0 Transitional/EN")
        || is(public, "HTML")
        || is(
            system,
            "http://www.ibm.com/data/dtd/v11/ibmxhtml1-transitional.dtd",
        )
        || starts(QUIRKS_PREFIXES)
        || html_4_01 && system.is_none_or(str::is_empty)
    {
        QuirksMode::Quirks
    } else if html_4_01
        || starts(&[
            "-//W3C//DTD XHTML 1.0 Frameset//",
            "-//W3C//DTD XHTML 1.0 Transitional//",
        ])
    {
        QuirksMode::LimitedQuirks
    } else {
        QuirksMode::NoQuirks
    }
}

/// Sorted by lower case text.
#[rustfmt::skip]
static SVG_TAGS: &[&str] = &[
    "altGlyph", "altGlyphDef", "altGlyphItem", "animateColor", "animateMotion",
    "animateTransform", "clipPath", "feBlend", "feColorMatrix", "feComponentTransfer",
    "feComposite", "feConvolveMatrix", "feDiffuseLighting", "feDisplacementMap",
    "feDistantLight", "feDropShadow", "feFlood", "feFuncA", "feFuncB", "feFuncG", "feFuncR",
    "feGaussianBlur", "feImage", "feMerge", "feMergeNode", "feMorphology", "feOffset",
    "fePointLight", "feSpecularLighting", "feSpotLight", "feTile", "feTurbulence",
    "foreignObject", "glyphRef", "linearGradient", "radialGradient", "textPath",
];

/// Sorted by lower case text.
#[rustfmt::skip]
static SVG_ATTRS: &[&str] = &[
    "attributeName", "attributeType", "baseFrequency", "baseProfile", "calcMode",
    "clipPathUnits", "diffuseConstant", "edgeMode", "filterUnits", "glyphRef",
    "gradientTransform", "gradientUnits", "kernelMatrix", "kernelUnitLength", "keyPoints",
    "keySplines", "keyTimes", "lengthAdjust", "limitingConeAngle", "markerHeight",
    "markerUnits", "markerWidth", "maskContentUnits", "maskUnits", "numOctaves",
    "pathLength", "patternContentUnits", "patternTransform", "patternUnits", "pointsAtX",
    "pointsAtY", "pointsAtZ", "preserveAlpha", "preserveAspectRatio", "primitiveUnits",
    "refX", "refY", "repeatCount", "repeatDur", "requiredExtensions", "requiredFeatures",
    "specularConstant", "specularExponent", "spreadMethod", "startOffset", "stdDeviation",
    "stitchTiles", "surfaceScale", "systemLanguage", "tableValues", "targetX", "targetY",
    "textLength", "viewBox", "viewTarget", "xChannelSelector", "yChannelSelector",
    "zoomAndPan",
];

static QUIRKS_PREFIXES: &[&str] = &[
    "+//Silmaril//dtd html Pro v0r11 19970101//",
    "-//AS//DTD HTML 3.0 asWedit + extensions//",
    "-//AdvaSoft Ltd//DTD HTML 3.0 asWedit + extensions//",
    "-//IETF//DTD HTML 2.0 Level 1//",
    "-//IETF//DTD HTML 2.0 Level 2//",
    "-//IETF//DTD HTML 2.0 Strict Level 1//",
    "-//IETF//DTD HTML 2.0 Strict Level 2//",
    "-//IETF//DTD HTML 2.0 Strict//",
    "-//IETF//DTD HTML 2.0//",
    "-//IETF//DTD HTML 2.1E//",
    "-//IETF//DTD HTML 3.0//",
    "-//IETF//DTD HTML 3.2 Final//",
    "-//IETF//DTD HTML 3.2//",
    "-//IETF//DTD HTML 3//",
    "-//IETF//DTD HTML Level 0//",
    "-//IETF//DTD HTML Level 1//",
    "-//IETF//DTD HTML Level 2//",
    "-//IETF//DTD HTML Level 3//",
    "-//IETF//DTD HTML Strict Level 0//",
    "-//IETF//DTD HTML Strict Level 1//",
    "-//IETF//DTD HTML Strict Level 2//",
    "-//IETF//DTD HTML Strict Level 3//",
    "-//IETF//DTD HTML Strict//",
    "-//IETF//DTD HTML//",
    "-//Metrius//DTD Metrius Presentational//",
    "-//Microsoft//DTD Internet Explorer 2.0 HTML Strict//",
    "-//Microsoft//DTD Internet Explorer 2.0 HTML//",
    "-//Microsoft//DTD Internet Explorer 2.0 Tables//",
    "-//Microsoft//DTD Internet Explorer 3.0 HTML Strict//",
    "-//Microsoft//DTD Internet Explorer 3.0 HTML//",
    "-//Microsoft//DTD Internet Explorer 3.0 Tables//",
    "-//Netscape Comm. Corp.//DTD HTML//",
    "-//Netscape Comm. Corp.//DTD Strict HTML//",
    "-//O'Reilly and Associates//DTD HTML 2.0//",
    "-//O'Reilly and Associates//DTD HTML Extended 1.0//",
    "-//O'Reilly and Associates//DTD HTML Extended Relaxed 1.0//",
    "-//SQ//DTD HTML 2.0 HoTMetaL + extensions//",
    "-//SoftQuad Software//DTD HoTMetaL PRO 6.0::19990601::extensions to HTML 4.0//",
    "-//SoftQuad//DTD HoTMetaL PRO 4.0::19971010::extensions to HTML 4.0//",
    "-//Spyglass//DTD HTML 2.0 Extended//",
    "-//Sun Microsystems Corp.//DTD HotJava HTML//",
    "-//Sun Microsystems Corp.//DTD HotJava Strict HTML//",
    "-//W3C//DTD HTML 3 1995-03-24//",
    "-//W3C//DTD HTML 3.2 Draft//",
    "-//W3C//DTD HTML 3.2 Final//",
    "-//W3C//DTD HTML 3.2//",
    "-//W3C//DTD HTML 3.2S Draft//",
    "-//W3C//DTD HTML 4.0 Frameset//",
    "-//W3C//DTD HTML 4.0 Transitional//",
    "-//W3C//DTD HTML Experimental 19960712//",
    "-//W3C//DTD HTML Experimental 970421//",
    "-//W3C//DTD W3 HTML//",
    "-//W3O//DTD W3 HTML 3.0//",
    "-//WebTechs//DTD Mozilla HTML 2.0//",
    "-//WebTechs//DTD Mozilla HTML//",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_every_name_with_capitals() {
        for table in [SVG_TAGS, SVG_ATTRS] {
            for name in table {
                let lower = name.to_ascii_lowercase();
                assert_eq!(with_capitals(table, &lower), Some(*name));
            }
        }
        assert_eq!(svg_tag("rect"), "rect");
    }

    #[test]
    fn reads_quirks_from_doctypes() {
        let old = Some("-//w3c//dtd html 4.01 transitional//EN");
        assert_eq!(quirks_mode("html", None, None), QuirksMode::NoQuirks);
        assert_eq!(quirks_mode("htm", None, None), QuirksMode::Quirks);
        assert_eq!(quirks_mode("html", old, None), QuirksMode::Quirks);
        assert_eq!(
            quirks_mode("html", old, Some("x")),
            QuirksMode::LimitedQuirks
        );
        assert_eq!(
            quirks_mode("html", Some("ğğğğğğğ"), None),
            QuirksMode::NoQuirks
        );
        assert_eq!(quirks_mode("html", Some("HTML"), None), QuirksMode::Quirks);
    }
}
