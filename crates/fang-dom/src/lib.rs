//! Compact document tree. Nodes live in one array and link to each other by index.

mod name;

use std::collections::HashMap;
use std::fmt;
use std::num::NonZeroU32;

pub use name::{AttrNamespace, Name};

const INDEX_BITS: u32 = 24;
const INDEX_MASK: u32 = (1 << INDEX_BITS) - 1;
/// The most nodes one document can hold. This also limits the RAM of hostile pages.
pub const MAX_NODES: usize = INDEX_MASK as usize;
/// A slot with this generation is never used again, because one more reuse would
/// make very old ids valid again.
const RETIRED: u8 = u8::MAX;

/// Names one node. `Option<NodeId>` takes no more space than `NodeId`.
///
/// The low 24 bits hold the place in the node array plus one. The high 8 bits hold a
/// generation that changes when the place is reused, so an id of a removed node never
/// matches the node that took its place.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId(NonZeroU32);

impl NodeId {
    fn new(index: usize, generation: u8) -> Self {
        assert!(index < MAX_NODES, "too many nodes");
        let raw = u32::from(generation) << INDEX_BITS | (index as u32 + 1);
        Self(NonZeroU32::new(raw).expect("index + 1 is never zero"))
    }

    /// Place in arrays that are parallel to the document, always below [`Document::len`].
    pub fn index(self) -> usize {
        (self.0.get() & INDEX_MASK) as usize - 1
    }

    /// The id as a number, for those who keep it outside of Rust.
    pub fn number(self) -> u32 {
        self.0.get()
    }

    /// The id with this number. It may be old, see [`Document::contains`].
    pub fn from_number(number: u32) -> Option<Self> {
        let id = Self(NonZeroU32::new(number)?);
        (number & INDEX_MASK != 0).then_some(id)
    }

    fn generation(self) -> u8 {
        (self.0.get() >> INDEX_BITS) as u8
    }
}

impl fmt::Debug for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NodeId({}.{})", self.index(), self.generation())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Namespace {
    #[default]
    Html,
    Svg,
    MathMl,
}

pub type Attribute = (Name, Box<str>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element {
    pub name: Box<str>,
    /// A boxed slice has no spare capacity, unlike a `Vec`.
    pub attrs: Box<[Attribute]>,
    pub namespace: Namespace,
}

impl Element {
    /// An HTML element.
    pub fn new(name: &str, attrs: Vec<Attribute>) -> Self {
        Self {
            name: name.into(),
            attrs: attrs.into(),
            namespace: Namespace::Html,
        }
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| &**value)
    }

    pub fn has_class(&self, class: &str) -> bool {
        self.attr("class")
            .is_some_and(|list| list.split_ascii_whitespace().any(|item| item == class))
    }

    /// Changes an attribute or adds it at the end.
    pub fn set_attr(&mut self, name: &str, value: &str) {
        match self.attrs.iter_mut().find(|(key, _)| *key == name) {
            Some((_, old)) => *old = value.into(),
            None => {
                let mut attrs = std::mem::take(&mut self.attrs).into_vec();
                attrs.reserve_exact(1);
                attrs.push((name.into(), value.into()));
                self.attrs = attrs.into();
            }
        }
    }

    /// Returns the old value.
    pub fn remove_attr(&mut self, name: &str) -> Option<Box<str>> {
        let at = self.attrs.iter().position(|(key, _)| *key == name)?;
        let mut attrs = std::mem::take(&mut self.attrs).into_vec();
        let (_, value) = attrs.remove(at);
        self.attrs = attrs.into();
        Some(value)
    }
}

/// Content of a node. Rare kinds are stored as one of these plus a side entry, which
/// keeps the enum small: see [`Document::kind`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeData {
    /// The document, or the root of a fragment.
    Document,
    Element(Element),
    Text(String),
    /// A comment, or another node that is never rendered: a doctype or a processing
    /// instruction.
    Comment(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Doctype {
    pub name: Box<str>,
    pub public_id: Box<str>,
    pub system_id: Box<str>,
}

/// Exact kind of a node, as scripts see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind<'a> {
    Document,
    Fragment,
    Doctype(&'a Doctype),
    Element(&'a Element),
    Text(&'a str),
    Comment(&'a str),
    ProcessingInstruction { target: &'a str, data: &'a str },
}

/// Whether old layout bugs must be imitated. It is chosen from the doctype.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum QuirksMode {
    #[default]
    NoQuirks,
    LimitedQuirks,
    Quirks,
}

/// Extra data that very few nodes have.
#[derive(Debug, Clone)]
enum Rare {
    Doctype(Box<Doctype>),
    /// Target of a processing instruction.
    Instruction(Box<str>),
    /// Root of the contents of a `<template>`.
    Template(NodeId),
    /// The root of a document that a script made. It is never shown.
    Page,
}

/// Why a node cannot be inserted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertError {
    /// The node would become its own ancestor.
    Cycle,
    /// The reference node is not a child of the new parent.
    NotAChild,
    /// One of the nodes was removed.
    Removed,
    /// The new parent cannot have children, or the node cannot have a parent.
    WrongKind,
}

impl fmt::Display for InsertError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Cycle => "a node cannot be inside itself",
            Self::NotAChild => "the reference node is not a child of the parent",
            Self::Removed => "the node was removed",
            Self::WrongKind => "this kind of node cannot be inserted there",
        })
    }
}

impl std::error::Error for InsertError {}

#[derive(Debug)]
struct Node {
    parent: Option<NodeId>,
    first_child: Option<NodeId>,
    last_child: Option<NodeId>,
    prev: Option<NodeId>,
    /// Next sibling. In a free slot: the next free slot.
    next: Option<NodeId>,
    generation: u8,
    data: NodeData,
}

#[derive(Debug)]
pub struct Document {
    nodes: Vec<Node>,
    /// First slot that can be reused.
    free: Option<NodeId>,
    free_count: usize,
    rare: HashMap<NodeId, Rare>,
    pub quirks: QuirksMode,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

/// Using the id of a removed node with a method that has no `Option` or `Result` is a
/// bug in the caller and panics. Use [`Document::contains`] when an id may be old.
impl Document {
    pub fn new() -> Self {
        let mut document = Self {
            nodes: Vec::new(),
            free: None,
            free_count: 0,
            rare: HashMap::new(),
            quirks: QuirksMode::NoQuirks,
        };
        document.create(NodeData::Document);
        document
    }

    pub fn root(&self) -> NodeId {
        NodeId::new(0, 0)
    }

    /// Size for arrays that are indexed by [`NodeId::index`]. Free slots count too.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.len() == 1
    }

    /// How many more nodes can be created.
    pub fn room(&self) -> usize {
        MAX_NODES - self.nodes.len() + self.free_count
    }

    /// Whether the node still exists. It may be detached from the tree.
    pub fn contains(&self, id: NodeId) -> bool {
        self.nodes
            .get(id.index())
            .is_some_and(|node| node.generation == id.generation())
    }

    fn node(&self, id: NodeId) -> &Node {
        let node = &self.nodes[id.index()];
        assert!(node.generation == id.generation(), "{id:?} was removed");
        node
    }

    fn node_mut(&mut self, id: NodeId) -> &mut Node {
        let node = &mut self.nodes[id.index()];
        assert!(node.generation == id.generation(), "{id:?} was removed");
        node
    }

    /// Creates a node that is not attached to the tree yet. Panics when the document
    /// is full; callers that handle untrusted input must check [`Document::room`].
    pub fn create(&mut self, data: NodeData) -> NodeId {
        if let Some(id) = self.free {
            let node = self.node_mut(id);
            node.data = data;
            self.free = node.next.take();
            self.free_count -= 1;
            return id;
        }
        let id = NodeId::new(self.nodes.len(), 0);
        self.nodes.push(Node {
            parent: None,
            first_child: None,
            last_child: None,
            prev: None,
            next: None,
            generation: 0,
            data,
        });
        id
    }

    pub fn create_fragment(&mut self) -> NodeId {
        self.create(NodeData::Document)
    }

    /// Creates the root of a second document.
    pub fn create_page(&mut self) -> NodeId {
        let id = self.create_fragment();
        self.rare.insert(id, Rare::Page);
        id
    }

    /// Copies a whole other document below `to`. False if there is no room for it.
    pub fn import(&mut self, other: &Self, to: NodeId) -> bool {
        if self.room() < 2 * other.len() {
            return false;
        }
        let mut stack = vec![(other.root(), to)];
        while let Some((from, to)) = stack.pop() {
            for child in other.children(from) {
                let copy = match other.data(child).clone() {
                    NodeData::Element(element) => self.create_element(element),
                    data => self.create(data),
                };
                if let Some(rare @ (Rare::Doctype(_) | Rare::Instruction(_))) =
                    other.rare.get(&child)
                {
                    self.rare.insert(copy, rare.clone());
                }
                self.link(to, copy, None);
                stack.push((child, copy));
                stack.extend(
                    other
                        .template_contents(child)
                        .zip(self.template_contents(copy)),
                );
            }
        }
        true
    }

    /// The nodes that are in use but have no parent, except for the document itself.
    pub fn loose(&self) -> Vec<NodeId> {
        let mut free = vec![false; self.nodes.len()];
        let mut next = self.free;
        while let Some(id) = next {
            free[id.index()] = true;
            next = self.nodes[id.index()].next;
        }
        let nodes = self.nodes.iter().enumerate().skip(1);
        nodes
            .filter(|(at, node)| node.parent.is_none() && !free[*at] && node.generation != RETIRED)
            .map(|(at, node)| NodeId::new(at, node.generation))
            .collect()
    }

    /// Every `<template>` with the root of its contents.
    pub fn templates(&self) -> impl Iterator<Item = (NodeId, NodeId)> + '_ {
        self.rare.iter().filter_map(|(host, rare)| match rare {
            Rare::Template(contents) => Some((*host, *contents)),
            _ => None,
        })
    }

    pub fn create_doctype(&mut self, doctype: Doctype) -> NodeId {
        let id = self.create(NodeData::Comment(String::new()));
        self.rare.insert(id, Rare::Doctype(doctype.into()));
        id
    }

    pub fn create_instruction(&mut self, target: &str, data: String) -> NodeId {
        let id = self.create(NodeData::Comment(data));
        self.rare.insert(id, Rare::Instruction(target.into()));
        id
    }

    /// Creates an element. A `<template>` also gets its empty contents.
    pub fn create_element(&mut self, element: Element) -> NodeId {
        let template = element.namespace == Namespace::Html && &*element.name == "template";
        let id = self.create(NodeData::Element(element));
        if template {
            let contents = self.create_fragment();
            self.rare.insert(id, Rare::Template(contents));
        }
        id
    }

    /// Root of the contents of a `<template>`. They are not children of the template,
    /// so styles, layout and searches do not see them.
    pub fn template_contents(&self, id: NodeId) -> Option<NodeId> {
        match self.rare.get(&id) {
            // Someone may have removed the contents on their own.
            Some(Rare::Template(contents)) if self.contains(*contents) => Some(*contents),
            _ => None,
        }
    }

    pub fn kind(&self, id: NodeId) -> NodeKind<'_> {
        match (self.data(id), self.rare.get(&id)) {
            (NodeData::Document, Some(Rare::Page)) => NodeKind::Document,
            (NodeData::Document, _) if id == self.root() => NodeKind::Document,
            (NodeData::Document, _) => NodeKind::Fragment,
            (NodeData::Element(element), _) => NodeKind::Element(element),
            (NodeData::Text(text), _) => NodeKind::Text(text),
            (_, Some(Rare::Doctype(doctype))) => NodeKind::Doctype(doctype),
            (NodeData::Comment(data), Some(Rare::Instruction(target))) => {
                NodeKind::ProcessingInstruction { target, data }
            }
            (NodeData::Comment(text), _) => NodeKind::Comment(text),
        }
    }

    pub fn doctype(&self) -> Option<&Doctype> {
        self.children(self.root())
            .find_map(|id| match self.kind(id) {
                NodeKind::Doctype(doctype) => Some(doctype),
                _ => None,
            })
    }

    /// Appends a detached node as the last child of `parent`.
    pub fn append(&mut self, parent: NodeId, child: NodeId) {
        self.link(parent, child, None);
    }

    /// Moves `child` into `parent`, before `reference` or to the end. Like in the DOM
    /// standard, the node leaves its old place first.
    pub fn insert_before(
        &mut self,
        parent: NodeId,
        child: NodeId,
        reference: Option<NodeId>,
    ) -> Result<(), InsertError> {
        if ![Some(parent), Some(child), reference]
            .into_iter()
            .flatten()
            .all(|id| self.contains(id))
        {
            return Err(InsertError::Removed);
        }
        if matches!(self.data(parent), NodeData::Text(_) | NodeData::Comment(_))
            || matches!(self.data(child), NodeData::Document)
        {
            return Err(InsertError::WrongKind);
        }
        if reference.is_some_and(|id| self.parent(id) != Some(parent)) {
            return Err(InsertError::NotAChild);
        }
        // Template contents have no parent, so step from them to their template.
        let has_children = self.node(child).first_child.is_some();
        if parent == child
            || (has_children || self.template_contents(child).is_some())
                && self.is_inside(parent, child)
        {
            return Err(InsertError::Cycle);
        }
        // "Before itself" means that the node stays in front of its next sibling.
        let reference = match reference {
            Some(id) if id == child => self.node(child).next,
            other => other,
        };
        self.detach(child);
        self.link(parent, child, reference);
        Ok(())
    }

    /// Whether `ancestor` is above `id`, also through template contents.
    fn is_inside(&self, id: NodeId, ancestor: NodeId) -> bool {
        let mut current = id;
        loop {
            let above = self.parent(current).or_else(|| {
                // Only a detached fragment needs this slow search.
                self.rare.iter().find_map(|(host, rare)| match rare {
                    Rare::Template(contents) if *contents == current => Some(*host),
                    _ => None,
                })
            });
            match above {
                Some(id) if id == ancestor => return true,
                Some(id) => current = id,
                None => return false,
            }
        }
    }

    fn link(&mut self, parent: NodeId, child: NodeId, next: Option<NodeId>) {
        debug_assert!(self.parent(child).is_none(), "node already has a parent");
        let prev = match next {
            Some(next) => self.node_mut(next).prev.replace(child),
            None => self.node_mut(parent).last_child.replace(child),
        };
        match prev {
            Some(prev) => self.node_mut(prev).next = Some(child),
            None => self.node_mut(parent).first_child = Some(child),
        }
        let node = self.node_mut(child);
        node.parent = Some(parent);
        node.prev = prev;
        node.next = next;
    }

    /// Takes a node and everything below it out of the tree. It stays usable.
    pub fn detach(&mut self, id: NodeId) {
        let node = self.node_mut(id);
        let (prev, next) = (node.prev.take(), node.next.take());
        let Some(parent) = node.parent.take() else {
            return;
        };
        match prev {
            Some(prev) => self.node_mut(prev).next = next,
            None => self.node_mut(parent).first_child = next,
        }
        match next {
            Some(next) => self.node_mut(next).prev = prev,
            None => self.node_mut(parent).last_child = prev,
        }
    }

    /// Moves all children of `from` to the end of `to`, which must not be below `from`.
    pub fn move_children(&mut self, from: NodeId, to: NodeId) {
        while let Some(child) = self.node(from).first_child {
            self.detach(child);
            self.link(to, child, None);
        }
    }

    /// Deletes a node and everything below it, and reuses the memory. All their ids
    /// become invalid. The document root cannot be removed.
    pub fn remove(&mut self, id: NodeId) {
        assert!(id != self.root(), "the document root cannot be removed");
        self.detach(id);
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            stack.extend(self.children(id));
            if let Some(Rare::Template(contents)) = self.rare.remove(&id) {
                stack.push(contents);
            }
            let next_free = self.free;
            let node = self.node_mut(id);
            *node = Node {
                parent: None,
                first_child: None,
                last_child: None,
                prev: None,
                next: next_free,
                generation: node.generation + 1,
                data: NodeData::Document,
            };
            if node.generation == RETIRED {
                node.next = None;
            } else {
                self.free = Some(NodeId::new(id.index(), node.generation));
                self.free_count += 1;
            }
        }
    }

    /// Copies a node, and with `deep` everything below it. The copy is detached.
    /// Returns `None` when the document has no room for it.
    pub fn clone_node(&mut self, id: NodeId, deep: bool) -> Option<NodeId> {
        let top = self.clone_one(id)?;
        let mut stack = vec![(id, top)];
        while deep && let Some((from, to)) = stack.pop() {
            let pair = self.template_contents(from).zip(self.template_contents(to));
            stack.extend(pair);
            let mut next = self.node(from).first_child;
            while let Some(child) = next {
                let Some(copy) = self.clone_one(child) else {
                    self.remove(top);
                    return None;
                };
                self.link(to, copy, None);
                stack.push((child, copy));
                next = self.node(child).next;
            }
        }
        Some(top)
    }

    fn clone_one(&mut self, id: NodeId) -> Option<NodeId> {
        // A template needs a second node for its contents.
        if self.room() < 2 {
            return None;
        }
        let copy = match self.data(id).clone() {
            NodeData::Element(element) => self.create_element(element),
            data => self.create(data),
        };
        if let Some(rare @ (Rare::Doctype(_) | Rare::Instruction(_))) = self.rare.get(&id) {
            let rare = rare.clone();
            self.rare.insert(copy, rare);
        }
        Some(copy)
    }

    /// Does nothing if the node is not an element.
    pub fn set_attribute(&mut self, id: NodeId, name: &str, value: &str) {
        if let NodeData::Element(element) = self.data_mut(id) {
            element.set_attr(name, value);
        }
    }

    /// Returns the old value.
    pub fn remove_attribute(&mut self, id: NodeId, name: &str) -> Option<Box<str>> {
        match self.data_mut(id) {
            NodeData::Element(element) => element.remove_attr(name),
            _ => None,
        }
    }

    /// Gives back spare memory after a large change such as parsing a page.
    pub fn shrink_to_fit(&mut self) {
        for node in &mut self.nodes {
            if let NodeData::Text(text) | NodeData::Comment(text) = &mut node.data {
                text.shrink_to_fit();
            }
        }
        self.nodes.shrink_to_fit();
    }

    pub fn data(&self, id: NodeId) -> &NodeData {
        &self.node(id).data
    }

    pub fn data_mut(&mut self, id: NodeId) -> &mut NodeData {
        &mut self.node_mut(id).data
    }

    pub fn element(&self, id: NodeId) -> Option<&Element> {
        match self.data(id) {
            NodeData::Element(element) => Some(element),
            _ => None,
        }
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).parent
    }

    pub fn first_child(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).first_child
    }

    pub fn last_child(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).last_child
    }

    pub fn prev_sibling(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).prev
    }

    pub fn next_sibling(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).next
    }

    pub fn prev_element(&self, id: NodeId) -> Option<NodeId> {
        std::iter::successors(self.prev_sibling(id), |id| self.prev_sibling(*id))
            .find(|id| self.element(*id).is_some())
    }

    pub fn next_element(&self, id: NodeId) -> Option<NodeId> {
        std::iter::successors(self.next_sibling(id), |id| self.next_sibling(*id))
            .find(|id| self.element(*id).is_some())
    }

    pub fn children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.first_child(id), |id| self.next_sibling(*id))
    }

    /// A node and everything below it in document order. Uses no extra memory.
    pub fn subtree(&self, top: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(Some(top), move |id| {
            if let Some(child) = self.first_child(*id) {
                return Some(child);
            }
            let mut current = *id;
            while current != top {
                if let Some(next) = self.next_sibling(current) {
                    return Some(next);
                }
                current = self.parent(current)?;
            }
            None
        })
    }

    /// All nodes of the tree in document order, so parents come before children.
    /// The list does not borrow the document; [`Document::subtree`] needs less memory.
    pub fn ids(&self) -> impl Iterator<Item = NodeId> + use<> {
        // Creation order is not enough: misnested tags and scripts move nodes around.
        self.subtree(self.root()).collect::<Vec<_>>().into_iter()
    }

    pub fn find(&self, name: &str) -> Option<NodeId> {
        self.subtree(self.root())
            .find(|id| self.element(*id).is_some_and(|e| &*e.name == name))
    }

    /// Text of a node and everything below it.
    pub fn text(&self, id: NodeId) -> String {
        let mut out = String::new();
        for node in self.subtree(id) {
            if let NodeData::Text(text) = self.data(node) {
                out.push_str(text);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(doc: &mut Document, name: &str) -> NodeId {
        doc.create_element(Element::new(name, Vec::new()))
    }

    fn text(doc: &mut Document, text: &str) -> NodeId {
        doc.create(NodeData::Text(text.into()))
    }

    /// A document with `<p>` and one text child for each word.
    fn paragraph(words: &[&str]) -> (Document, NodeId, Vec<NodeId>) {
        let mut doc = Document::new();
        let p = element(&mut doc, "p");
        doc.append(doc.root(), p);
        let nodes: Vec<_> = words.iter().map(|word| text(&mut doc, word)).collect();
        for node in &nodes {
            doc.append(p, *node);
        }
        (doc, p, nodes)
    }

    #[test]
    fn links_children_in_order() {
        let (mut doc, p, _) = paragraph(&["one ", "two"]);
        doc.set_attribute(p, "class", "a b");
        assert_eq!(doc.children(p).count(), 2);
        assert_eq!(doc.text(doc.root()), "one two");
        assert!(doc.element(p).unwrap().has_class("b"));
        assert!(!doc.element(p).unwrap().has_class("c"));
        assert_eq!(doc.ids().count(), 4);
    }

    #[test]
    fn nodes_stay_small() {
        assert_eq!(size_of::<Option<NodeId>>(), 4);
        assert_eq!(size_of::<Node>(), 64);
    }

    #[test]
    fn inserts_and_moves_nodes() {
        let (mut doc, p, t) = paragraph(&["a", "b", "c"]);
        doc.insert_before(p, t[2], Some(t[0])).unwrap();
        assert_eq!(doc.text(p), "cab");
        doc.insert_before(p, t[0], None).unwrap();
        assert_eq!(doc.text(p), "cba");
        doc.insert_before(p, t[1], Some(t[1])).unwrap();
        assert_eq!(doc.text(p), "cba");
        doc.detach(t[1]);
        assert_eq!(doc.text(p), "ca");
        assert_eq!(doc.parent(t[1]), None);
        doc.insert_before(p, t[1], Some(t[2])).unwrap();
        assert_eq!(doc.text(p), "bca");
    }

    #[test]
    fn refuses_wrong_places() {
        let (mut doc, p, t) = paragraph(&["a"]);
        let root = doc.root();
        let template = element(&mut doc, "template");
        doc.append(p, template);
        let contents = doc.template_contents(template).unwrap();
        let div = element(&mut doc, "div");
        doc.append(contents, div);
        let mut insert = |parent, child, reference| doc.insert_before(parent, child, reference);
        assert_eq!(insert(p, p, None), Err(InsertError::Cycle));
        assert_eq!(insert(div, p, None), Err(InsertError::Cycle));
        assert_eq!(insert(div, template, None), Err(InsertError::Cycle));
        assert_eq!(insert(t[0], template, None), Err(InsertError::WrongKind));
        assert_eq!(insert(p, root, None), Err(InsertError::WrongKind));
        assert_eq!(insert(root, div, Some(t[0])), Err(InsertError::NotAChild));
        doc.remove(div);
        assert_eq!(doc.insert_before(p, div, None), Err(InsertError::Removed));
    }

    #[test]
    fn old_ids_never_name_new_nodes() {
        let (mut doc, p, t) = paragraph(&["a", "b"]);
        let size = doc.len();
        let mut old = vec![t[0]];
        doc.remove(t[0]);
        // Enough rounds to use up all generations of a slot.
        for _ in 0..600 {
            let node = text(&mut doc, "x");
            assert!(old.iter().all(|id| *id != node && !doc.contains(*id)));
            assert!(doc.contains(node));
            doc.append(p, node);
            doc.remove(node);
            old.push(node);
        }
        assert!(doc.len() <= size + 3, "slots are reused: {}", doc.len());
        assert_eq!(doc.text(p), "b");
    }

    #[test]
    #[should_panic(expected = "was removed")]
    fn using_a_removed_node_is_loud() {
        let (mut doc, _, t) = paragraph(&["a"]);
        doc.remove(t[0]);
        text(&mut doc, "b");
        doc.data(t[0]);
    }

    #[test]
    fn removes_and_copies_subtrees() {
        let (mut doc, p, _) = paragraph(&["a", "b"]);
        let template = element(&mut doc, "template");
        doc.append(p, template);
        let hidden = text(&mut doc, "hidden");
        doc.append(doc.template_contents(template).unwrap(), hidden);

        let copy = doc.clone_node(p, true).unwrap();
        assert_eq!(doc.parent(copy), None);
        assert_eq!(doc.text(copy), "ab");
        let inner = doc
            .template_contents(doc.last_child(copy).unwrap())
            .unwrap();
        assert_eq!(doc.text(inner), "hidden");
        let shallow = doc.clone_node(p, false).unwrap();
        assert_eq!(doc.first_child(shallow), None);

        doc.remove(p);
        assert!(!doc.contains(hidden) && !doc.contains(p));
        assert_eq!(doc.first_child(doc.root()), None);
        assert_eq!(doc.text(inner), "hidden");
    }

    #[test]
    fn edits_attributes() {
        let (mut doc, p, _) = paragraph(&[]);
        doc.set_attribute(p, "id", "a");
        doc.set_attribute(p, "x-new", "1");
        doc.set_attribute(p, "id", "b");
        assert_eq!(doc.element(p).unwrap().attr("id"), Some("b"));
        assert_eq!(doc.remove_attribute(p, "id").as_deref(), Some("b"));
        assert_eq!(doc.remove_attribute(p, "id"), None);
        assert_eq!(doc.element(p).unwrap().attrs.len(), 1);
    }

    #[test]
    fn rare_nodes_know_their_kind() {
        let mut doc = Document::new();
        let doctype = doc.create_doctype(Doctype {
            name: "html".into(),
            ..Doctype::default()
        });
        doc.append(doc.root(), doctype);
        let pi = doc.create_instruction("php", "x".into());
        doc.append(doc.root(), pi);
        assert_eq!(&*doc.doctype().unwrap().name, "html");
        let copy = doc.clone_node(pi, true).unwrap();
        let expected = NodeKind::ProcessingInstruction {
            target: "php",
            data: "x",
        };
        assert_eq!(doc.kind(copy), expected);
        assert_eq!(doc.kind(doc.root()), NodeKind::Document);
    }

    #[test]
    fn finds_loose_nodes() {
        let (mut doc, p, nodes) = paragraph(&["a", "b", "c"]);
        doc.detach(nodes[0]);
        doc.remove(nodes[1]);
        assert_eq!(doc.loose(), [nodes[0]]);
        doc.detach(p);
        assert_eq!(doc.loose().len(), 2);
        let template = element(&mut doc, "template");
        let contents = doc.template_contents(template).unwrap();
        assert!(doc.loose().contains(&contents));
        assert_eq!(doc.templates().collect::<Vec<_>>(), [(template, contents)]);
        assert_eq!(NodeId::from_number(p.number()), Some(p));
        assert_eq!(NodeId::from_number(1 << INDEX_BITS), None);
    }

    #[test]
    fn copies_other_documents() {
        let (mut doc, _, _) = paragraph(&["x"]);
        let mut other = Document::new();
        let template = element(&mut other, "template");
        other.append(other.root(), template);
        let inside = text(&mut other, "in");
        other.append(other.template_contents(template).unwrap(), inside);
        let page = doc.create_page();
        assert_eq!(doc.kind(page), NodeKind::Document);
        assert!(doc.import(&other, page));
        let copy = doc.first_child(page).unwrap();
        assert_eq!(doc.text(doc.template_contents(copy).unwrap()), "in");
    }
}
