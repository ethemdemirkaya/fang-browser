//! What scripts ask about selectors and style sheets.

use crate::parser::{self, Property, split};
use crate::selector::{Matcher, Selector};
use crate::state::States;
use crate::value::Viewport;
use fang_dom::{Document, NodeId};

/// A list of selectors such as `a, b > c`.
pub struct Selectors(Vec<Selector>);

impl Selectors {
    /// `None` if any of them is wrong or not supported.
    pub fn parse(text: &str) -> Option<Self> {
        let list = split(text, b',');
        let list = list.into_iter().map(Selector::parse);
        Some(Self(list.collect::<Option<_>>()?))
    }

    fn matches_with(&self, with: &Matcher, id: NodeId) -> bool {
        // Pseudo-elements are no elements, so they are never found.
        let mut real = self.0.iter().filter(|selector| selector.pseudo.is_none());
        real.any(|selector| selector.matches(with, id))
    }

    /// `scope` is what `:scope` means.
    pub fn matches(
        &self,
        doc: &Document,
        states: &dyn States,
        id: NodeId,
        scope: Option<NodeId>,
    ) -> bool {
        self.matches_with(&Matcher::new(doc, states).scoped(scope), id)
    }

    /// The closest element from `id` up that matches.
    pub fn closest(&self, doc: &Document, states: &dyn States, id: NodeId) -> Option<NodeId> {
        let with = Matcher::new(doc, states).scoped(Some(id));
        std::iter::successors(Some(id), |id| doc.parent(*id))
            .find(|id| self.matches_with(&with, *id))
    }

    /// The elements below `top` that match, in document order and at most `max`.
    pub fn below(
        &self,
        doc: &Document,
        states: &dyn States,
        top: NodeId,
        max: usize,
    ) -> Vec<NodeId> {
        let scope = Some(top).filter(|top| doc.element(*top).is_some());
        let with = Matcher::new(doc, states).scoped(scope);
        let below = doc.subtree(top).skip(1);
        let found = below.filter(|id| self.matches_with(&with, *id));
        found.take(max).collect()
    }
}

/// Whether a list of media queries applies.
pub fn media_matches(query: &str, viewport: Viewport) -> bool {
    parser::media_list(query, viewport, false)
}

/// One property in the text of a `style` attribute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub value: String,
    pub important: bool,
}

/// Takes the text of a `style` attribute apart, also with properties that Fang does not know.
pub fn entries(text: &str) -> Vec<Entry> {
    let mut found: Vec<Entry> = Vec::new();
    for part in split(&parser::strip_comments(text), b';') {
        let Some((name, value)) = part.split_once(':') else {
            continue;
        };
        let name = name.trim();
        let (value, important) = parser::important(value.trim());
        if name.is_empty() || value.is_empty() {
            continue;
        }
        let name = match name.starts_with("--") {
            true => name.to_owned(),
            false => name.to_ascii_lowercase(),
        };
        // The last one counts, as in browsers.
        found.retain(|old| old.name != name);
        found.push(Entry {
            name,
            value: value.to_owned(),
            important,
        });
    }
    found
}

/// Whether Fang uses this property.
pub fn knows(property: &str) -> bool {
    Property::parse(property).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Untouched;

    fn ids(top: &str, selector: &str) -> String {
        let html = "<div id=a class=x><p id=b class=md:flex><i id=c></i></p><p id=d></p></div>\
                    <div id=e><b id=f>1</b></div>";
        let doc = fang_html::parse(html);
        let of = |id: &NodeId| doc.element(*id).and_then(|e| e.attr("id")).unwrap_or("?");
        let top = doc.ids().find(|id| of(id) == top).unwrap_or(doc.root());
        let selectors = Selectors::parse(selector).expect(selector);
        let found = selectors.below(&doc, &Untouched, top, 100);
        found.iter().map(of).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn finds_elements() {
        assert_eq!(ids("", "p, b"), "b d f");
        assert_eq!(ids("a", ":scope > p"), "b d");
        // What is around the top counts for the parts on the left.
        assert_eq!(ids("b", "div i"), "c");
        assert_eq!(ids("", ".md\\:flex"), "b");
        assert_eq!(ids("", "#\\62 "), "b");
        assert_eq!(ids("", "p:has(i)"), "b");
        assert_eq!(ids("", "div:has(> b)"), "e");
        assert_eq!(ids("", "div:has(+ div b)"), "a");
        assert_eq!(ids("", "p:has(~ p)"), "b");
        assert_eq!(ids("", "p:not(:has(i))"), "d");
        assert_eq!(ids("", "p::before"), "");
        for wrong in ["", "a,", "a >", "[", "a:nope", ":has()", "::x"] {
            assert!(Selectors::parse(wrong).is_none(), "{wrong}");
        }
    }

    #[test]
    fn counts_siblings_outside_of_the_document() {
        let mut doc = fang_html::parse("<ul><li>1<li>2<li>3</ul>");
        let ul = doc.find("ul").unwrap();
        doc.detach(ul);
        let second = Selectors::parse("li:nth-child(2)").unwrap();
        let found = second.below(&doc, &Untouched, ul, 9);
        assert_eq!(doc.text(found[0]), "2");
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn takes_style_attributes_apart() {
        let found = entries("COLOR : red;x:;transform:a(b;c) !important;--A:1;color:/**/blue");
        let found: Vec<_> = found
            .iter()
            .map(|e| {
                format!(
                    "{}={}{}",
                    e.name,
                    e.value,
                    if e.important { "!" } else { "" }
                )
            })
            .collect();
        assert_eq!(found, ["transform=a(b;c)!", "--A=1", "color=blue"]);
        assert!(knows("color") && !knows("nope"));
    }
}
