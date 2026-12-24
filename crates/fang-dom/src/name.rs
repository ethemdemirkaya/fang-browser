use std::fmt;
use std::ops::Deref;

/// Attribute name that costs no heap memory when it is a common one.
///
/// A name is stored in one way only, so comparing two names never reads their text
/// unless both are uncommon.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Name(Repr);

#[derive(Clone, PartialEq, Eq, Hash)]
enum Repr {
    /// Index in `KNOWN`, or in `NAMESPACED` after the end of `KNOWN`.
    Known(u16),
    Other(Box<str>),
}

/// Namespace of an attribute such as `xlink:href` on an SVG element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttrNamespace {
    XLink,
    Xml,
    Xmlns,
}

/// Attributes that the HTML parser puts in a namespace inside SVG and MathML.
/// Anywhere else `xlink:href` is a plain name that happens to contain a colon.
static NAMESPACED: &[(&str, AttrNamespace)] = &[
    ("xlink:actuate", AttrNamespace::XLink),
    ("xlink:arcrole", AttrNamespace::XLink),
    ("xlink:href", AttrNamespace::XLink),
    ("xlink:role", AttrNamespace::XLink),
    ("xlink:show", AttrNamespace::XLink),
    ("xlink:title", AttrNamespace::XLink),
    ("xlink:type", AttrNamespace::XLink),
    ("xml:lang", AttrNamespace::Xml),
    ("xml:space", AttrNamespace::Xml),
    ("xmlns", AttrNamespace::Xmlns),
    ("xmlns:xlink", AttrNamespace::Xmlns),
];

impl Name {
    /// The namespaced form of a qualified name like `xlink:href`, if there is one.
    pub fn namespaced(qualified: &str) -> Option<Self> {
        let at = NAMESPACED.iter().position(|(name, _)| *name == qualified)?;
        Some(Self(Repr::Known((KNOWN.len() + at) as u16)))
    }

    pub fn namespace(&self) -> Option<AttrNamespace> {
        match self.0 {
            Repr::Known(at) => NAMESPACED
                .get(usize::from(at).checked_sub(KNOWN.len())?)
                .map(|(_, namespace)| *namespace),
            Repr::Other(_) => None,
        }
    }

    /// The text of a common name. `None` when this name has its own memory.
    pub fn as_static(&self) -> Option<&'static str> {
        match self.0 {
            Repr::Known(at) => {
                let at = usize::from(at);
                Some(match KNOWN.get(at) {
                    Some(name) => name,
                    None => NAMESPACED[at - KNOWN.len()].0,
                })
            }
            Repr::Other(_) => None,
        }
    }

    pub fn as_str(&self) -> &str {
        match &self.0 {
            Repr::Known(_) => self.as_static().unwrap_or(""),
            Repr::Other(name) => name,
        }
    }

    fn known(name: &str) -> Option<Self> {
        let at = KNOWN.binary_search(&name).ok()?;
        Some(Self(Repr::Known(at as u16)))
    }
}

impl From<&str> for Name {
    fn from(name: &str) -> Self {
        Self::known(name).unwrap_or_else(|| Self(Repr::Other(name.into())))
    }
}

impl From<String> for Name {
    fn from(name: String) -> Self {
        Self::known(&name).unwrap_or_else(|| Self(Repr::Other(name.into())))
    }
}

impl From<Box<str>> for Name {
    fn from(name: Box<str>) -> Self {
        Self::known(&name).unwrap_or(Self(Repr::Other(name)))
    }
}

impl Deref for Name {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl PartialEq<str> for Name {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for Name {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self)
    }
}

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

/// Common tag and attribute names of HTML, SVG and MathML, sorted for binary search.
#[rustfmt::skip]
static KNOWN: &[&str] = &[
    "a", "abbr", "accept", "accept-charset", "accesskey", "acronym", "action", "address",
    "align", "alink", "allow", "allowfullscreen", "alt", "altGlyph", "altGlyphDef",
    "altGlyphItem", "animate", "animateColor", "animateMotion", "animateTransform",
    "annotation", "annotation-xml", "applet", "area", "aria-atomic", "aria-checked",
    "aria-controls", "aria-current", "aria-describedby", "aria-disabled", "aria-expanded",
    "aria-haspopup", "aria-hidden", "aria-label", "aria-labelledby", "aria-live",
    "aria-modal", "aria-orientation", "aria-owns", "aria-pressed", "aria-selected",
    "article", "as", "aside", "async", "attributeName", "attributeType", "audio",
    "autocapitalize", "autocomplete", "autofocus", "autoplay", "b", "background", "base",
    "baseFrequency", "baseProfile", "basefont", "bdi", "bdo", "bgcolor", "bgsound", "big",
    "blink", "blockquote", "body", "border", "br", "button", "calcMode", "canvas",
    "caption", "cellpadding", "cellspacing", "center", "charset", "checked", "circle",
    "cite", "class", "clear", "clip-path", "clip-rule", "clipPath", "clipPathUnits", "code",
    "col", "colgroup", "color", "cols", "colspan", "command", "content", "contenteditable",
    "controls", "coords", "crossorigin", "cx", "cy", "d", "data", "data-id", "data-src",
    "data-type", "data-url", "datalist", "datetime", "dd", "decoding", "default", "defer",
    "definitionURL", "defs", "del", "desc", "details", "dfn", "dialog", "diffuseConstant",
    "dir", "disabled", "displaystyle", "div", "dl", "download", "draggable", "dt", "dx",
    "dy", "edgeMode", "ellipse", "em", "embed", "encoding", "enctype", "face", "feBlend",
    "feColorMatrix", "feComponentTransfer", "feComposite", "feConvolveMatrix",
    "feDiffuseLighting", "feDisplacementMap", "feDistantLight", "feDropShadow", "feFlood",
    "feFuncA", "feFuncB", "feFuncG", "feFuncR", "feGaussianBlur", "feImage", "feMerge",
    "feMergeNode", "feMorphology", "feOffset", "fePointLight", "feSpecularLighting",
    "feSpotLight", "feTile", "feTurbulence", "fetchpriority", "fieldset", "figcaption",
    "figure", "fill", "fill-opacity", "fill-rule", "filter", "filterUnits", "focusable",
    "font", "font-family", "font-size", "footer", "for", "foreignObject", "form",
    "formaction", "frame", "frameborder", "frameset", "g", "glyphRef", "gradientTransform",
    "gradientUnits", "h1", "h2", "h3", "h4", "h5", "h6", "head", "header", "headers",
    "height", "hgroup", "hidden", "hr", "href", "hreflang", "hspace", "html", "http-equiv",
    "i", "id", "iframe", "image", "imagesizes", "imagesrcset", "img", "inert", "input",
    "inputmode", "ins", "integrity", "is", "itemid", "itemprop", "itemref", "itemscope",
    "itemtype", "kbd", "kernelMatrix", "kernelUnitLength", "keyPoints", "keySplines",
    "keyTimes", "keygen", "kind", "label", "lang", "language", "legend", "lengthAdjust",
    "li", "limitingConeAngle", "line", "linearGradient", "link", "list", "listing",
    "loading", "loop", "low", "main", "malignmark", "map", "mark", "marker", "markerHeight",
    "markerUnits", "markerWidth", "marquee", "mask", "maskContentUnits", "maskUnits",
    "math", "mathvariant", "max", "maxlength", "media", "menu", "menuitem", "meta",
    "metadata", "meter", "method", "mfrac", "mglyph", "mi", "min", "minlength", "mn", "mo",
    "mover", "mpadded", "mphantom", "mroot", "mrow", "ms", "mspace", "msqrt", "mstyle",
    "msub", "msubsup", "msup", "mtable", "mtd", "mtext", "mtr", "multiple", "munder",
    "munderover", "muted", "name", "nav", "nobr", "noembed", "noframes", "nomodule",
    "nonce", "noscript", "noshade", "novalidate", "nowrap", "numOctaves", "object",
    "offset", "ol", "onblur", "onchange", "onclick", "onerror", "onfocus", "oninput",
    "onkeydown", "onload", "onmousedown", "onmouseout", "onmouseover", "onsubmit",
    "opacity", "open", "optgroup", "optimum", "option", "output", "p", "param", "path",
    "pathLength", "pattern", "patternContentUnits", "patternTransform", "patternUnits",
    "picture", "ping", "placeholder", "plaintext", "playsinline", "points", "pointsAtX",
    "pointsAtY", "pointsAtZ", "polygon", "polyline", "popover", "popovertarget", "poster",
    "pre", "preload", "preserveAlpha", "preserveAspectRatio", "primitiveUnits", "progress",
    "property", "q", "r", "radialGradient", "rb", "readonly", "rect", "refX", "refY",
    "referrerpolicy", "rel", "repeatCount", "repeatDur", "required", "requiredExtensions",
    "requiredFeatures", "rev", "reversed", "role", "rows", "rowspan", "rp", "rt", "rtc",
    "ruby", "rules", "rx", "ry", "s", "samp", "sandbox", "scope", "script", "scrolling",
    "search", "section", "select", "selected", "selectedcontent", "semantics", "set",
    "shadowrootmode", "shape", "size", "sizes", "slot", "small", "source", "span",
    "specularConstant", "specularExponent", "spellcheck", "spreadMethod", "src", "srcdoc",
    "srclang", "srcset", "standby", "start", "startOffset", "stdDeviation", "step",
    "stitchTiles", "stop", "stop-color", "stop-opacity", "strike", "stroke",
    "stroke-linecap", "stroke-linejoin", "stroke-miterlimit", "stroke-opacity",
    "stroke-width", "strong", "style", "sub", "summary", "sup", "surfaceScale", "svg",
    "switch", "symbol", "systemLanguage", "tabindex", "table", "tableValues", "target",
    "targetX", "targetY", "tbody", "td", "template", "text", "text-anchor", "textLength",
    "textPath", "textarea", "tfoot", "th", "thead", "time", "title", "tr", "track",
    "transform", "translate", "tspan", "tt", "type", "u", "ul", "use", "usemap", "valign",
    "value", "var", "version", "video", "view", "viewBox", "viewTarget", "vlink", "vspace",
    "wbr", "width", "wrap", "x", "x1", "x2", "xChannelSelector", "xmlns", "xmp", "y", "y1",
    "y2", "yChannelSelector", "zoomAndPan",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_names_are_sorted() {
        assert!(KNOWN.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn stores_common_names_without_memory() {
        assert_eq!(Name::from("class").as_static(), Some("class"));
        assert_eq!(Name::from("x-new").as_static(), None);
        assert_eq!(Name::from("x-new"), Name::from(String::from("x-new")));
        assert_eq!(size_of::<Name>(), 16);
    }

    #[test]
    fn namespaced_names_differ_from_plain_ones() {
        let link = Name::namespaced("xlink:href").unwrap();
        assert_eq!(link.namespace(), Some(AttrNamespace::XLink));
        assert_eq!(link, "xlink:href");
        assert_ne!(link, Name::from("xlink:href"));
        assert_eq!(Name::from("xmlns").namespace(), None);
        assert_eq!(Name::namespaced("href"), None);
    }
}
