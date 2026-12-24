use fang_dom::{Document, Element, NodeId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Combinator {
    Descendant,
    Child,
    Adjacent,
    Sibling,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Id(Box<str>),
    Class(Box<str>),
    Attr(Box<str>, AttrTest),
    Link,
    Root,
    FirstChild,
    LastChild,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum AttrTest {
    Exists,
    Equals(Box<str>),
    Word(Box<str>),
    Prefix(Box<str>),
    Suffix(Box<str>),
    Contains(Box<str>),
    Dash(Box<str>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Compound {
    tag: Option<Box<str>>,
    parts: Vec<Part>,
}

/// One selector, stored from right to left because it is matched that way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Selector {
    last: Compound,
    rest: Vec<(Combinator, Compound)>,
    pub specificity: u32,
}

/// The cheapest thing an element must have for a selector to match it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Key {
    Id(Box<str>),
    Class(Box<str>),
    Tag(Box<str>),
    Any,
}

fn is_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_' || !c.is_ascii()
}

fn name<'a>(text: &mut &'a str) -> Option<&'a str> {
    let len = text.find(|c| !is_name(c)).unwrap_or(text.len());
    let (name, rest) = text.split_at(len);
    *text = rest;
    (!name.is_empty()).then_some(name)
}

impl Compound {
    fn parse(text: &mut &str) -> Option<Self> {
        let mut out = Self::default();
        let universal = text.starts_with('*');
        if universal {
            *text = &text[1..];
        } else if text.starts_with(is_name) {
            out.tag = Some(name(text)?.to_ascii_lowercase().into());
        }
        while let Some(kind) = text.chars().next() {
            match kind {
                '#' | '.' | ':' => {
                    *text = &text[1..];
                    let word = name(text)?;
                    out.parts.push(match kind {
                        '#' => Part::Id(word.into()),
                        '.' => Part::Class(word.into()),
                        _ => match word.to_ascii_lowercase().as_str() {
                            "link" | "any-link" => Part::Link,
                            "root" => Part::Root,
                            "first-child" => Part::FirstChild,
                            "last-child" => Part::LastChild,
                            _ => return None,
                        },
                    });
                }
                '[' => {
                    let end = text.find(']')?;
                    out.parts.push(attribute(&text[1..end])?);
                    *text = &text[end + 1..];
                }
                _ => break,
            }
        }
        (universal || out.tag.is_some() || !out.parts.is_empty()).then_some(out)
    }

    fn matches(&self, doc: &Document, id: NodeId, element: &Element) -> bool {
        self.tag.as_ref().is_none_or(|tag| *tag == element.name)
            && self.parts.iter().all(|part| match part {
                Part::Id(value) => element.attr("id") == Some(value),
                Part::Class(value) => element.has_class(value),
                Part::Attr(key, test) => element.attr(key).is_some_and(|v| test.matches(v)),
                Part::Link => &*element.name == "a" && element.attr("href").is_some(),
                Part::Root => doc.parent(id) == Some(doc.root()),
                Part::FirstChild => doc.prev_element(id).is_none(),
                Part::LastChild => doc.next_element(id).is_none(),
            })
    }

    fn specificity(&self) -> u32 {
        let parts: u32 = self
            .parts
            .iter()
            .map(|part| match part {
                Part::Id(_) => 1 << 20,
                _ => 1 << 10,
            })
            .sum();
        parts + u32::from(self.tag.is_some())
    }
}

fn attribute(text: &str) -> Option<Part> {
    let Some((left, right)) = text.split_once('=') else {
        let key = text.trim();
        return key
            .chars()
            .all(is_name)
            .then(|| Part::Attr(key.to_ascii_lowercase().into(), AttrTest::Exists));
    };
    let value: Box<str> = right.trim().trim_matches(['"', '\'']).into();
    let left = left.trim();
    let key = left.trim_end_matches(['~', '^', '$', '*', '|']);
    let test = match &left[key.len()..] {
        "" => AttrTest::Equals(value),
        "~" => AttrTest::Word(value),
        "^" => AttrTest::Prefix(value),
        "$" => AttrTest::Suffix(value),
        "*" => AttrTest::Contains(value),
        "|" => AttrTest::Dash(value),
        _ => return None,
    };
    Some(Part::Attr(key.trim().to_ascii_lowercase().into(), test))
}

impl AttrTest {
    fn matches(&self, value: &str) -> bool {
        match self {
            Self::Exists => true,
            Self::Equals(want) => value == &**want,
            Self::Word(want) => value.split_ascii_whitespace().any(|word| word == &**want),
            Self::Prefix(want) => !want.is_empty() && value.starts_with(&**want),
            Self::Suffix(want) => !want.is_empty() && value.ends_with(&**want),
            Self::Contains(want) => !want.is_empty() && value.contains(&**want),
            Self::Dash(want) => value
                .strip_prefix(&**want)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('-')),
        }
    }
}

impl Selector {
    /// Parses one selector. Returns `None` if any part is not supported.
    pub fn parse(text: &str) -> Option<Self> {
        let mut text = text.trim();
        let mut last = Compound::parse(&mut text)?;
        let mut rest = Vec::new();
        while !text.is_empty() {
            let trimmed = text.trim_start();
            let combinator = match trimmed.chars().next()? {
                '>' => Combinator::Child,
                '+' => Combinator::Adjacent,
                '~' => Combinator::Sibling,
                _ if trimmed.len() < text.len() => Combinator::Descendant,
                _ => return None,
            };
            text = match combinator {
                Combinator::Descendant => trimmed,
                _ => trimmed[1..].trim_start(),
            };
            let next = Compound::parse(&mut text)?;
            rest.push((combinator, std::mem::replace(&mut last, next)));
        }
        rest.reverse();
        let specificity =
            last.specificity() + rest.iter().map(|(_, c)| c.specificity()).sum::<u32>();
        Some(Self {
            last,
            rest,
            specificity,
        })
    }

    pub fn key(&self) -> Key {
        let mut key = self.last.tag.clone().map_or(Key::Any, Key::Tag);
        for part in &self.last.parts {
            match part {
                Part::Id(id) => return Key::Id(id.clone()),
                Part::Class(class) => key = Key::Class(class.clone()),
                _ => {}
            }
        }
        key
    }

    pub fn matches(&self, doc: &Document, id: NodeId) -> bool {
        doc.element(id)
            .is_some_and(|element| self.last.matches(doc, id, element))
            && Self::matches_rest(&self.rest, doc, id)
    }

    fn matches_rest(rest: &[(Combinator, Compound)], doc: &Document, id: NodeId) -> bool {
        let Some(((combinator, compound), rest)) = rest.split_first() else {
            return true;
        };
        let step = |id: NodeId| match combinator {
            Combinator::Descendant | Combinator::Child => doc.parent(id),
            Combinator::Adjacent | Combinator::Sibling => doc.prev_element(id),
        };
        let mut current = step(id);
        while let Some(candidate) = current {
            if doc
                .element(candidate)
                .is_some_and(|element| compound.matches(doc, candidate, element))
                && Self::matches_rest(rest, doc, candidate)
            {
                return true;
            }
            if matches!(combinator, Combinator::Child | Combinator::Adjacent) {
                return false;
            }
            current = step(candidate);
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(selector: &str) -> usize {
        let doc = fang_html::parse(
            "<div id=a class='x y'><p>1<p lang=en-US>2<a href=/q.pdf>3</a></div><p><a>4</a>",
        );
        let selector = Selector::parse(selector).expect(selector);
        doc.ids().filter(|id| selector.matches(&doc, *id)).count()
    }

    #[test]
    fn matches_elements() {
        for (selector, expected) in [
            ("p", 3),
            ("*", 9),
            ("#a", 1),
            ("div.x.y", 1),
            ("div.z", 0),
            ("div p", 2),
            ("body > p", 1),
            ("p + p", 1),
            ("div ~ p", 1),
            ("a:link", 1),
            ("p:first-child", 1),
            ("p:last-child", 2),
            ("[href$=pdf]", 1),
            ("[lang|='en']", 1),
            ("body div>p a", 1),
            (":root", 1),
        ] {
            assert_eq!(count(selector), expected, "{selector}");
        }
    }

    #[test]
    fn rejects_unsupported() {
        for text in [
            "",
            "p:hover",
            "p::before",
            "p >",
            "> p",
            ".",
            "p:not(a)",
            "a[b",
            "p,a",
            "p!",
        ] {
            assert_eq!(Selector::parse(text), None, "{text}");
        }
    }

    #[test]
    fn orders_by_specificity() {
        let of = |text| Selector::parse(text).unwrap().specificity;
        assert!(of("#a") > of(".a.b.c p"));
        assert!(of(".a") > of("html body p"));
    }
}
