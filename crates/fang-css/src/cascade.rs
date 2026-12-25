//! Finds the rules for every element and computes its final style.

use crate::hints::hints;
use crate::mix::{FIELDS, Field};
use crate::motion::{AllKeyframes, Curve};
use crate::parser::{Declaration, Property, Stylesheet, declarations, find};
use crate::selector::{Compound, Key as Need, Matcher, NameSet, Pseudo};
use crate::state::{State, States, Untouched};
use crate::style::{Content, Display, Draft, Style};
use crate::timeline::Key;
use crate::value::{Units, Viewport};
use crate::vars::{Registry, Vars};
use fang_dom::{Document, Element, Namespace, NodeData, NodeId};
use std::collections::HashMap;
use std::rc::Rc;

/// Styles for a document. Elements with equal styles share one entry.
#[derive(Debug, Default)]
pub struct Styles {
    pub(crate) index: Vec<u32>,
    pub(crate) list: Vec<Style>,
    /// Style and text of `::before` and `::after` boxes.
    pub(crate) generated: HashMap<(NodeId, bool), (u32, Box<str>)>,
    /// Parts of selectors that ask for a [`State`].
    changing: Vec<Compound>,
    /// The element whose background covers the whole window, as it was before.
    pub(crate) canvas: Option<Style>,
    /// This element, and its place in `list`.
    pub(crate) canvas_from: Option<(NodeId, u32)>,
    /// Custom properties for each entry of `list`.
    pub(crate) vars: Vec<Option<Rc<Vars>>>,
    /// For tables with content that is not in a cell.
    cells: HashMap<NodeId, Style>,
    /// What the animations of each entry of `list` do.
    pub(crate) frames: HashMap<u32, Rc<[Frames]>>,
    /// The node at each place of `index`, if something can move.
    pub(crate) ids: Vec<Option<NodeId>>,
    /// Entries of `list` after this one belong to things that move.
    pub(crate) resting: usize,
    /// Boxes with such an entry, and the one that they had before.
    pub(crate) moved: Vec<(Key, u32)>,
}

/// The keyframes of one animation, or nothing if there are none with its name.
pub(crate) type Frames = Vec<Frame>;

#[derive(Debug)]
pub(crate) struct Frame {
    pub at: f32,
    pub curve: Option<Curve>,
    /// What is set here.
    pub fields: Vec<Field>,
    pub style: Style,
}

impl Styles {
    /// What lies behind the whole page. The element that it comes from does not have it.
    pub fn canvas(&self) -> Option<&Style> {
        self.canvas.as_ref()
    }

    /// The cell that has to be made for content directly in a table.
    pub fn cell(&self, table: NodeId) -> Option<&Style> {
        self.cells.get(&table)
    }

    /// Style of an element. Text nodes get the style of their parent.
    pub fn get(&self, id: NodeId) -> &Style {
        // Nodes that a script has added since then have none yet.
        let index = self.index.get(id.index()).copied().unwrap_or(0);
        &self.list[index as usize]
    }

    /// Value of a property such as `--color` for an element.
    pub fn custom(&self, id: NodeId, name: &str) -> Option<&str> {
        let index = *self.index.get(id.index())?;
        self.vars[index as usize].as_ref()?.get(name)
    }

    /// The box before the content of an element, made by `::before`.
    pub fn before(&self, id: NodeId) -> Option<(&Style, &str)> {
        self.generated(id, false)
    }

    /// The box after the content of an element, made by `::after`.
    pub fn after(&self, id: NodeId) -> Option<(&Style, &str)> {
        self.generated(id, true)
    }

    fn generated(&self, id: NodeId, after: bool) -> Option<(&Style, &str)> {
        let (style, text) = self.generated.get(&(id, after))?;
        Some((&self.list[*style as usize], text))
    }

    /// Whether styles may change when these elements get or lose a state.
    pub fn reacts(
        &self,
        doc: &Document,
        states: &dyn States,
        state: State,
        ids: impl IntoIterator<Item = NodeId>,
    ) -> bool {
        if self.changing.is_empty() {
            return false;
        }
        let matcher = Matcher::new(doc, states);
        ids.into_iter().any(|id| {
            let Some(element) = doc.element(id) else {
                return false;
            };
            let mut parts = self.changing.iter();
            parts.any(|part| part.reacts(&matcher, id, element, state))
        })
    }

    pub fn distinct(&self) -> usize {
        self.list.len()
    }
}

/// Elements deeper than this are not shown. The parser stops at 256.
const MAX_DEPTH: usize = 280;

/// More keyframes of all elements together than this are ignored.
const MAX_FRAMES: usize = 5000;

/// Position of a rule: the sheet and the rule number in it.
type RuleRef = (u32, u32);

/// Rules sorted by what an element needs to match them.
#[derive(Default)]
struct RuleMap<'a> {
    ids: HashMap<&'a str, Vec<RuleRef>>,
    classes: HashMap<&'a str, Vec<RuleRef>>,
    tags: HashMap<&'a str, Vec<RuleRef>>,
    any: Vec<RuleRef>,
}

impl<'a> RuleMap<'a> {
    fn add(&mut self, key: Need<'a>, rule: RuleRef) {
        match key {
            Need::Id(id) => self.ids.entry(id).or_default().push(rule),
            Need::Class(class) => self.classes.entry(class).or_default().push(rule),
            Need::Tag(tag) => self.tags.entry(tag).or_default().push(rule),
            Need::Any => self.any.push(rule),
        }
    }

    fn candidates<'s>(&'s self, element: &'s Element) -> impl Iterator<Item = RuleRef> + 's {
        let ids = element.attr("id").and_then(|id| self.ids.get(id));
        let classes = element.attr("class").unwrap_or("");
        let classes = classes.split_ascii_whitespace();
        ids.into_iter()
            .chain(classes.filter_map(|class| self.classes.get(class)))
            .chain(self.tags.get(&*element.name))
            .chain(std::iter::once(&self.any))
            .flatten()
            .copied()
    }
}

/// Everything that decides a style: the parent's style, the matching rules, and old
/// attributes. Equal inputs give equal styles, so most elements need no new work.
type Inputs = (u32, Vec<RuleRef>, Vec<Declaration>);

struct Cascade<'a> {
    sheets: Vec<&'a Stylesheet>,
    rules: RuleMap<'a>,
    /// Rules for `::before` and `::after`.
    pseudo_rules: [RuleMap<'a>; 2],
    units: Units,
    /// Strength of the layers of each sheet. The first one is outside all layers.
    layers: Vec<Vec<u32>>,
    list: Vec<Style>,
    /// Custom properties for each entry of `list`.
    vars: Vec<Option<Rc<Vars>>>,
    registry: Registry,
    known: HashMap<Inputs, u32>,
    keyframes: Vec<&'a AllKeyframes>,
    frames: HashMap<u32, Rc<[Frames]>>,
    /// Number of all keyframes in `frames`.
    frame_count: usize,
}

impl<'a> Cascade<'a> {
    fn new(sheets: Vec<&'a Stylesheet>, viewport: Viewport) -> Self {
        let mut rules = RuleMap::default();
        let mut pseudo_rules = [RuleMap::default(), RuleMap::default()];
        for (s, sheet) in sheets.iter().enumerate() {
            for (r, rule) in sheet.rules.iter().enumerate() {
                let map = match rule.selector.pseudo {
                    None => &mut rules,
                    Some(Pseudo::Before) => &mut pseudo_rules[0],
                    Some(Pseudo::After) => &mut pseudo_rules[1],
                };
                map.add(rule.selector.key(), (s as u32, r as u32));
            }
        }
        let registry = sheets.iter().flat_map(|sheet| &sheet.registry);
        let registry = registry.map(|(name, known)| (name.clone(), known.clone()));
        let keyframes = sheets.iter().map(|sheet| &sheet.keyframes);
        Self {
            keyframes: keyframes.filter(|all| !all.is_empty()).collect(),
            frames: HashMap::new(),
            frame_count: 0,
            registry: registry.collect(),
            layers: layers(&sheets),
            sheets,
            rules,
            pseudo_rules,
            units: Units {
                em: 16.0,
                rem: 16.0,
                viewport,
            },
            list: vec![Style::initial()],
            vars: vec![None],
            known: HashMap::new(),
        }
    }

    /// A style for elements that are not shown.
    fn nothing(&mut self) -> u32 {
        let mut style = Style::initial();
        style.display = Display::None;
        self.store(style, None, 0)
    }

    /// Matching rules, weakest first.
    fn matching(
        &self,
        rules: &RuleMap,
        with: &Matcher,
        id: NodeId,
        element: &Element,
        above: &NameSet,
    ) -> Vec<RuleRef> {
        let mut found: Vec<_> = rules
            .candidates(element)
            .filter_map(|(s, r)| {
                let rule = &self.sheets[s as usize].rules[r as usize];
                let selector = &rule.selector;
                if !selector.may_match(above) || !selector.matches(with, id) {
                    return None;
                }
                let layer = self.layers[s as usize][usize::from(rule.layer)];
                Some((s > 0, layer, selector.specificity, s, r))
            })
            .collect();
        found.sort_unstable();
        found.dedup();
        found.into_iter().map(|(.., s, r)| (s, r)).collect()
    }

    /// Applies declarations on top of the parent's style.
    fn draft(&self, all: &[&Declaration], parent: u32) -> (Draft, Option<Rc<Vars>>) {
        let inherited = Vars::inherited(&self.vars[parent as usize], &self.registry);
        let parent = &self.list[parent as usize];
        let ordered = || {
            let of = |important| all.iter().filter(move |d| d.important == important);
            of(false).chain(of(true))
        };
        let own: HashMap<&str, &str> = ordered()
            .filter_map(|d| match &d.property {
                Property::Custom(name) => Some((&**name, &*d.value)),
                Property::Known(_) => None,
            })
            .collect();
        let vars = if own.is_empty() {
            inherited
        } else {
            Some(Rc::new(Vars::extend(inherited, own, &self.registry)))
        };
        let mut draft = Draft::new(parent, self.units);
        // "em" depends on the font size, sides such as "inline-start" on the direction, and
        // "currentcolor" on the colour.
        for first in [true, false] {
            for d in ordered() {
                let Property::Known(name) = d.property else {
                    continue;
                };
                if matches!(name, "font" | "font-size" | "direction" | "color") != first {
                    continue;
                }
                if d.value.contains("var(") {
                    let value = Vars::expand(vars.as_ref(), &d.value, &self.registry);
                    let value = value.as_deref().map_or("unset", str::trim);
                    draft.apply(name, value, parent, self.units);
                } else {
                    draft.apply(name, &d.value, parent, self.units);
                }
            }
        }
        (draft, vars)
    }

    /// The styles at all keyframes of an element. `all` is what the rules say about it.
    fn frames(&mut self, style: u32, all: &[&Declaration], parent: u32) {
        let own = &self.list[style as usize];
        let Some(motion) = own.motion().filter(|_| !self.keyframes.is_empty()) else {
            return;
        };
        if motion.animations.is_empty()
            || own.display == Display::None
            || self.frames.contains_key(&style)
        {
            return;
        }
        let mut found = Vec::new();
        for animation in &motion.animations {
            // The last sheet with this name counts.
            let mut sheets = self.keyframes.iter().rev();
            let frames = sheets.find_map(|all| all.get(&*animation.name));
            let frames = frames.map_or(&[][..], |frames| &frames[..]);
            self.frame_count += frames.len();
            if self.frame_count > MAX_FRAMES {
                break;
            }
            let frames = frames.iter().map(|frame| {
                // Important rules are stronger than keyframes, and the others weaker.
                let with: Vec<_> = all.iter().copied().chain(&frame.declarations).collect();
                let (draft, _) = self.draft(&with, parent);
                let is_set = |field: &Field| {
                    let mut set = frame.declarations.iter();
                    set.any(
                        |own| matches!(own.property, Property::Known(name) if field.is_in(name)),
                    )
                };
                Frame {
                    at: frame.at,
                    curve: frame.curve.clone(),
                    fields: FIELDS.into_iter().filter(is_set).collect(),
                    style: draft.finish(&self.list[parent as usize]),
                }
            });
            found.push(frames.collect());
        }
        self.frames.insert(style, found.into());
    }

    /// Stores a style, or finds an equal one that was stored recently.
    fn store(&mut self, style: Style, vars: Option<Rc<Vars>>, parent: u32) -> u32 {
        let same_vars = |at: usize| match (&self.vars[at], &vars) {
            (None, None) => true,
            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
            _ => false,
        };
        let recent = self.list.len().saturating_sub(32)..self.list.len();
        let shared = std::iter::once(parent as usize)
            .chain(recent.rev())
            .find(|at| self.list[*at] == style && same_vars(*at));
        shared.unwrap_or_else(|| {
            self.list.push(style);
            self.vars.push(vars);
            self.list.len() - 1
        }) as u32
    }

    fn element(
        &mut self,
        with: &Matcher,
        id: NodeId,
        element: &Element,
        parent: u32,
        above: &NameSet,
    ) -> u32 {
        let found = self.matching(&self.rules, with, id, element, above);
        let hints = hints(with.doc, id, element);
        let inline = element.attr("style").map(declarations).unwrap_or_default();
        let inputs = (parent, found, hints);
        let reusable = inline.is_empty();
        if reusable && let Some(style) = self.known.get(&inputs) {
            return *style;
        }
        let (_, found, hints) = &inputs;
        let own = found.partition_point(|(sheet, _)| *sheet == 0);
        // Kept apart from `self`, which gets the new style.
        let sheets = self.sheets.clone();
        let all: Vec<&Declaration> = declared(&sheets, &found[..own])
            .chain(hints)
            .chain(declared(&sheets, &found[own..]))
            .chain(&inline)
            .collect();
        let (draft, vars) = self.draft(&all, parent);
        let style = draft.finish(&self.list[parent as usize]);
        let style = self.store(style, vars, parent);
        self.frames(style, &all, parent);
        if reusable {
            self.known.insert(inputs, style);
        }
        style
    }

    /// Style and text of `::before` (0) or `::after` (1), if the page sets its content.
    fn pseudo(
        &mut self,
        which: usize,
        with: &Matcher,
        id: NodeId,
        element: &Element,
        parent: u32,
        above: &NameSet,
    ) -> Option<(u32, Box<str>)> {
        let found = self.matching(&self.pseudo_rules[which], with, id, element, above);
        if found.is_empty() {
            return None;
        }
        let sheets = self.sheets.clone();
        let all: Vec<&Declaration> = declared(&sheets, &found).collect();
        let (draft, vars) = self.draft(&all, parent);
        let Content::Value(value) = &draft.content else {
            return None;
        };
        let text = content(value, element)?;
        let style = draft.finish(&self.list[parent as usize]);
        if style.display == Display::None {
            return None;
        }
        let style = self.store(style, vars, parent);
        self.frames(style, &all, parent);
        Some((style, text.into()))
    }
}

/// What these rules say.
fn declared<'s>(
    sheets: &'s [&Stylesheet],
    rules: &'s [RuleRef],
) -> impl Iterator<Item = &'s Declaration> {
    let rules = rules.iter();
    rules.flat_map(|(s, r)| sheets[*s as usize].rules[*r as usize].declarations.iter())
}

/// Puts the layers of all sheets in order. Layers with the same name are one, those seen first
/// are the weakest, and what a layer has inside is weaker than its own rules.
fn layers(sheets: &[&Stylesheet]) -> Vec<Vec<u32>> {
    let mut seen: HashMap<String, u32> = HashMap::new();
    let mut key = |sheet: usize, name: &str| {
        let mut path = String::new();
        let mut key = Vec::new();
        for part in name.split('.') {
            path.push('.');
            path.push_str(part);
            if part.starts_with('?') {
                path.push_str(&format!("/{sheet}"));
            }
            let next = seen.len() as u32;
            key.push(*seen.entry(path.clone()).or_insert(next));
        }
        key.push(u32::MAX);
        key
    };
    let mut keys: Vec<Vec<Vec<u32>>> = Vec::new();
    for (at, sheet) in sheets.iter().enumerate() {
        let own = sheet.layers.iter().map(|name| key(at, name));
        keys.push(std::iter::once(vec![u32::MAX]).chain(own).collect());
    }
    let mut order: Vec<&Vec<u32>> = keys.iter().flatten().collect();
    order.sort_unstable();
    order.dedup();
    let place = |key: &Vec<u32>| order.binary_search(&key).unwrap_or(0) as u32;
    let places = keys.iter().map(|keys| keys.iter().map(place).collect());
    places.collect()
}

/// Text for a value of `content`, or `None` if there is no box.
fn content(value: &str, element: &Element) -> Option<String> {
    let mut out = String::new();
    let mut rest = value.trim();
    if matches!(
        rest.to_ascii_lowercase().as_str(),
        "none" | "normal" | "unset" | "initial" | "inherit"
    ) {
        return None;
    }
    while let Some(first) = rest.chars().next() {
        if matches!(first, '"' | '\'') {
            let body = &rest[1..];
            let end = string_end(body, first);
            unescape(&body[..end], &mut out);
            rest = body.get(end + 1..).unwrap_or("").trim_start();
            continue;
        }
        // The part after the slash is read aloud, not shown.
        if first == '/' {
            break;
        }
        let end = find(rest, b" \t\r\n\"'").max(first.len_utf8());
        let word = &rest[..end];
        if let Some(name) = word.strip_prefix("attr(").and_then(|w| w.strip_suffix(')')) {
            out.push_str(element.attr(name.trim()).unwrap_or(""));
        }
        out.push_str(match word {
            "open-quote" => "“",
            "close-quote" => "”",
            // Pictures and counters are not supported here yet.
            _ => "",
        });
        rest = rest[end..].trim_start();
    }
    Some(out)
}

fn string_end(text: &str, quote: char) -> usize {
    let mut escaped = false;
    text.find(|c| {
        let ends = c == quote && !escaped;
        escaped = c == '\\' && !escaped;
        ends
    })
    .unwrap_or(text.len())
}

/// Resolves escapes such as `\2022` in a CSS string.
pub(crate) fn unescape(text: &str, out: &mut String) {
    let mut chars = text.chars().peekable();
    while let Some(char) = chars.next() {
        if char != '\\' {
            out.push(char);
            continue;
        }
        let mut code = 0;
        let mut digits = 0;
        while digits < 6
            && let Some(digit) = chars.peek().and_then(|c| c.to_digit(16))
        {
            code = code * 16 + digit;
            digits += 1;
            chars.next();
        }
        if digits > 0 {
            out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
            chars.next_if(char::is_ascii_whitespace);
        } else if let Some(next) = chars.next().filter(|c| *c != '\n') {
            out.push(next);
        }
    }
}

fn names_above(doc: &Document, id: NodeId) -> NameSet {
    let mut names = NameSet::default();
    std::iter::successors(doc.parent(id), |id| doc.parent(*id))
        .filter_map(|id| doc.element(id))
        .for_each(|element| names.add_element(element));
    names
}

/// Computes the style of every node. `sheets` are the page's own stylesheets, in order.
pub fn compute(doc: &Document, sheets: &[Stylesheet], viewport: Viewport) -> Styles {
    compute_with(doc, sheets, viewport, &Untouched)
}

/// The parts of the page's selectors that ask for a state, each one once.
fn changing(sheets: &[&Stylesheet]) -> Vec<Compound> {
    let mut found: HashMap<String, &Compound> = HashMap::new();
    for rule in sheets.iter().flat_map(|sheet| &sheet.rules) {
        for part in rule.selector.changing() {
            found.entry(format!("{part:?}")).or_insert(part);
        }
    }
    found.into_values().cloned().collect()
}

/// Like [`compute`], for a page that the person uses.
pub fn compute_with(
    doc: &Document,
    sheets: &[Stylesheet],
    viewport: Viewport,
    states: &dyn States,
) -> Styles {
    let built_in = Stylesheet::parse(include_str!("ua.css"), viewport);
    let sheets: Vec<&Stylesheet> = std::iter::once(&built_in).chain(sheets).collect();
    let mut cascade = Cascade::new(sheets, viewport);
    let matcher = Matcher::new(doc, states);
    let changing = changing(&cascade.sheets);
    let mut index = vec![0; doc.len()];
    let mut generated = HashMap::new();
    let mut cells = HashMap::new();
    // Names of all ancestors, for the open elements only.
    let mut path: Vec<(NodeId, NameSet)> = Vec::new();
    // Parents are always created before their children.
    for id in doc.ids() {
        let Some(parent) = doc.parent(id) else {
            continue;
        };
        let parent_style = index[parent.index()];
        let above = &cascade.list[parent_style as usize];
        let hidden = above.display == Display::None;
        let is_table = matches!(above.display, Display::Table | Display::InlineTable);
        let element = match doc.data(id) {
            // Nothing inside a hidden element is shown, so it needs no style of its own. But
            // drawings can use parts of hidden ones.
            NodeData::Element(element)
                if !hidden || element.namespace == Namespace::Svg && &*element.name != "svg" =>
            {
                element
            }
            data => {
                if is_table && matches!(data, NodeData::Text(text) if !text.trim_ascii().is_empty())
                {
                    cells.entry(parent).or_insert_with(|| above.cell());
                }
                index[id.index()] = parent_style;
                continue;
            }
        };
        while path.last().is_some_and(|(open, _)| *open != parent) {
            path.pop();
        }
        let above = match path.last() {
            Some((_, names)) => *names,
            // Only when nodes were not created in document order.
            None => names_above(doc, id),
        };
        let mut names = above;
        names.add_element(element);
        path.push((id, names));
        if path.len() > MAX_DEPTH {
            // Only scripts can build this. Later stages use recursion.
            index[id.index()] = cascade.nothing();
            continue;
        }
        let style = cascade.element(&matcher, id, element, parent_style, &above);
        index[id.index()] = style;
        let own = &cascade.list[style as usize];
        if is_table && !own.display.is_in_table() && !own.is_absolute() {
            let table = &cascade.list[parent_style as usize];
            cells.entry(parent).or_insert_with(|| table.cell());
        }
        if parent == doc.root() {
            cascade.units.rem = cascade.list[style as usize].font_size;
        }
        if cascade.list[style as usize].display != Display::None {
            for which in 0..2 {
                if let Some(found) = cascade.pseudo(which, &matcher, id, element, style, &above) {
                    generated.insert((id, which == 1), found);
                }
            }
        }
    }
    let (mut canvas, mut canvas_from) = (None, None);
    for id in ["html", "body"]
        .into_iter()
        .filter_map(|name| doc.find(name))
    {
        let style = &cascade.list[index[id.index()] as usize];
        if style.background.a > 0 || !style.decor().layers.is_empty() {
            let rest = style.without_background();
            canvas = Some(style.clone());
            canvas_from = Some((id, index[id.index()]));
            let vars = cascade.vars[index[id.index()] as usize].clone();
            index[id.index()] = cascade.list.len() as u32;
            cascade.list.push(rest);
            cascade.vars.push(vars);
            break;
        }
    }
    cascade.list.shrink_to_fit();
    let mut ids = Vec::new();
    if cascade.list.iter().any(|style| style.motion().is_some()) {
        ids = vec![None; doc.len()];
        doc.ids().for_each(|id| ids[id.index()] = Some(id));
    }
    Styles {
        ids,
        resting: cascade.list.len(),
        moved: Vec::new(),
        canvas,
        canvas_from,
        frames: cascade.frames,
        cells,
        index,
        list: cascade.list,
        generated,
        changing,
        vars: cascade.vars,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Align, Bidi, Case, Color, Float, Lang, LineHeight, Size, VerticalAlign};

    const VIEW: Viewport = Viewport {
        width: 1000.0,
        height: 500.0,
    };

    fn styles(html: &str, css: &str) -> (Document, Styles) {
        let doc = fang_html::parse(html);
        let styles = compute(&doc, &[Stylesheet::parse(css, VIEW)], VIEW);
        (doc, styles)
    }

    fn style(html: &str, css: &str, tag: &str) -> Style {
        let (doc, styles) = styles(html, css);
        styles.get(doc.find(tag).unwrap()).clone()
    }

    #[test]
    fn follows_the_cascade() {
        let html = "<p id=a class=b style='color:navy'>x";
        let color = |css| style(html, css, "p").color;
        assert_eq!(color(""), Color::rgb(0x80));
        assert_eq!(color("p { color: red !important }"), Color::rgb(0xff0000));
        let html = "<p id=a class=b>x";
        let color = |css| style(html, css, "p").color;
        assert_eq!(
            color("#a{color:lime} .b{color:red} p{color:blue}"),
            Color::rgb(0xff00)
        );
        assert_eq!(color("p{color:blue} p{color:red}"), Color::rgb(0xff0000));
        assert_eq!(color("body{color:red}"), Color::rgb(0xff0000));
    }

    #[test]
    fn resolves_relative_units() {
        let found = style(
            "<div><h1>x",
            "div{font-size:20px} h1{margin:1em 5% 0 auto; font-size:1.5em; width:60vw}",
            "h1",
        );
        assert_eq!(found.font_size, 30.0);
        assert_eq!(found.margin.top, Size::Px(30.0));
        assert_eq!(found.margin.right, Size::Percent(0.05));
        assert_eq!(found.margin.left, Size::Auto);
        assert_eq!(found.width, Size::Px(600.0));
    }

    #[test]
    fn reads_shorthands() {
        let found = style(
            "<p>x",
            "p{font:italic bold 20px/1.5 Arial, serif; border:2px solid rgb(1, 2, 3); \
             background:url(x y.png) #eee; border-left:none}",
            "p",
        );
        assert!(found.weight == 700 && found.italic);
        assert_eq!(found.font_size, 20.0);
        assert_eq!(&*found.family.names(), "arial,serif");
        assert_eq!(found.line_height, LineHeight::Times(1.5));
        assert_eq!((found.border.top, found.border.left), (2.0, 0.0));
        assert_eq!(found.border_color.top, Some(Color::rgb(0x010203)));
        assert_eq!(found.background, Color::rgb(0xeeeeee));
    }

    #[test]
    fn reads_borders_in_parts() {
        let border = |css: &str| style("<p>x", &format!("p{{{css}}}"), "p").border;
        // A width alone draws nothing, and a style alone is "medium".
        assert_eq!(border("border-width:5px").top, 0.0);
        assert_eq!(border("border-style:solid").top, 3.0);
        let found = border("border-width:1px 2px; border-style:none solid");
        assert_eq!((found.top, found.right), (0.0, 2.0));
        assert_eq!(border("border:1px solid; border-top-width:0").top, 0.0);
    }

    #[test]
    fn shares_equal_styles() {
        let (_, found) = styles(&"<p>a <b>b</b>".repeat(500), "p:nth-child(odd){color:red}");
        assert!(found.distinct() < 12);
    }

    #[test]
    fn hides_and_links() {
        assert_eq!(
            style("<style>x</style>", "", "style").display,
            Display::None
        );
        assert!(style("<a href=x>x", "", "a").underline);
        assert!(!style("<a>x", "", "a").underline);
    }

    #[test]
    fn attributes_are_weaker_than_rules() {
        let html = "<table bgcolor=ff6600 width=85% cellpadding=3 border=1>\
                    <tr><td width=50 align=right valign=top nowrap bgcolor=red>x";
        let cell = style(html, "", "td");
        assert_eq!(cell.background, Color::rgb(0xff0000));
        assert_eq!((cell.width, cell.align), (Size::Px(50.0), Align::Right));
        assert_eq!(cell.vertical_align, VerticalAlign::Top);
        assert_eq!((cell.padding.left, cell.border.left), (Size::Px(3.0), 1.0));
        assert!(!cell.white_space.wraps());
        let table = style(html, "", "table");
        assert_eq!(table.width, Size::Percent(0.85));
        assert_eq!(table.background, Color::rgb(0xff6600));
        // Even the weakest rule of the page wins.
        let cell = style(html, "*{background:lime; padding:0}", "td");
        assert_eq!(cell.background, Color::rgb(0xff00));
        assert_eq!(cell.padding.left, Size::ZERO);

        let font = style("<font color=#00f size=+2 face=Arial>x", "", "font");
        assert_eq!((font.color, font.font_size), (Color::rgb(0xff), 24.0));
        assert_eq!(&*font.family.names(), "arial");
        assert_eq!(style("<img align=left>", "", "img").float, Float::Left);
        style("<font size=99999999999 color=ğ><td colspan=x>", "", "font");
    }

    #[test]
    fn center_moves_tables_but_not_their_text() {
        let html = "<center><p><table><td>x";
        assert!(style(html, "", "p").align_blocks);
        assert_eq!(style(html, "", "td").align, Align::Start);
    }

    #[test]
    fn uses_custom_properties() {
        let css = ":root{--c:red; --w:calc(1px + 1px)} div{--c:blue} \
                   p{color:var(--c); width:var(--w); height:var(--no); margin:var(--no, 3px)}";
        let found = style("<div><p>x", css, "p");
        assert_eq!(found.color, Color::rgb(0xff));
        assert_eq!((found.width, found.height), (Size::Px(2.0), Size::Auto));
        assert_eq!(found.margin.top, Size::Px(3.0));
        assert_eq!(style("<p>x", css, "p").color, Color::rgb(0xff0000));
    }

    #[test]
    fn registers_custom_properties() {
        let css = "@property --x{syntax:'*';inherits:false;initial-value:5px} \
                   div{--x:9px} p,div{width:var(--x)}";
        assert_eq!(style("<div><p>x", css, "div").width, Size::Px(9.0));
        assert_eq!(style("<div><p>x", css, "p").width, Size::Px(5.0));
    }

    #[test]
    fn copies_lines_of_text_from_the_parent() {
        let css = "a{text-decoration:inherit; color:inherit} p{text-decoration:line-through red}";
        assert!(!style("<div><a href=x>x", css, "a").underline);
        let found = style("<p><a href=x>x", css, "a");
        assert!(found.line_through && !found.underline);
        assert_eq!(found.line_color, Color::rgb(0xff0000));
    }

    #[test]
    fn hides_what_is_clipped_away() {
        let opacity = |css: &str| style("<p>x", &format!("p{{{css}}}"), "p").decor().opacity;
        assert_eq!(opacity("clip:rect(1px,1px,1px,1px);position:absolute"), 0.0);
        assert_eq!(opacity("clip:rect(0 0 0 0)"), 1.0);
        assert_eq!(opacity("clip:rect(0 9px 9px 0);position:absolute"), 1.0);
        for gone in [
            "inset(100%)",
            "inset(50%)",
            "circle(0)",
            "polygon(0 0, 0 0,0 0)",
        ] {
            assert_eq!(opacity(&format!("clip-path:{gone}")), 0.0, "{gone}");
        }
        for seen in [
            "inset(10%)",
            "none",
            "circle(50%)",
            "polygon(0 0,1px 0,0 1px)",
            "url(#a)",
        ] {
            assert_eq!(opacity(&format!("clip-path:{seen}")), 1.0, "{seen}");
        }
    }

    #[test]
    fn uses_the_last_color_for_backgrounds() {
        let found = style("<p>x", "p{background:currentcolor} body p{color:red}", "p");
        assert_eq!(found.background, Color::rgb(0xff0000));
    }

    #[test]
    fn respects_layers() {
        let color = |css| style("<p id=a>x", css, "p").color;
        assert_eq!(
            color("p{color:red} @layer a{#a{color:blue}}"),
            Color::rgb(0xff0000)
        );
        let css = "@layer a,b; @layer b{p{color:red}} @layer a{#a{color:blue}}";
        assert_eq!(color(css), Color::rgb(0xff0000));
        let css = "@layer a{p{color:red} @layer in{#a{color:blue}}} @layer a.in{#a{color:lime}}";
        assert_eq!(color(css), Color::rgb(0xff0000));
        assert_eq!(
            color("@layer{p{color:red}} @layer{p{color:blue}}"),
            Color::rgb(0xff)
        );
    }

    #[test]
    fn makes_generated_text() {
        let css = "p::before{content:'\\2022  a' attr(title) \"\\\"\"; color:red} \
                   p::after{content:none} i::after{color:red} b:after{content:''}";
        let (doc, found) = styles("<p title=T>x<i>y</i><b>z</b>", css);
        let id = |tag| doc.find(tag).unwrap();
        let (style, text) = found.before(id("p")).unwrap();
        assert_eq!((style.color, text), (Color::rgb(0xff0000), "• aT\""));
        assert!(found.after(id("p")).is_none());
        assert!(found.after(id("i")).is_none());
        assert_eq!(found.after(id("b")).unwrap().1, "");
    }

    #[test]
    fn understands_inherit_and_initial() {
        let css = "div{box-sizing:border-box; border:1px solid; color:red} \
                   p{box-sizing:inherit; border:inherit; color:initial} a{color:inherit}";
        let found = style("<div><p>x", css, "p");
        assert!(found.border_box);
        assert_eq!(found.color, Color::BLACK);
        let link = style("<div><a href=x>x", css, "a");
        assert_eq!(link.color, Color::rgb(0xff0000));
    }

    #[test]
    fn reads_text_properties() {
        let css = "div{letter-spacing:.1em; font-size:20px; text-transform:uppercase; \
                   text-decoration:underline red; text-indent:10%} \
                   p{word-spacing:3px; font-weight:bolder; text-decoration:line-through} \
                   i{letter-spacing:normal; text-transform:none; text-indent:0; \
                   word-spacing:0}";
        let html = "<div>x<p>y<i>z";
        let found = style(html, css, "p");
        let text = found.text();
        assert_eq!((text.letter_spacing, text.word_spacing), (2.0, 3.0));
        assert_eq!((text.case, text.indent), (Case::Upper, Size::Percent(0.1)));
        assert!(found.underline && found.line_through && !found.overline);
        assert_eq!((found.weight, found.line_color), (700, Color::BLACK));
        assert_eq!(style(html, css, "div").line_color, Color::rgb(0xff0000));
        // Values that change nothing take no memory.
        assert_eq!(style(html, css, "i").text(), Style::initial().text());

        let weight = |css| style("<b>x", css, "b").weight;
        assert_eq!((weight(""), weight("b{font-weight:350}")), (700, 350));
        assert_eq!(weight("b{font-weight:5000} b{font-weight:lighter}"), 100);
    }

    #[test]
    fn follows_the_direction() {
        let html = "<html lang=ar><div dir=rtl><p style='margin-inline:1px 2px; \
                    padding-inline-start:3px; float:inline-start; border-inline-end:4px solid'>";
        let found = style(html, "", "p");
        assert!(found.rtl);
        assert_eq!(found.lang, Lang::parse("ar"));
        let margin = (found.margin.left, found.margin.right);
        assert_eq!(margin, (Size::Px(2.0), Size::Px(1.0)));
        assert_eq!(found.padding.right, Size::Px(3.0));
        assert_eq!((found.border.left, found.border.right), (4.0, 0.0));
        assert_eq!(found.float, Float::Right);
        // The order of the declarations does not matter.
        let css = "ul{padding-inline-start:5px; direction:rtl}";
        assert_eq!(style("<ul>", css, "ul").padding.right, Size::Px(5.0));

        let auto = |html| style(html, "", "bdi").rtl;
        assert!(auto("<bdi>1. <script>a</script><b>שלום</b> a"));
        assert!(!auto("<bdi>a שלום") && !auto("<bdi>") && !auto("<bdi dir=ltr>שלום"));
        let bdo = style("<bdo dir=rtl>x", "", "bdo");
        assert_eq!((bdo.bidi, bdo.rtl), (Bidi::IsolateOverride, true));
    }

    #[test]
    fn reads_the_look_of_controls() {
        let css = "input{-webkit-appearance:none; outline:0} input{outline:2px solid red}";
        let rare = style("<input>", css, "input").rare().clone();
        assert!(rare.plain && !rare.no_outline);
        let found = style("<input>", "input{outline:none}", "input");
        assert!(found.rare().no_outline && !found.rare().plain);
    }

    #[test]
    fn follows_states() {
        struct Focus(NodeId);
        impl States for Focus {
            fn is(&self, _: &Document, id: NodeId, state: State) -> bool {
                state == State::Focus && id == self.0
            }
        }
        let doc = fang_html::parse("<p id=a><i>x</i><p id=b><i>y</i>");
        let css = "p:focus i{color:red} #b:not(:focus){color:lime} i:hover{color:blue}";
        let sheets = [Stylesheet::parse(css, VIEW)];
        let first = doc.find("p").unwrap();
        let (text, second) = (doc.find("i").unwrap(), doc.next_element(first).unwrap());
        let color = |styles: &Styles, id| styles.get(id).color;
        let focused = Focus(first);
        let styles = compute_with(&doc, &sheets, VIEW, &focused);
        assert_eq!(color(&styles, text), Color::rgb(0xff0000));
        assert_eq!(color(&styles, second), Color::rgb(0xff00));
        let styles = compute_with(&doc, &sheets, VIEW, &Focus(second));
        assert_eq!(color(&styles, text), Color::BLACK);
        assert_eq!(color(&styles, second), Color::BLACK);
        let reacts = |state, id| styles.reacts(&doc, &focused, state, [id]);
        assert!(reacts(State::Focus, first) && reacts(State::Focus, second));
        assert!(!reacts(State::Focus, text) && reacts(State::Hover, text));
        assert!(!reacts(State::Hover, first) && !reacts(State::Checked, first));
    }

    #[test]
    fn survives_hostile_values() {
        for css in [
            "p{width:calc(1px/0); line-height:nan; opacity:inf; z-index:1e99; order:-1e99}",
            "p{flex:nan inf 1px; grid-area:1/2/3/4/5; grid-template:'a' / ; aspect-ratio:0/0}",
            "p{margin:1px 2px 3px 4px 5px; border:ğ; font:; content:'\\}",
            "p{grid-template-columns:repeat(9999999,repeat(9999,1px)); inset:; gap:}",
            "p{font-weight:nan; font-family:,,; letter-spacing:inf; text-indent:1e99px}",
            "p::before{content:\\} p::after{content:'\\ffffffff",
        ] {
            let found = style("<p>x", css, "p");
            assert!(found.opacity.is_finite());
        }
    }
    #[test]
    fn the_whole_page_takes_the_background_of_html_or_body() {
        let canvas = |css| styles("<body><p>x", css);
        let color = |styles: &Styles| styles.canvas().map(|style| style.background);
        let red = Color::rgb(0xff0000);
        let (doc, found) = canvas("body{background:red; margin:3px}");
        assert_eq!(color(&found), Some(red));
        let body = found.get(doc.find("body").unwrap());
        assert_eq!(body.background, Color::TRANSPARENT);
        assert_eq!(body.margin.top, Size::Px(3.0));
        let (doc, found) = canvas("html{background:red} body{background:blue}");
        assert_eq!(color(&found), Some(red));
        let body = found.get(doc.find("body").unwrap());
        assert_eq!(body.background, Color::rgb(0xff));
        assert_eq!(color(&canvas("p{background:red}").1), None);
    }

    #[test]
    fn items_of_flex_and_grid_boxes_are_blocks() {
        let display = |css| style("<div><span>x", css, "span").display;
        assert_eq!(display("div{display:flex}"), Display::Block);
        assert_eq!(
            display("div{display:grid} span{display:inline-flex}"),
            Display::Flex
        );
        assert_eq!(display("span{display:inline}"), Display::Inline);
    }

    #[test]
    fn the_last_layer_brings_the_color() {
        let found = style("<p>x", "p{background:url(a.png) no-repeat, lime}", "p");
        assert_eq!(found.background, Color::rgb(0xff00));
        assert_eq!(found.decor().layers.len(), 1);
    }
}
