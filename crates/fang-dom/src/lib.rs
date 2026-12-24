//! Compact document tree. Nodes live in one array and link to each other by index.

use std::num::NonZeroU32;

/// Index of a node. `Option<NodeId>` takes no more space than `NodeId`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeId(NonZeroU32);

impl NodeId {
    fn new(index: usize) -> Self {
        let raw = u32::try_from(index + 1).expect("too many nodes");
        Self(NonZeroU32::new(raw).expect("index + 1 is never zero"))
    }

    pub fn index(self) -> usize {
        self.0.get() as usize - 1
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element {
    pub name: Box<str>,
    pub attrs: Vec<(Box<str>, Box<str>)>,
}

impl Element {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| &**key == name)
            .map(|(_, value)| &**value)
    }

    pub fn has_class(&self, class: &str) -> bool {
        self.attr("class")
            .is_some_and(|list| list.split_ascii_whitespace().any(|item| item == class))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeData {
    Document,
    Element(Element),
    Text(String),
    Comment(String),
}

#[derive(Debug)]
struct Node {
    parent: Option<NodeId>,
    first_child: Option<NodeId>,
    last_child: Option<NodeId>,
    prev: Option<NodeId>,
    next: Option<NodeId>,
    data: NodeData,
}

#[derive(Debug)]
pub struct Document {
    nodes: Vec<Node>,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    pub fn new() -> Self {
        let mut document = Self { nodes: Vec::new() };
        document.create(NodeData::Document);
        document
    }

    pub fn root(&self) -> NodeId {
        NodeId::new(0)
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.len() == 1
    }

    /// Creates a node that is not attached to the tree yet.
    pub fn create(&mut self, data: NodeData) -> NodeId {
        let id = NodeId::new(self.nodes.len());
        self.nodes.push(Node {
            parent: None,
            first_child: None,
            last_child: None,
            prev: None,
            next: None,
            data,
        });
        id
    }

    /// Appends a detached node as the last child of `parent`.
    pub fn append(&mut self, parent: NodeId, child: NodeId) {
        debug_assert!(self.parent(child).is_none(), "node already has a parent");
        let last = self.nodes[parent.index()].last_child;
        self.nodes[child.index()].parent = Some(parent);
        self.nodes[child.index()].prev = last;
        match last {
            Some(last) => self.nodes[last.index()].next = Some(child),
            None => self.nodes[parent.index()].first_child = Some(child),
        }
        self.nodes[parent.index()].last_child = Some(child);
    }

    pub fn data(&self, id: NodeId) -> &NodeData {
        &self.nodes[id.index()].data
    }

    pub fn data_mut(&mut self, id: NodeId) -> &mut NodeData {
        &mut self.nodes[id.index()].data
    }

    pub fn element(&self, id: NodeId) -> Option<&Element> {
        match self.data(id) {
            NodeData::Element(element) => Some(element),
            _ => None,
        }
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.nodes[id.index()].parent
    }

    pub fn last_child(&self, id: NodeId) -> Option<NodeId> {
        self.nodes[id.index()].last_child
    }

    pub fn prev_element(&self, id: NodeId) -> Option<NodeId> {
        let mut current = self.nodes[id.index()].prev;
        while let Some(node) = current {
            if self.element(node).is_some() {
                return Some(node);
            }
            current = self.nodes[node.index()].prev;
        }
        None
    }

    pub fn next_element(&self, id: NodeId) -> Option<NodeId> {
        let mut current = self.nodes[id.index()].next;
        while let Some(node) = current {
            if self.element(node).is_some() {
                return Some(node);
            }
            current = self.nodes[node.index()].next;
        }
        None
    }

    pub fn children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.nodes[id.index()].first_child, |node| {
            self.nodes[node.index()].next
        })
    }

    /// All nodes in creation order, which is document order for parsed pages.
    pub fn ids(&self) -> impl Iterator<Item = NodeId> + use<> {
        (0..self.nodes.len()).map(NodeId::new)
    }

    pub fn find(&self, name: &str) -> Option<NodeId> {
        self.ids()
            .find(|id| self.element(*id).is_some_and(|e| &*e.name == name))
    }

    /// Text of a node and everything below it.
    pub fn text(&self, id: NodeId) -> String {
        let mut out = String::new();
        let mut stack = vec![id];
        while let Some(node) = stack.pop() {
            if let NodeData::Text(text) = self.data(node) {
                out.push_str(text);
            }
            let start = stack.len();
            stack.extend(self.children(node));
            stack[start..].reverse();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_children_in_order() {
        let mut doc = Document::new();
        let parent = doc.create(NodeData::Element(Element {
            name: "p".into(),
            attrs: vec![("class".into(), "a b".into())],
        }));
        doc.append(doc.root(), parent);
        for text in ["one ", "two"] {
            let node = doc.create(NodeData::Text(text.into()));
            doc.append(parent, node);
        }
        assert_eq!(doc.children(parent).count(), 2);
        assert_eq!(doc.text(doc.root()), "one two");
        assert!(doc.element(parent).unwrap().has_class("b"));
        assert!(!doc.element(parent).unwrap().has_class("c"));
    }

    #[test]
    fn optional_id_is_four_bytes() {
        assert_eq!(size_of::<Option<NodeId>>(), 4);
    }
}
