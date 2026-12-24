use super::MAX_DEPTH;
use crate::{parse, parse_fragment};
use fang_dom::{Document, Element, NodeId, NodeKind, QuirksMode};

/// Prints the tree as `name(child child)` with quoted text.
fn show(doc: &Document, id: NodeId) -> String {
    let below = doc.template_contents(id).unwrap_or(id);
    let children: Vec<_> = doc.children(below).map(|child| show(doc, child)).collect();
    let children = children.join(" ");
    match doc.kind(id) {
        NodeKind::Text(text) => format!("'{text}'"),
        NodeKind::Document | NodeKind::Fragment => children,
        NodeKind::Element(e) if children.is_empty() => e.name.to_string(),
        NodeKind::Element(e) => format!("{}({children})", e.name),
        _ => "!".into(),
    }
}

fn check(input: &str, expected: &str) {
    let doc = parse(input);
    assert_eq!(show(&doc, doc.root()), expected, "{input}");
}

#[test]
fn adds_missing_structure() {
    check("", "html(head body)");
    check("hi", "html(head body('hi'))");
    check(
        "<!doctype html>\n<title>a&amp;b</title>\n<p>x",
        "! html(head(title('a&b') '\n') body(p('x')))",
    );
    check("<body>a</body></html> <!--x-->", "html(head body('a ')) !");
}

#[test]
fn closes_implied_elements() {
    check("<p>a<p>b<div>c", "html(head body(p('a') p('b') div('c')))");
    check(
        "<ul><li>a<ul><li>b</ul><li>c</ul>",
        "html(head body(ul(li('a' ul(li('b'))) li('c'))))",
    );
    check(
        "<table><tr><td>a<td>b<tr><td>c</table>d",
        "html(head body(table(tbody(tr(td('a') td('b')) tr(td('c')))) 'd'))",
    );
}

#[test]
fn repairs_misnested_tags() {
    check(
        "<b>1<p>2</b>3</p>4",
        "html(head body(b('1') p(b('2') '3') '4'))",
    );
    check(
        "<a>1<div>2<a>3",
        "html(head body(a('1') div(a('2') a('3'))))",
    );
    check(
        "<table>a<tr><td>b",
        "html(head body('a' table(tbody(tr(td('b'))))))",
    );
}

#[test]
fn keeps_templates_apart() {
    let doc = parse("<template><tr><td>a</template>b");
    assert_eq!(doc.text(doc.root()), "b");
    assert_eq!(
        show(&doc, doc.root()),
        "html(head(template(tr(td('a')))) body('b'))"
    );
}

#[test]
fn finds_the_quirks_mode() {
    assert_eq!(parse("<!doctype html>").quirks, QuirksMode::NoQuirks);
    assert_eq!(parse("<p>").quirks, QuirksMode::Quirks);
    let old = "<!doctype html public '-//W3C//DTD XHTML 1.0 Transitional//EN' 'x'>";
    assert_eq!(parse(old).quirks, QuirksMode::LimitedQuirks);
}

#[test]
fn parses_fragments_into_a_document() {
    let mut doc = parse("<table><tr></table>");
    let before = doc.ids().count();
    let row = doc.find("tr").unwrap();
    let fragment = parse_fragment(&mut doc, row, "<td>a</td>b<td>c", false);
    assert_eq!(show(&doc, fragment), "td('a') 'b' td('c')");
    assert_eq!(doc.ids().count(), before);
    let title = doc.create_element(Element::new("title", Vec::new()));
    let fragment = parse_fragment(&mut doc, title, "<b>&lt;", false);
    assert_eq!(show(&doc, fragment), "'<b><'");
}

fn deepest(doc: &Document) -> usize {
    // Walk down with a depth counter; asking each node for its parents would be slow.
    let mut stack = vec![(doc.root(), 0)];
    let mut deepest = 0;
    while let Some((id, depth)) = stack.pop() {
        deepest = deepest.max(depth);
        stack.extend(doc.children(id).map(|child| (child, depth + 1)));
        stack.extend(doc.template_contents(id).map(|below| (below, depth + 1)));
    }
    deepest
}

#[test]
fn limits_depth() {
    for tag in [
        "<div>",
        "<b>",
        "<span>",
        "<svg>",
        "<template>",
        "<table><tr><td>",
        "<form><div></form>",
        "<b><div></b>",
        "<p><b id=1><i><div></b>",
        "<x><b><ul><li>",
        "<svg><desc>",
        "<table><b>",
        "<button><a>",
    ] {
        let doc = parse(&format!("{}end", tag.repeat(5000)));
        let deepest = deepest(&doc);
        // One more for text, and one for the contents node of each template.
        let limit = if tag == "<template>" { 2 } else { 1 } * (MAX_DEPTH + 1);
        assert!(deepest <= limit, "{tag}: {deepest}");
    }
}

/// Every input here is several megabytes. If a step took time in proportion to what was
/// read before, these would need hours instead of about a second each.
#[test]
fn hostile_input_takes_linear_time() {
    const SIZE: usize = 2 << 20;
    let fill = |part: &str| part.repeat(SIZE / part.len());
    let mut numbered = String::new();
    for n in 0..SIZE / 20 {
        numbered.push_str(&format!("<b x{n}=1>a</b>"));
    }
    let mut attributes = String::from("<a");
    let mut merged = String::new();
    for n in 0..SIZE / 14 {
        attributes.push_str(&format!(" x{n}"));
        merged.push_str(&format!("<html x{n}>"));
    }
    attributes.push('>');
    let fonts: String = (0..300).map(|n| format!("<font size={n}>")).collect();
    let cases = [
        ("text <", fill("<")),
        ("&", fill("&")),
        ("&amp without ;", fill("&ampx")),
        ("long entity", format!("&{}", fill("a"))),
        ("unclosed tags", fill("<div>")),
        ("unclosed formatting", fill("<b><p>")),
        ("misnested", fill("<b><div></b>")),
        ("closed formatting", fill("<b><i></p><div>x</div></b>")),
        ("links", fill("<a><div>")),
        (
            "many fonts",
            format!("<div>{fonts}</div>{}", fill("<p>x</p>")),
        ),
        ("numbered", numbered),
        ("attributes", attributes),
        ("merged attributes", merged),
        ("open comment", format!("<!--{}", fill("-"))),
        ("comments", fill("<!--x-->")),
        ("bogus comments", fill("<!x>")),
        ("open attribute", format!("<a b='{}", fill("<a b="))),
        ("script", format!("<script>{}", fill("<!--<script></"))),
        ("title", format!("<title>{}", fill("</titl"))),
        ("table text", format!("<table>{}", fill("x<b>"))),
        ("tables", fill("<table><td>")),
        ("foster", format!("<table>{}", fill("x<tr>"))),
        ("templates", fill("<template>x")),
        ("markers", fill("<div><object><b></div>")),
        ("foreign", fill("<svg><desc><math>")),
        ("cdata", format!("<svg>{}", fill("<![CDATA[]]"))),
        (
            "unknown end tags",
            format!("{}{}", "<i>".repeat(300), fill("</x>")),
        ),
        ("NUL and CR", fill("\0\r")),
        ("instructions", fill("<?a ?")),
        ("doctypes", fill("<!doctype")),
        ("select", fill("<select><option>")),
        ("forms", fill("<form><div></form>")),
    ];
    for (name, input) in cases {
        let start = std::time::Instant::now();
        let doc = parse(&input);
        let time = start.elapsed();
        println!("{name}: {time:?}, {} nodes", doc.len());
        assert!(deepest(&doc) <= 2 * (MAX_DEPTH + 1), "{name}");
        assert!(time.as_secs() < 60, "{name}: {time:?}");
    }
}

/// Random mixes of tags must not panic, loop or break the depth limit.
#[test]
fn random_input_never_panics() {
    const PARTS: &[&str] = &[
        "a",
        " ",
        "\0",
        "\n",
        "&lt",
        "<!--c-->",
        "<!doctype html>",
        "<?p i?>",
        "<html a=1>",
        "<head>",
        "<body b>",
        "<frameset>",
        "<frame>",
        "<table>",
        "<tr>",
        "<td>",
        "<tbody>",
        "<caption>",
        "<col>",
        "<colgroup>",
        "<template>",
        "<b>",
        "<i>",
        "<a>",
        "<nobr>",
        "<p>",
        "<div>",
        "<form>",
        "<select>",
        "<option>",
        "<input>",
        "<svg>",
        "<math>",
        "<mi>",
        "<desc>",
        "<title>",
        "<annotation-xml encoding=text/html>",
        "<script>",
        "<button>",
        "<li>",
        "<object>",
        "<ruby>",
        "<rt>",
        "<noscript>",
        "<x>",
        "<![CDATA[",
        "]]>",
        "<hr/>",
        "<plaintext>",
        "<textarea>",
    ];
    const CONTEXTS: &[&str] = &[
        "div", "table", "tr", "td", "template", "select", "html", "title",
    ];
    // A small generator with a fixed start, so a failure can be repeated.
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut random = move |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 20) as usize % below
    };
    for round in 0..4000 {
        let mut input = String::new();
        for _ in 0..random(if round % 50 == 0 { 3000 } else { 40 }) {
            let part = PARTS[random(PARTS.len())];
            // Raw text elements would hide most of the other parts.
            let raw = matches!(part, "<plaintext>" | "<textarea>" | "<script>");
            if raw && random(20) > 0 {
                continue;
            }
            if part.starts_with('<') && random(3) == 0 {
                let name = part[1..].split([' ', '>']).next().unwrap_or("");
                input.push_str(&format!("</{name}>"));
            } else {
                input.push_str(part);
            }
        }
        let mut doc = parse(&input);
        assert!(deepest(&doc) <= 2 * (MAX_DEPTH + 1), "{input}");
        assert!(doc.find("html").is_some() && doc.find("head").is_some());
        let context = CONTEXTS[random(CONTEXTS.len())];
        let context = doc.create_element(Element::new(context, Vec::new()));
        parse_fragment(&mut doc, context, &input, round % 2 == 0);
    }
}
