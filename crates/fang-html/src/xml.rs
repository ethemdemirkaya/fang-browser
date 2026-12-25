//! Pages in XHTML. They go through the HTML parser, after what XML writes differently has been
//! changed. Unlike in a real XML parser, mistakes do not stop the page.

/// Tags that HTML knows as empty, so `<br/>` already means the same there.
const EMPTY: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];
const START: &str = "<![CDATA[";
const END: &str = "]]>";

/// The same page as HTML: without `CDATA`, and with an end tag for every `<p/>`.
pub fn from_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if let Some(inside) = rest.strip_prefix(START) {
            let end = inside.find(END).unwrap_or(inside.len());
            let plain = &inside[..end];
            out.push_str(&plain.replace('&', "&amp;").replace('<', "&lt;"));
            rest = inside.get(end + END.len()..).unwrap_or("");
        } else if rest.starts_with("<!--") {
            let end = rest.find("-->").map_or(rest.len(), |end| end + 3);
            out.push_str(&rest[..end]);
            rest = &rest[end..];
        } else {
            let end = tag_end(rest);
            let tag = &rest[..end];
            rest = &rest[end..];
            let name = name(tag);
            let closed = tag.strip_suffix("/>");
            match closed.filter(|_| !name.is_empty() && !EMPTY.contains(&name)) {
                Some(open) => {
                    out.push_str(open);
                    out.push_str("></");
                    out.push_str(name);
                    out.push('>');
                }
                None => {
                    out.push_str(tag);
                    if matches!(name, "style" | "script") && closed.is_none() {
                        raw(name, &mut rest, &mut out);
                    }
                }
            }
        }
    }
    out.push_str(rest);
    out
}

/// Where a tag ends. A `>` inside of quotes does not count.
fn tag_end(text: &str) -> usize {
    let mut quote = None;
    let end = text.find(|char| {
        match quote {
            Some(open) if open == char => quote = None,
            None if matches!(char, '"' | '\'') => quote = Some(char),
            None => return char == '>',
            _ => {}
        }
        false
    });
    end.map_or(text.len(), |end| end + 1)
}

fn name(tag: &str) -> &str {
    let name = &tag[1..];
    let end = name.find(|char: char| !char.is_ascii_alphanumeric() && char != '-');
    &name[..end.unwrap_or(name.len())]
}

/// The text of a style sheet or script, where HTML takes every sign as it is.
fn raw(name: &str, rest: &mut &str, out: &mut String) {
    let end = rest.find(&format!("</{name}")).unwrap_or(rest.len());
    let (mut text, after) = rest.split_at(end);
    *rest = after;
    while let Some((before, inside)) = text.split_once(START) {
        plain(before, out);
        let (inside, after) = inside.split_once(END).unwrap_or((inside, ""));
        out.push_str(inside);
        text = after;
    }
    plain(text, out);
}

fn plain(text: &str, out: &mut String) {
    let text = text.replace("&lt;", "<").replace("&gt;", ">");
    out.push_str(&text.replace("&quot;", "\"").replace("&amp;", "&"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turns_xml_into_html() {
        let check = |xml: &str, html: &str| assert_eq!(from_xml(xml), html, "{xml}");
        check(
            "<p/>a<br/><img src='a>b'/>",
            "<p></p>a<br/><img src='a>b'/>",
        );
        check("<div class=\"/>\" />x", "<div class=\"/>\" ></div>x");
        check(
            "<style><![CDATA[a > b {}]]></style>",
            "<style>a > b {}</style>",
        );
        check("<style>a &gt; b {}</style>", "<style>a > b {}</style>");
        check("<p><![CDATA[1 < 2 & 3]]></p>", "<p>1 &lt; 2 &amp; 3</p>");
        check("<!-- <p/> --></p>", "<!-- <p/> --></p>");
        for broken in [
            "<",
            "<style>",
            "<![CDATA[x",
            "<a b='",
            "<!--",
            "</",
            "ğ<ğ/>",
        ] {
            from_xml(broken);
        }
    }
}
