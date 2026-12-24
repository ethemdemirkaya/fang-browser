use crate::{Token, Tokenizer};
use fang_dom::{Document, Element, NodeData, NodeId};

/// Deeper elements are added next to their parent, so hostile pages cannot
/// overflow the stack of later stages.
const MAX_DEPTH: usize = 256;

const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];
const HEAD: &[&str] = &[
    "base", "link", "meta", "noscript", "script", "style", "template", "title",
];
/// Start tags that close an open `<p>`.
const CLOSES_P: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "center",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dd",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "li",
    "main",
    "menu",
    "nav",
    "ol",
    "p",
    "pre",
    "search",
    "section",
    "summary",
    "table",
    "ul",
];

struct Builder {
    doc: Document,
    open: Vec<NodeId>,
    html: NodeId,
    head: Option<NodeId>,
    body: Option<NodeId>,
}

/// Parses a whole page. Always produces `html`, `head` and `body`.
pub fn parse(input: &str) -> Document {
    let mut doc = Document::new();
    let html = doc.create(element("html", Vec::new()));
    let root = doc.root();
    doc.append(root, html);
    let mut builder = Builder {
        doc,
        open: vec![html],
        html,
        head: None,
        body: None,
    };
    for token in Tokenizer::new(input) {
        builder.token(token);
    }
    builder.ensure_body();
    builder.doc
}

fn element(name: &str, attrs: Vec<(Box<str>, Box<str>)>) -> NodeData {
    let attrs = attrs.into_iter().map(|(key, value)| (key.into(), value));
    NodeData::Element(Element::new(name, attrs.collect()))
}

impl Builder {
    fn token(&mut self, token: Token) {
        match token {
            Token::Start {
                name,
                attrs,
                self_closing,
            } => self.start(&name, attrs, self_closing),
            Token::End(name) => self.end(&name),
            Token::Text(text) => self.text(text),
            Token::Comment(text) => {
                let node = self.doc.create(NodeData::Comment(text));
                self.doc.append(self.current(), node);
            }
            Token::Doctype => {}
        }
    }

    fn current(&self) -> NodeId {
        *self.open.last().unwrap_or(&self.html)
    }

    fn name(&self, id: NodeId) -> &str {
        self.doc.element(id).map_or("", |e| &e.name)
    }

    fn push(&mut self, name: &str, attrs: Vec<(Box<str>, Box<str>)>) -> NodeId {
        let node = self.doc.create(element(name, attrs));
        self.doc.append(self.current(), node);
        node
    }

    fn ensure_head(&mut self) {
        if self.head.is_none() {
            let head = self.push("head", Vec::new());
            self.head = Some(head);
            self.open.push(head);
        }
    }

    fn ensure_body(&mut self) {
        if self.body.is_none() {
            self.ensure_head();
            self.open.truncate(1);
            let body = self.push("body", Vec::new());
            self.body = Some(body);
            self.open.push(body);
        }
    }

    /// Adds attributes from a repeated `<html>` or `<body>` tag.
    fn merge(&mut self, id: NodeId, attrs: Vec<(Box<str>, Box<str>)>) {
        if let NodeData::Element(element) = self.doc.data_mut(id) {
            for (key, value) in attrs {
                if element.attr(&key).is_none() {
                    element.set_attr(&key, &value);
                }
            }
        }
    }

    fn start(&mut self, name: &str, attrs: Vec<(Box<str>, Box<str>)>, self_closing: bool) {
        match name {
            "html" => return self.merge(self.html, attrs),
            "head" => return self.ensure_head(),
            "body" => {
                self.ensure_body();
                if let Some(body) = self.body {
                    self.merge(body, attrs);
                }
                return;
            }
            _ => {}
        }
        if self.body.is_none() {
            if HEAD.contains(&name) {
                self.ensure_head();
            } else {
                self.ensure_body();
            }
        }
        self.close_implied(name);
        let node = self.push(name, attrs);
        let foreign = self_closing && self.open.iter().any(|id| self.name(*id) == "svg");
        let svg = self_closing && name == "svg";
        if !VOID.contains(&name) && !foreign && !svg && self.open.len() < MAX_DEPTH {
            self.open.push(node);
        }
    }

    fn close_implied(&mut self, name: &str) {
        if CLOSES_P.contains(&name) {
            self.close(&["p"], &["button", "td", "th", "table", "caption"]);
        }
        match name {
            "li" => self.close(&["li"], &["ul", "ol", "menu"]),
            "dt" | "dd" => self.close(&["dt", "dd"], &["dl"]),
            "option" | "optgroup" => self.close(&["option"], &["select", "datalist"]),
            "td" | "th" => self.close(&["td", "th"], &["tr", "table"]),
            "tr" => self.close(&["tr"], &["table"]),
            "thead" | "tbody" | "tfoot" => {
                self.close(&["thead", "tbody", "tfoot"], &["table"]);
            }
            _ => {}
        }
    }

    /// Closes the nearest open element from `names`, unless a `barrier` comes first.
    fn close(&mut self, names: &[&str], barrier: &[&str]) {
        for at in (2..self.open.len()).rev() {
            let name = self.name(self.open[at]);
            if names.contains(&name) {
                self.open.truncate(at);
                return;
            }
            if barrier.contains(&name) {
                return;
            }
        }
    }

    fn end(&mut self, name: &str) {
        match name {
            "head" if self.body.is_none() => self.open.truncate(1),
            // Content after </body> still belongs to the body.
            "html" | "head" | "body" => {}
            "p" if !self.open.iter().any(|id| self.name(*id) == "p") => {
                self.start("p", Vec::new(), false);
                self.end("p");
            }
            "br" => self.start("br", Vec::new(), false),
            "td" | "th" | "tr" | "table" => self.close(&[name], &["table"]),
            _ => self.close(&[name], &["td", "th", "table"]),
        }
    }

    fn text(&mut self, text: String) {
        let blank = text.bytes().all(|b| b.is_ascii_whitespace());
        if self.body.is_none() {
            let in_head_element =
                self.head.is_some_and(|head| self.current() != head) && self.open.len() > 2;
            if !in_head_element {
                if blank {
                    return;
                }
                self.ensure_body();
            }
        }
        let parent = self.current();
        if let Some(last) = self.doc.last_child(parent)
            && let NodeData::Text(old) = self.doc.data_mut(last)
        {
            old.push_str(&text);
            return;
        }
        let node = self.doc.create(NodeData::Text(text));
        self.doc.append(parent, node);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Prints the tree as `name(child child)` with quoted text.
    fn show(doc: &Document, id: NodeId) -> String {
        let children: Vec<_> = doc.children(id).map(|child| show(doc, child)).collect();
        match doc.data(id) {
            NodeData::Text(text) => format!("'{text}'"),
            NodeData::Comment(_) => "!".into(),
            NodeData::Document => children.join(" "),
            NodeData::Element(e) if children.is_empty() => e.name.to_string(),
            NodeData::Element(e) => format!("{}({})", e.name, children.join(" ")),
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
            "html(head(title('a&b')) body(p('x')))",
        );
        check(
            "<html><head><meta></head>\n<body class=a><p>x</body></html>",
            "html(head(meta) body(p('x')))",
        );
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
            "html(head body(table(tr(td('a') td('b')) tr(td('c'))) 'd'))",
        );
    }

    #[test]
    fn ignores_stray_end_tags() {
        check(
            "<div>a</span></b>b</div>c",
            "html(head body(div('ab') 'c'))",
        );
        check("<table><td>a</div>b", "html(head body(table(td('ab'))))");
    }

    #[test]
    fn limits_depth() {
        let doc = parse(&"<div>".repeat(5000));
        let mut deepest = 0;
        for id in doc.ids() {
            let depth = std::iter::successors(Some(id), |id| doc.parent(*id)).count();
            deepest = deepest.max(depth);
        }
        assert!(deepest <= MAX_DEPTH + 2, "{deepest}");
    }
}
