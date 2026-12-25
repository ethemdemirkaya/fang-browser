use crate::state::{State, States};
use fang_dom::{Document, Element, Namespace, NodeData, NodeId};
use std::cell::{Cell, OnceCell};
use std::collections::HashMap;

/// `:not(:is(...))` nesting deeper than this is rejected.
const MAX_NESTING: usize = 8;
/// Elements visited while matching one selector. Without a limit, a selector such as
/// `* ~ * ~ x` takes quadratic time on a long list.
const MAX_STEPS: u32 = 4096;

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
    /// The element that a search started from, or the root.
    Scope,
    Empty,
    /// Depends on what the person does with the page.
    State(State),
    Nth(Nth),
    /// `:is()` and `:where()`.
    Is(Box<[Selector]>, bool),
    Not(Box<[Selector]>),
    /// Selectors that start from this element, and whether they look behind it instead of
    /// inside of it.
    Has(Box<[(bool, Selector)]>),
    /// States that no element has here, such as `:visited`.
    Never,
    Always,
}

/// `an + b`, counted from the start or the end, among all siblings or those of one type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Nth {
    step: i32,
    offset: i32,
    from_end: bool,
    of_type: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pseudo {
    Before,
    After,
    FirstLetter,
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
    /// Large and small letters are the same.
    Folded(Box<AttrTest>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Compound {
    tag: Option<Box<str>>,
    parts: Vec<Part>,
}

/// A set of ids, classes and tag names that may wrongly contain more than was added.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct NameSet([u64; 4]);

impl NameSet {
    fn add(&mut self, kind: char, name: &str) {
        // FNV-1a: short, and good enough to spread names over 256 bits.
        let bytes = std::iter::once(kind as u8).chain(name.bytes());
        let hash = bytes.fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
        let bit = hash >> 56;
        self.0[(bit / 64) as usize] |= 1 << (bit % 64);
    }

    /// Adds all names of an element.
    pub fn add_element(&mut self, element: &Element) {
        self.add('t', &element.name);
        if let Some(id) = element.attr("id") {
            self.add('#', id);
        }
        let classes = element.attr("class").unwrap_or("");
        for class in classes.split_ascii_whitespace() {
            self.add('.', class);
        }
    }

    fn contains(&self, other: &Self) -> bool {
        self.0
            .iter()
            .zip(&other.0)
            .all(|(own, other)| own & other == *other)
    }
}

/// One selector, stored from right to left because it is matched that way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Selector {
    last: Compound,
    rest: Vec<(Combinator, Compound)>,
    /// Names that some ancestor of the element must have.
    above: NameSet,
    pub specificity: u32,
    pub pseudo: Option<Pseudo>,
}

/// The cheapest thing an element must have for a selector to match it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Key<'a> {
    Id(&'a str),
    Class(&'a str),
    Tag(&'a str),
    Any,
}

/// Place of an element among its siblings, from the start and from the end, from 1.
type Place = (u32, u32);

/// The document plus facts that would be slow to look up for every selector.
pub(crate) struct Matcher<'a> {
    pub doc: &'a Document,
    states: &'a dyn States,
    places: [OnceCell<Vec<Place>>; 2],
    steps: Cell<u32>,
    scope: Cell<Option<NodeId>>,
}

impl<'a> Matcher<'a> {
    pub fn new(doc: &'a Document, states: &'a dyn States) -> Self {
        Self {
            doc,
            states,
            places: Default::default(),
            steps: Cell::new(0),
            scope: Cell::new(None),
        }
    }

    pub fn scoped(self, scope: Option<NodeId>) -> Self {
        self.scope.set(scope);
        self
    }

    /// Counts all siblings at once: doing it per element is quadratic for long lists.
    fn place(&self, id: NodeId, of_type: bool) -> Place {
        let place = self.places[usize::from(of_type)].get_or_init(|| {
            let mut places = vec![(0, 0); self.doc.len()];
            let mut totals: HashMap<&str, u32> = HashMap::new();
            for parent in self.doc.ids() {
                totals.clear();
                let elements = || {
                    self.doc.children(parent).filter_map(|child| {
                        let name = &*self.doc.element(child)?.name;
                        Some((child, if of_type { name } else { "" }))
                    })
                };
                for (child, name) in elements() {
                    let total = totals.entry(name).or_default();
                    *total += 1;
                    places[child.index()].0 = *total;
                }
                for (child, name) in elements() {
                    let place = &mut places[child.index()];
                    place.1 = totals[name] + 1 - place.0;
                }
            }
            places
        })[id.index()];
        if place != (0, 0) {
            return place;
        }
        // It is not in the document.
        let alike = |other: &NodeId| {
            let name = |id| self.doc.element(id).map(|e| &e.name);
            !of_type || name(*other) == name(id)
        };
        let count = |step: fn(&Document, NodeId) -> Option<NodeId>| {
            let others = std::iter::successors(step(self.doc, id), |id| step(self.doc, *id));
            others.take(MAX_STEPS as usize).filter(alike).count() as u32 + 1
        };
        (count(Document::prev_element), count(Document::next_element))
    }
}

fn is_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_' || !c.is_ascii()
}

/// Reads a name. Characters after a backslash belong to it too, as in `.md\:flex`.
fn name(text: &mut &str) -> Option<String> {
    let mut name = String::new();
    let mut chars = text.char_indices().peekable();
    let mut end = text.len();
    while let Some((at, char)) = chars.next() {
        if char != '\\' {
            if !is_name(char) {
                end = at;
                break;
            }
            // A name does not begin with a number.
            if char.is_ascii_digit() && matches!(name.as_str(), "" | "-") {
                return None;
            }
            name.push(char);
            continue;
        }
        let (mut code, mut digits) = (0, 0);
        while digits < 6
            && let Some(digit) = chars.peek().and_then(|(_, char)| char.to_digit(16))
        {
            code = code * 16 + digit;
            digits += 1;
            chars.next();
        }
        if digits > 0 {
            name.push(
                char::from_u32(code)
                    .filter(|c| *c != '\0')
                    .unwrap_or('\u{fffd}'),
            );
            // One space ends the number.
            chars.next_if(|(_, char)| char.is_ascii_whitespace());
        } else {
            name.push(chars.next().map(|(_, char)| char).filter(|c| *c != '\n')?);
        }
    }
    *text = &text[end..];
    (!name.is_empty()).then_some(name)
}

/// Reads `(...)` at the start of `text` and returns the inside.
fn brackets<'a>(text: &mut &'a str) -> Option<&'a str> {
    let inner = text.strip_prefix('(')?;
    let end = crate::parser::find(inner, b")");
    *text = inner.get(end + 1..)?;
    Some(&inner[..end])
}

impl Nth {
    const FIRST: Self = Self {
        step: 0,
        offset: 1,
        from_end: false,
        of_type: false,
    };

    fn parse(text: &str) -> Option<Self> {
        let text: String = text.to_ascii_lowercase().split_whitespace().collect();
        let (step, offset) = match text.as_str() {
            "odd" => (2, 1),
            "even" => (2, 0),
            _ => match text.split_once('n') {
                Some((step, offset)) => (
                    match step {
                        "" | "+" => 1,
                        "-" => -1,
                        _ => step.parse().ok()?,
                    },
                    if offset.is_empty() {
                        0
                    } else {
                        offset.parse().ok()?
                    },
                ),
                None => (0, text.parse().ok()?),
            },
        };
        Some(Self {
            step,
            offset,
            ..Self::FIRST
        })
    }

    fn matches(self, place: Place) -> bool {
        let at = if self.from_end { place.1 } else { place.0 };
        let away = i64::from(at) - i64::from(self.offset);
        match i64::from(self.step) {
            0 => away == 0,
            step => away % step == 0 && away / step >= 0,
        }
    }
}

/// Parses a selector inside of `:has()`, which can start with a combinator.
fn relative(text: &str, nesting: usize) -> Option<(bool, Selector)> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let behind = text.starts_with(['+', '~']);
    let selector = Selector::parse_nested(&format!(":scope {text}"), nesting)?;
    Some((behind, selector))
}

/// Parses the pseudo-class `name`. Its arguments are taken from `text`.
fn pseudo_class(name: &str, text: &mut &str, nesting: usize) -> Option<Vec<Part>> {
    let last = Nth {
        from_end: true,
        ..Nth::FIRST
    };
    let typed = |nth| Nth {
        of_type: true,
        ..nth
    };
    let one = |part| Some(vec![part]);
    match name {
        "link" | "any-link" => one(Part::Link),
        "root" => one(Part::Root),
        "scope" => one(Part::Scope),
        "defined" => one(Part::Always),
        "has" => {
            let list = crate::parser::split(brackets(text)?, b',');
            let parsed = list.iter().map(|text| relative(text, nesting + 1));
            one(Part::Has(parsed.collect::<Option<_>>()?))
        }
        "empty" => one(Part::Empty),
        "hover" => one(Part::State(State::Hover)),
        "active" => one(Part::State(State::Active)),
        "focus" => one(Part::State(State::Focus)),
        "focus-visible" => one(Part::State(State::FocusVisible)),
        "focus-within" => one(Part::State(State::FocusWithin)),
        "checked" => one(Part::State(State::Checked)),
        "disabled" => one(Part::State(State::Disabled)),
        "enabled" => one(Part::State(State::Enabled)),
        "required" => one(Part::State(State::Required)),
        "optional" => one(Part::State(State::Optional)),
        "read-only" => one(Part::State(State::ReadOnly)),
        "read-write" => one(Part::State(State::ReadWrite)),
        "placeholder-shown" => one(Part::State(State::PlaceholderShown)),
        "valid" => one(Part::State(State::Valid)),
        "invalid" => one(Part::State(State::Invalid)),
        "first-child" => one(Part::Nth(Nth::FIRST)),
        "last-child" => one(Part::Nth(last)),
        "first-of-type" => one(Part::Nth(typed(Nth::FIRST))),
        "last-of-type" => one(Part::Nth(typed(last))),
        "only-child" => Some(vec![Part::Nth(Nth::FIRST), Part::Nth(last)]),
        "only-of-type" => Some(vec![Part::Nth(typed(Nth::FIRST)), Part::Nth(typed(last))]),
        "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type" => {
            one(Part::Nth(Nth {
                from_end: name.contains("last"),
                of_type: name.ends_with("type"),
                ..Nth::parse(brackets(text)?)?
            }))
        }
        "is" | "where" | "matches" | "-webkit-any" | "not" => {
            let list = crate::parser::split(brackets(text)?, b',');
            let parsed = list
                .iter()
                .map(|text| Selector::parse_nested(text, nesting + 1));
            if name == "not" {
                // One unknown selector makes the whole rule invalid.
                return one(Part::Not(parsed.collect::<Option<_>>()?));
            }
            one(Part::Is(parsed.flatten().collect(), name != "where"))
        }
        "visited" | "target" | "fullscreen" | "modal" | "popover-open" | "indeterminate"
        | "autofill" | "user-valid" | "user-invalid" => one(Part::Never),
        _ => None,
    }
}

impl Compound {
    fn parse(text: &mut &str, nesting: usize) -> Option<Self> {
        let mut out = Self::default();
        let universal = text.starts_with('*');
        if universal {
            *text = &text[1..];
        } else if text.starts_with(|c| is_name(c) || c == '\\') {
            out.tag = Some(name(text)?.to_ascii_lowercase().into());
        }
        while let Some(kind) = text.chars().next() {
            match kind {
                // Pseudo-elements were already removed from the end.
                ':' if text.starts_with("::") => return None,
                '#' | '.' | ':' => {
                    *text = &text[1..];
                    let word = name(text)?;
                    match kind {
                        '#' => out.parts.push(Part::Id(word.into())),
                        '.' => out.parts.push(Part::Class(word.into())),
                        _ => {
                            let word = word.to_ascii_lowercase();
                            out.parts.extend(pseudo_class(&word, text, nesting)?);
                        }
                    }
                }
                '[' => {
                    let mut quote = None;
                    // Names of fields such as "user[mail]" have brackets too.
                    let end = text.find(|char| match quote {
                        Some(open) => {
                            quote = quote.filter(|_| char != open);
                            false
                        }
                        None => {
                            quote = Some(char).filter(|char| matches!(char, '"' | '\''));
                            char == ']'
                        }
                    })?;
                    out.parts.push(attribute(&text[1..end])?);
                    *text = &text[end + 1..];
                }
                _ => break,
            }
        }
        (universal || out.tag.is_some() || !out.parts.is_empty()).then_some(out)
    }

    fn matches(&self, with: &Matcher, id: NodeId, element: &Element) -> bool {
        let doc = with.doc;
        let any = |list: &[Selector]| list.iter().any(|s| s.matches_nested(with, id));
        self.tag.as_ref().is_none_or(|tag| {
            *tag == element.name
                // Names such as "linearGradient" are compared like those of HTML.
                || element.namespace != Namespace::Html && tag.eq_ignore_ascii_case(&element.name)
        }) && self.parts.iter().all(|part| match part {
            Part::Id(value) => element.attr("id") == Some(value),
            Part::Class(value) => element.has_class(value),
            Part::Attr(key, test) => element.attr(key).is_some_and(|v| test.matches(v)),
            Part::Link => &*element.name == "a" && element.attr("href").is_some(),
            Part::Root => doc.parent(id) == Some(doc.root()),
            Part::Scope => match with.scope.get() {
                Some(scope) => scope == id,
                None => doc.parent(id) == Some(doc.root()),
            },
            Part::Has(list) => list
                .iter()
                .any(|(behind, s)| s.starts_at(with, id, *behind)),
            Part::Empty => doc.children(id).all(|child| match doc.data(child) {
                NodeData::Text(text) => text.is_empty(),
                NodeData::Comment(_) => true,
                _ => false,
            }),
            Part::State(state) => with.states.is(doc, id, *state),
            Part::Nth(nth) => nth.matches(with.place(id, nth.of_type)),
            Part::Is(list, _) => any(list),
            Part::Not(list) => !any(list),
            Part::Never => false,
            Part::Always => true,
        })
    }

    /// Whether anything in it asks for this state.
    fn asks(&self, state: State) -> bool {
        self.parts.iter().any(|part| match part {
            Part::State(own) => *own == state,
            Part::Is(list, _) | Part::Not(list) => list
                .iter()
                .flat_map(Selector::compounds)
                .any(|compound| compound.asks(state)),
            Part::Has(list) => list
                .iter()
                .flat_map(|(_, selector)| selector.compounds())
                .any(|compound| compound.asks(state)),
            _ => false,
        })
    }

    /// Whether the element may look different when it gets or loses this state.
    pub fn reacts(&self, with: &Matcher, id: NodeId, element: &Element, state: State) -> bool {
        // Leaves out the parts that ask for the state, so it can answer too often with yes.
        let rest = Self {
            tag: self.tag.clone(),
            parts: (self.parts.iter())
                .filter(|part| {
                    let part = Self {
                        tag: None,
                        parts: vec![(*part).clone()],
                    };
                    !part.asks(state)
                })
                .cloned()
                .collect(),
        };
        self.asks(state) && rest.matches(with, id, element)
    }

    fn add_names(&self, names: &mut NameSet) {
        if let Some(tag) = &self.tag {
            names.add('t', tag);
        }
        for part in &self.parts {
            match part {
                Part::Id(id) => names.add('#', id),
                Part::Class(class) => names.add('.', class),
                _ => {}
            }
        }
    }

    fn specificity(&self) -> u32 {
        let most = |list: &[Selector]| list.iter().map(|s| s.specificity).max().unwrap_or(0);
        let parts = self.parts.iter().map(|part| match part {
            Part::Id(_) => 1 << 20,
            Part::Is(list, true) | Part::Not(list) => most(list),
            // `:scope` was added to each of them.
            Part::Has(list) => {
                let list = list.iter().map(|(_, s)| s.specificity);
                list.max().unwrap_or(0).saturating_sub(1 << 10)
            }
            Part::Is(_, false) => 0,
            _ => 1 << 10,
        });
        parts.fold(u32::from(self.tag.is_some()), u32::saturating_add)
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
    let right = right.trim();
    let quote = right
        .chars()
        .next()
        .filter(|first| matches!(first, '"' | '\''));
    let (value, flag) = match quote {
        Some(quote) => right[1..].rsplit_once(quote)?,
        None => right.split_once(' ').unwrap_or((right, "")),
    };
    let flag = flag.trim();
    let left = left.trim();
    let key = left.trim_end_matches(['~', '^', '$', '*', '|']);
    let sign = &left[key.len()..];
    let key = key.trim().to_ascii_lowercase();
    let fold = match flag {
        // HTML does not care how the types of its elements are written.
        "" => key == "type",
        _ => flag.eq_ignore_ascii_case("i"),
    };
    if !fold && !matches!(flag, "" | "s" | "S") {
        return None;
    }
    let value: Box<str> = if fold {
        value.to_ascii_lowercase().into()
    } else {
        value.into()
    };
    let test = match sign {
        "" => AttrTest::Equals(value),
        "~" => AttrTest::Word(value),
        "^" => AttrTest::Prefix(value),
        "$" => AttrTest::Suffix(value),
        "*" => AttrTest::Contains(value),
        "|" => AttrTest::Dash(value),
        _ => return None,
    };
    let test = if fold {
        AttrTest::Folded(Box::new(test))
    } else {
        test
    };
    Some(Part::Attr(key.into(), test))
}

impl AttrTest {
    fn matches(&self, value: &str) -> bool {
        match self {
            Self::Exists => true,
            Self::Folded(test) => match &**test {
                Self::Equals(want) => value.eq_ignore_ascii_case(want),
                test => test.matches(&value.to_ascii_lowercase()),
            },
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

/// Result of matching the part of a selector that lies left of an element.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Found {
    Yes,
    /// Another candidate may still match.
    NotHere,
    /// No other sibling can match, but an ancestor may.
    NoSibling,
    /// Nothing further up can match, so the search can stop.
    Nowhere,
}

/// Splits `::before` and similar from the end. The old form has one colon.
fn split_pseudo(text: &str) -> (&str, Option<Pseudo>) {
    if let Some((left, word)) = text.rsplit_once(':') {
        let pseudo = match word.to_ascii_lowercase().as_str() {
            "before" => Pseudo::Before,
            "after" => Pseudo::After,
            "first-letter" => Pseudo::FirstLetter,
            _ => return (text, None),
        };
        if left.ends_with('\\') {
            return (text, None);
        }
        return (left.strip_suffix(':').unwrap_or(left), Some(pseudo));
    }
    (text, None)
}

impl Selector {
    /// Parses one selector. Returns `None` if any part is not supported.
    pub fn parse(text: &str) -> Option<Self> {
        let (left, pseudo) = split_pseudo(text.trim());
        // "::before" alone, or after a combinator, belongs to any element.
        let text = match pseudo {
            Some(_) if left.is_empty() || left.ends_with([' ', '>', '+', '~']) => {
                format!("{left}*")
            }
            _ => left.into(),
        };
        let mut selector = Self::parse_nested(&text, 0)?;
        selector.specificity = selector
            .specificity
            .saturating_add(u32::from(pseudo.is_some()));
        selector.pseudo = pseudo;
        Some(selector)
    }

    fn parse_nested(text: &str, nesting: usize) -> Option<Self> {
        if nesting > MAX_NESTING {
            return None;
        }
        let mut text = text.trim();
        let mut last = Compound::parse(&mut text, nesting)?;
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
            let next = Compound::parse(&mut text, nesting)?;
            rest.push((combinator, std::mem::replace(&mut last, next)));
        }
        rest.reverse();
        rest.shrink_to_fit();
        let specificity = rest
            .iter()
            .map(|(_, compound)| compound.specificity())
            .fold(last.specificity(), u32::saturating_add);
        let mut above = NameSet::default();
        for (combinator, compound) in &rest {
            // Ancestors of a sibling are ancestors of the element too.
            if matches!(combinator, Combinator::Descendant | Combinator::Child) {
                compound.add_names(&mut above);
            }
        }
        Some(Self {
            last,
            rest,
            above,
            specificity,
            pseudo: None,
        })
    }

    fn compounds(&self) -> impl Iterator<Item = &Compound> {
        std::iter::once(&self.last).chain(self.rest.iter().map(|(_, compound)| compound))
    }

    /// The parts that can start or stop to match without a change of the document.
    pub fn changing(&self) -> impl Iterator<Item = &Compound> {
        const STATES: [State; 9] = [
            State::Hover,
            State::Active,
            State::Focus,
            State::FocusVisible,
            State::FocusWithin,
            State::Checked,
            State::PlaceholderShown,
            State::Valid,
            State::Invalid,
        ];
        self.compounds()
            .filter(|compound| STATES.iter().any(|state| compound.asks(*state)))
    }

    pub fn key(&self) -> Key<'_> {
        let mut key = self.last.tag.as_deref().map_or(Key::Any, Key::Tag);
        for part in &self.last.parts {
            match part {
                Part::Id(id) => return Key::Id(id),
                Part::Class(class) => key = Key::Class(class),
                _ => {}
            }
        }
        key
    }

    /// Quick test that sorts out most selectors: `above` has the names of all ancestors.
    pub fn may_match(&self, above: &NameSet) -> bool {
        above.contains(&self.above)
    }

    /// Whether the selector matches the element. `::before` and `::after` are ignored.
    pub fn matches(&self, with: &Matcher, id: NodeId) -> bool {
        with.steps.set(MAX_STEPS);
        self.matches_nested(with, id)
    }

    fn matches_nested(&self, with: &Matcher, id: NodeId) -> bool {
        with.doc
            .element(id)
            .is_some_and(|element| self.last.matches(with, id, element))
            && Self::matches_rest(&self.rest, with, id) == Found::Yes
    }

    /// Whether something in or behind `top` matches, for `:has()`.
    fn starts_at(&self, with: &Matcher, top: NodeId, behind: bool) -> bool {
        let doc = with.doc;
        let before = with.scope.replace(Some(top));
        let found = |id: NodeId| {
            let Some(steps) = with.steps.get().checked_sub(1) else {
                return false;
            };
            with.steps.set(steps);
            self.matches_nested(with, id)
        };
        let found = if behind {
            let siblings = std::iter::successors(doc.next_element(top), |id| doc.next_element(*id));
            let limit = MAX_STEPS as usize;
            (siblings.take(limit)).any(|id| doc.subtree(id).take(limit).any(found))
        } else {
            doc.subtree(top).skip(1).take(MAX_STEPS as usize).any(found)
        };
        with.scope.set(before);
        found
    }

    fn matches_rest(rest: &[(Combinator, Compound)], with: &Matcher, id: NodeId) -> Found {
        let Some(((combinator, compound), rest)) = rest.split_first() else {
            return Found::Yes;
        };
        let doc = with.doc;
        let up = matches!(combinator, Combinator::Descendant | Combinator::Child);
        let step = |id: NodeId| {
            if up {
                doc.parent(id)
            } else {
                doc.prev_element(id)
            }
        };
        let mut current = step(id);
        while let Some(candidate) = current {
            let Some(steps) = with.steps.get().checked_sub(1) else {
                return Found::Nowhere;
            };
            with.steps.set(steps);
            if doc
                .element(candidate)
                .is_some_and(|element| compound.matches(with, candidate, element))
            {
                let found = Self::matches_rest(rest, with, candidate);
                // What cannot be found from here cannot be found from further away either.
                if matches!(found, Found::Yes | Found::Nowhere) || found == Found::NoSibling && !up
                {
                    return found;
                }
            }
            if matches!(combinator, Combinator::Child | Combinator::Adjacent) {
                return Found::NotHere;
            }
            current = step(candidate);
        }
        if up { Found::Nowhere } else { Found::NoSibling }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Untouched;

    fn count(selector: &str) -> usize {
        let doc = fang_html::parse(
            "<div id=a class='x y'><p>1<p lang=en-US>2<a href=/q.pdf>3</a></div><p><a>4</a>",
        );
        let selector = Selector::parse(selector).expect(selector);
        let matcher = Matcher::new(&doc, &Untouched);
        let ids = doc.ids();
        let found = ids.filter(|id| selector.matches(&matcher, *id));
        let above = |id| {
            let mut names = NameSet::default();
            let parents = std::iter::successors(doc.parent(id), |id| doc.parent(*id));
            parents
                .filter_map(|id| doc.element(id))
                .for_each(|element| names.add_element(element));
            names
        };
        found
            .inspect(|id| assert!(selector.may_match(&above(*id))))
            .count()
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
            ("p:not(:first-child)", 2),
            ("p:not(.a, div > p)", 1),
            ("p:not(:hover)", 3),
            ("a:hover", 0),
            (":is(p, a, ..)", 5),
            (":where(#a) a", 1),
            ("body > :nth-child(2)", 1),
            ("p:nth-child(odd)", 1),
            ("p:nth-child( 2n + 2 )", 2),
            ("p:nth-child(-n+1)", 1),
            ("p:nth-last-child(1)", 2),
            ("p:first-of-type", 2),
            ("p:only-of-type", 1),
            ("a:only-child", 2),
            ("p:empty", 0),
            ("html p + p > a", 1),
            ("[lang='EN-us' i]", 1),
            ("[href$=PDF i]", 1),
            ("[href$=PDF]", 0),
            ("p:not([a='x]y'])", 3),
        ] {
            assert_eq!(count(selector), expected, "{selector}");
        }
    }

    #[test]
    fn rejects_unsupported() {
        for text in [
            "",
            "p:nope",
            "p::selection",
            "p::before::after",
            "p:not(::before)",
            "p:not(:nope)",
            "p:nth-child(",
            "p:nth-child(n n)",
            "p:nth-child(99999999999)",
            "p >",
            "> p",
            ".",
            "a[b",
            "a[b='c]",
            "a[b=c x]",
            "p,a",
            "p!",
        ] {
            assert_eq!(Selector::parse(text), None, "{text}");
        }
    }

    #[test]
    fn reads_escaped_names() {
        let named = |text| {
            Selector::parse(text).map(|found| match found.key() {
                Key::Class(name) | Key::Id(name) | Key::Tag(name) => name.to_string(),
                Key::Any => String::new(),
            })
        };
        for (text, name) in [
            (r".md\:flex", "md:flex"),
            (r".w-1\/2:hover", "w-1/2"),
            (r".md\:after", "md:after"),
            (r"#\31 23", "123"),
            (r"#\31 23 .\000061b", "ab"),
            (r"\64iv", "div"),
            (r".top-\[3px\]::before", "top-[3px]"),
        ] {
            assert_eq!(named(text).as_deref(), Some(name), "{text}");
        }
        for text in [".1a", "#1", ".-1", ".\\"] {
            assert_eq!(named(text), None, "{text}");
        }
    }

    #[test]
    fn orders_by_specificity() {
        let of = |text| Selector::parse(text).unwrap().specificity;
        assert!(of("#a") > of(".a.b.c p"));
        assert!(of(".a") > of("html body p"));
        assert_eq!(of("p:not(#a)"), of("p#a"));
        assert_eq!(of("p:where(#a)"), of("p"));
        assert_eq!(of("p:is(.a, b)"), of("p.a"));
    }

    #[test]
    fn finds_pseudo_elements() {
        let of = |text| Selector::parse(text).unwrap().pseudo;
        assert_eq!(of("p::before"), Some(Pseudo::Before));
        assert_eq!(of("p > :after"), Some(Pseudo::After));
        assert_eq!(of("::after"), Some(Pseudo::After));
        assert_eq!(of("p"), None);
    }

    #[test]
    fn names_that_look_like_codes_end_at_a_space() {
        for text in [".a12 ul", "#b *", ".c1 .d", "#\\31 a .b", ".x\\61 b"] {
            assert!(Selector::parse(text).is_some(), "{text}");
        }
        let selector = Selector::parse(".a12 ul").unwrap();
        assert_eq!(selector.compounds().count(), 2);
        let selector = Selector::parse(".x\\61 b").unwrap();
        assert_eq!(selector.compounds().count(), 1);
    }

    #[test]
    fn limits_hostile_selectors() {
        Selector::parse(&":not(".repeat(10_000));
        Selector::parse(&format!("a{}", ":is(a".repeat(5000)));
        let doc = fang_html::parse(&"<i></i>".repeat(20_000));
        let matcher = Matcher::new(&doc, &Untouched);
        for text in ["b ~ * ~ * ~ i", "i:nth-last-of-type(3)"] {
            let selector = Selector::parse(text).unwrap();
            for id in doc.ids() {
                selector.matches(&matcher, id);
            }
        }
    }
}
