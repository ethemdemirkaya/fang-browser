//! `Node`, texts, and what all parents and children can do.

use crate::dom::{self, is_connected, replace_children, top};
use crate::lists::{self, What};
use crate::world::{
    Part, doc, doc_mut, fail, maybe_node, node_arg, page, room, text_arg, this_node, world, wrap,
    wrap_some,
};
use fang_css::Selectors;
use fang_dom::{Document, Namespace, NodeData, NodeId, NodeKind};
use fang_js::{Args, Member, NativeFn, Res, Value, Vm, accessor, getter, method};

/// At most this many elements come from one `querySelectorAll`.
const MAX_FOUND: usize = 1 << 20;

pub(crate) const HTML: &str = "http://www.w3.org/1999/xhtml";
pub(crate) const SVG: &str = "http://www.w3.org/2000/svg";
pub(crate) const MATH: &str = "http://www.w3.org/1998/Math/MathML";

const KINDS: &[Member] = &[
    Member::Const("ELEMENT_NODE", 1.0),
    Member::Const("ATTRIBUTE_NODE", 2.0),
    Member::Const("TEXT_NODE", 3.0),
    Member::Const("CDATA_SECTION_NODE", 4.0),
    Member::Const("ENTITY_REFERENCE_NODE", 5.0),
    Member::Const("ENTITY_NODE", 6.0),
    Member::Const("PROCESSING_INSTRUCTION_NODE", 7.0),
    Member::Const("COMMENT_NODE", 8.0),
    Member::Const("DOCUMENT_NODE", 9.0),
    Member::Const("DOCUMENT_TYPE_NODE", 10.0),
    Member::Const("DOCUMENT_FRAGMENT_NODE", 11.0),
    Member::Const("NOTATION_NODE", 12.0),
    Member::Const("DOCUMENT_POSITION_DISCONNECTED", 1.0),
    Member::Const("DOCUMENT_POSITION_PRECEDING", 2.0),
    Member::Const("DOCUMENT_POSITION_FOLLOWING", 4.0),
    Member::Const("DOCUMENT_POSITION_CONTAINS", 8.0),
    Member::Const("DOCUMENT_POSITION_CONTAINED_BY", 16.0),
    Member::Const("DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC", 32.0),
];

pub(crate) const STATICS: &[Member] = KINDS;

pub(crate) fn node_type(doc: &Document, id: NodeId) -> i32 {
    match doc.kind(id) {
        NodeKind::Element(_) => 1,
        NodeKind::Text(_) => 3,
        NodeKind::ProcessingInstruction { .. } => 7,
        NodeKind::Comment(_) => 8,
        NodeKind::Document => 9,
        NodeKind::Doctype(_) => 10,
        NodeKind::Fragment => 11,
    }
}

/// The name of an element as `tagName` gives it.
pub(crate) fn tag_name(doc: &Document, id: NodeId) -> String {
    match doc.element(id) {
        Some(e) if e.namespace == Namespace::Html => e.name.to_ascii_uppercase(),
        Some(e) => e.name.to_string(),
        None => String::new(),
    }
}

fn node_name(doc: &Document, id: NodeId) -> String {
    match doc.kind(id) {
        NodeKind::Element(_) => tag_name(doc, id),
        NodeKind::Text(_) => "#text".into(),
        NodeKind::Comment(_) => "#comment".into(),
        NodeKind::Document => "#document".into(),
        NodeKind::Fragment => "#document-fragment".into(),
        NodeKind::Doctype(doctype) => doctype.name.to_string(),
        NodeKind::ProcessingInstruction { target, .. } => target.to_string(),
    }
}

/// The document that a node belongs to: that of the page, or one that a script has made.
pub(crate) fn owner(doc: &Document, id: NodeId) -> NodeId {
    let top = top(doc, id);
    match doc.kind(top) {
        NodeKind::Document => top,
        _ => doc.root(),
    }
}

/// A getter for a node next to this one.
macro_rules! near {
    ($name:literal, |$doc:ident, $id:ident| $find:expr) => {
        getter($name, |vm, a| {
            let $id = this_node(vm, a)?;
            let $doc = doc(vm);
            let found = $find;
            Ok(wrap_some(vm, found))
        })
    };
}

fn element_parent(doc: &Document, id: NodeId) -> Option<NodeId> {
    doc.parent(id).filter(|id| doc.element(*id).is_some())
}

/// The value of a text, comment or similar. Null for others.
fn value(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_node(vm, a)?;
    match dom::data(doc(vm), id).map(str::to_owned) {
        Some(text) => Ok(vm.string(&text)),
        None => Ok(Value::NULL),
    }
}

/// A text as an argument, where null means nothing.
fn text_or_null(vm: &mut Vm, a: &Args) -> Res<String> {
    let v = vm.arg(a, 0);
    if v.is_null() {
        Ok(String::new())
    } else {
        vm.to_text(v)
    }
}

fn set_value(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_node(vm, a)?;
    let text = text_or_null(vm, a)?;
    dom::set_data(vm, id, &text);
    Ok(Value::UNDEFINED)
}

fn text_content(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_node(vm, a)?;
    let doc = doc(vm);
    match doc.kind(id) {
        NodeKind::Document | NodeKind::Doctype(_) => Ok(Value::NULL),
        NodeKind::Element(_) | NodeKind::Fragment => {
            let text = doc.text(id);
            vm.charge(text.len());
            Ok(vm.string(&text))
        }
        _ => value(vm, a),
    }
}

fn set_text_content(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_node(vm, a)?;
    match doc(vm).kind(id) {
        NodeKind::Document | NodeKind::Doctype(_) => Ok(Value::UNDEFINED),
        NodeKind::Element(_) | NodeKind::Fragment => {
            let text = text_or_null(vm, a)?;
            let new = match text.is_empty() {
                true => None,
                false => Some(dom::new_text(vm, &text)?),
            };
            replace_children(vm, id, new)?;
            Ok(Value::UNDEFINED)
        }
        _ => set_value(vm, a),
    }
}

fn append_child(vm: &mut Vm, a: &Args) -> Res<Value> {
    let (parent, child) = (this_node(vm, a)?, node_arg(vm, a, 0)?);
    dom::insert(vm, parent, child, None)?;
    Ok(vm.arg(a, 0))
}

fn insert_before(vm: &mut Vm, a: &Args) -> Res<Value> {
    let (parent, child) = (this_node(vm, a)?, node_arg(vm, a, 0)?);
    let before = maybe_node(vm, a, 1)?;
    dom::insert(vm, parent, child, before)?;
    Ok(vm.arg(a, 0))
}

fn remove_child(vm: &mut Vm, a: &Args) -> Res<Value> {
    let (parent, child) = (this_node(vm, a)?, node_arg(vm, a, 0)?);
    if doc(vm).parent(child) != Some(parent) {
        return fail(vm, "NotFoundError", "The node is not a child of this node");
    }
    dom::remove(vm, child)?;
    Ok(vm.arg(a, 0))
}

fn replace_child(vm: &mut Vm, a: &Args) -> Res<Value> {
    let parent = this_node(vm, a)?;
    let (new, old) = (node_arg(vm, a, 0)?, node_arg(vm, a, 1)?);
    if !matches!(
        doc(vm).kind(parent),
        NodeKind::Element(_) | NodeKind::Fragment | NodeKind::Document
    ) {
        return fail(vm, "HierarchyRequestError", "This node has no children");
    }
    if doc(vm).parent(old) != Some(parent) {
        return fail(vm, "NotFoundError", "The node is not a child of this node");
    }
    replace(vm, old, Some(new))?;
    Ok(vm.arg(a, 1))
}

/// Puts a node or a fragment in the place of another node.
pub(crate) fn replace(vm: &mut Vm, old: NodeId, new: Option<NodeId>) -> Res<()> {
    let Some(parent) = doc(vm).parent(old) else {
        return Ok(());
    };
    if new == Some(old) {
        return Ok(());
    }
    let mut next = doc(vm).next_sibling(old);
    if next == new && new.is_some() {
        next = next.and_then(|id| doc(vm).next_sibling(id));
    }
    if let Some(new) = new {
        let mut around = std::iter::successors(Some(parent), |id| doc(vm).parent(*id));
        if around.any(|id| id == new) {
            return fail(
                vm,
                "HierarchyRequestError",
                "A node cannot be inside itself",
            );
        }
    }
    dom::detach(vm, old)?;
    match new {
        Some(new) => {
            let result = dom::insert(vm, parent, new, next);
            if result.is_err() && doc(vm).contains(old) && doc(vm).parent(old).is_none() {
                // It did not fit, so everything stays as it was.
                let _ = doc_mut(vm).insert_before(parent, old, next);
            }
            result
        }
        None => crate::custom::flush(vm),
    }
}

pub(crate) fn clone(vm: &mut Vm, id: NodeId, deep: bool) -> Res<NodeId> {
    let count = match deep {
        true => doc(vm).subtree(id).count(),
        false => 1,
    };
    room(vm, count * 2)?;
    let Some(new) = doc_mut(vm).clone_node(id, deep) else {
        return vm.range_error("too many nodes");
    };
    let scripts: Vec<_> = {
        let doc = doc(vm);
        let pairs = doc.subtree(id).zip(doc.subtree(new)).take(count);
        pairs
            .filter(|(from, _)| crate::loading::is_script(doc, *from))
            .collect()
    };
    for (from, to) in scripts {
        world(vm).loading.copied(from, to);
    }
    if world(vm).custom.is_used() {
        crate::custom::upgrade_new(vm, new)?;
    }
    Ok(new)
}

fn position(vm: &mut Vm, a: &Args) -> Res<Value> {
    let (id, other) = (this_node(vm, a)?, node_arg(vm, a, 0)?);
    Ok(Value::int(compare(doc(vm), id, other)))
}

/// Where `other` is, seen from `id`, as `compareDocumentPosition` says it.
pub(crate) fn compare(doc: &Document, id: NodeId, other: NodeId) -> i32 {
    if id == other {
        return 0;
    }
    let path = |id| {
        let mut path: Vec<_> = std::iter::successors(Some(id), |id| doc.parent(*id)).collect();
        path.reverse();
        path
    };
    let (own, others) = (path(id), path(other));
    if own[0] != others[0] {
        let before = other.number() < id.number();
        return 1 | 32 | if before { 2 } else { 4 };
    }
    let same = own.iter().zip(&others).take_while(|(a, b)| a == b).count();
    match (own.get(same), others.get(same)) {
        (None, _) => 16 | 4,
        (_, None) => 8 | 2,
        (Some(own), Some(other)) => {
            let mut after = std::iter::successors(Some(*own), |id| doc.next_sibling(*id));
            if after.any(|id| id == *other) { 4 } else { 2 }
        }
    }
}

fn is_equal(doc: &Document, a: NodeId, b: NodeId) -> bool {
    let (mut first, mut second) = (doc.subtree(a), doc.subtree(b));
    let depth = |top, id| {
        let up = std::iter::successors(Some(id), |id| doc.parent(*id));
        up.take_while(|id| *id != top).count()
    };
    loop {
        let (x, y) = match (first.next(), second.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) => (x, y),
            _ => return false,
        };
        let same = match (doc.kind(x), doc.kind(y)) {
            (NodeKind::Element(x), NodeKind::Element(y)) => {
                x.name == y.name
                    && x.namespace == y.namespace
                    && x.attrs.len() == y.attrs.len()
                    && x.attrs
                        .iter()
                        .all(|(name, value)| y.attr(name) == Some(value))
            }
            (NodeKind::Text(x), NodeKind::Text(y)) => x == y,
            (NodeKind::Comment(x), NodeKind::Comment(y)) => x == y,
            (NodeKind::Doctype(x), NodeKind::Doctype(y)) => x == y,
            (NodeKind::Document, NodeKind::Document) => true,
            (NodeKind::Fragment, NodeKind::Fragment) => true,
            (
                NodeKind::ProcessingInstruction { target, data },
                NodeKind::ProcessingInstruction {
                    target: other,
                    data: rest,
                },
            ) => target == other && data == rest,
            _ => false,
        };
        if !same || depth(a, x) != depth(b, y) {
            return false;
        }
    }
}

fn normalize(vm: &mut Vm, a: &Args) -> Res<Value> {
    let top = this_node(vm, a)?;
    let doc_ref = doc(vm);
    let texts = doc_ref
        .subtree(top)
        .filter(|id| matches!(doc_ref.kind(*id), NodeKind::Text(_)));
    let texts: Vec<_> = texts.collect();
    vm.tick(texts.len())?;
    let mut last: Option<NodeId> = None;
    for id in texts {
        let doc = doc(vm);
        let text = dom::data(doc, id).unwrap_or("").to_owned();
        if text.is_empty() {
            dom::detach(vm, id)?;
        } else if let Some(before) = last.filter(|last| doc.prev_sibling(id) == Some(*last)) {
            let joined = dom::data(doc, before).unwrap_or("").to_owned() + &text;
            dom::set_data(vm, before, &joined);
            dom::detach(vm, id)?;
        } else {
            last = Some(id);
        }
    }
    Ok(Value::UNDEFINED)
}

pub(crate) const NODE: &[Member] = &[
    Member::All(KINDS),
    getter("nodeType", |vm, a| {
        let id = this_node(vm, a)?;
        Ok(Value::int(node_type(doc(vm), id)))
    }),
    getter("nodeName", |vm, a| {
        let id = this_node(vm, a)?;
        let name = node_name(doc(vm), id);
        Ok(vm.string(&name))
    }),
    accessor("nodeValue", value, set_value),
    accessor("textContent", text_content, set_text_content),
    near!("parentNode", |doc, id| doc.parent(id)),
    near!("parentElement", |doc, id| element_parent(doc, id)),
    near!("firstChild", |doc, id| doc.first_child(id)),
    near!("lastChild", |doc, id| doc.last_child(id)),
    near!("previousSibling", |doc, id| doc.prev_sibling(id)),
    near!("nextSibling", |doc, id| doc.next_sibling(id)),
    near!("ownerDocument", |doc, id| {
        Some(owner(doc, id)).filter(|owner| *owner != id)
    }),
    getter("childNodes", |vm, a| {
        let id = this_node(vm, a)?;
        lists::own(vm, id, Part::ChildNodes, What::ChildNodes)
    }),
    getter("isConnected", |vm, a| {
        let id = this_node(vm, a)?;
        Ok(Value::bool(is_connected(doc(vm), id)))
    }),
    getter("baseURI", |vm, a| {
        this_node(vm, a)?;
        let base = page(vm).base();
        Ok(vm.string(base.as_str()))
    }),
    method("appendChild", 1, append_child),
    method("insertBefore", 2, insert_before),
    method("removeChild", 1, remove_child),
    method("replaceChild", 2, replace_child),
    method("cloneNode", 0, |vm, a| {
        let id = this_node(vm, a)?;
        let v = vm.arg(a, 0);
        let new = clone(vm, id, vm.to_bool(v))?;
        Ok(wrap(vm, new))
    }),
    method("contains", 1, |vm, a| {
        let id = this_node(vm, a)?;
        let Some(other) = maybe_node(vm, a, 0)? else {
            return Ok(Value::FALSE);
        };
        let doc = doc(vm);
        let mut around = std::iter::successors(Some(other), |id| doc.parent(*id));
        Ok(Value::bool(around.any(|around| around == id)))
    }),
    method("hasChildNodes", 0, |vm, a| {
        let id = this_node(vm, a)?;
        Ok(Value::bool(doc(vm).first_child(id).is_some()))
    }),
    method("normalize", 0, normalize),
    method("compareDocumentPosition", 1, position),
    method("isEqualNode", 1, |vm, a| {
        let id = this_node(vm, a)?;
        let other = maybe_node(vm, a, 0)?;
        let doc = doc(vm);
        Ok(Value::bool(
            other.is_some_and(|other| is_equal(doc, id, other)),
        ))
    }),
    method("isSameNode", 1, |vm, a| {
        let id = this_node(vm, a)?;
        Ok(Value::bool(maybe_node(vm, a, 0)? == Some(id)))
    }),
    method("getRootNode", 0, |vm, a| {
        let id = this_node(vm, a)?;
        let top = top(doc(vm), id);
        Ok(wrap(vm, top))
    }),
    method("lookupNamespaceURI", 1, |vm, a| {
        this_node(vm, a)?;
        let v = vm.arg(a, 0);
        Ok(if v.is_nullish() {
            vm.string(HTML)
        } else {
            Value::NULL
        })
    }),
    method("lookupPrefix", 1, |_, _| Ok(Value::NULL)),
    method("isDefaultNamespace", 1, |vm, a| {
        let v = vm.arg(a, 0);
        Ok(Value::bool(!v.is_nullish() && vm.to_text(v)? == HTML))
    }),
];

// What children can do

fn child(put: fn(&mut Vm, NodeId, Option<NodeId>) -> Res<()>, vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_node(vm, a)?;
    if doc(vm).parent(id).is_none() {
        return Ok(Value::UNDEFINED);
    }
    // The own node can be one of those that come, so its neighbours are found before.
    let new = dom::nodes_of(vm, a)?;
    put(vm, id, new)?;
    Ok(Value::UNDEFINED)
}

pub(crate) const CHILD: &[Member] = &[
    method("remove", 0, |vm, a| {
        let id = this_node(vm, a)?;
        dom::remove(vm, id)?;
        Ok(Value::UNDEFINED)
    }),
    method("before", 0, |vm, a| {
        let put = |vm: &mut Vm, id, new| match (new, doc(vm).parent(id)) {
            (Some(new), Some(parent)) => dom::insert(vm, parent, new, Some(id)),
            _ => Ok(()),
        };
        child(put, vm, a)
    }),
    method("after", 0, |vm, a| {
        let put = |vm: &mut Vm, id, new| match (new, doc(vm).parent(id)) {
            (Some(new), Some(parent)) => {
                let next = doc(vm).next_sibling(id);
                dom::insert(vm, parent, new, next)
            }
            _ => Ok(()),
        };
        child(put, vm, a)
    }),
    method("replaceWith", 0, |vm, a| child(replace, vm, a)),
    near!("nextElementSibling", |doc, id| doc.next_element(id)),
    near!("previousElementSibling", |doc, id| doc.prev_element(id)),
];

// What parents can do

fn is_element(doc: &Document) -> impl Fn(&NodeId) -> bool + '_ {
    |id| doc.element(*id).is_some()
}

pub(crate) fn selectors(vm: &mut Vm, a: &Args) -> Res<Selectors> {
    let text = text_arg(vm, a, 0)?;
    match Selectors::parse(&text) {
        Some(selectors) => Ok(selectors),
        None => {
            let short: String = text.chars().take(200).collect();
            fail(
                vm,
                "SyntaxError",
                &format!("'{short}' is not a valid selector"),
            )
        }
    }
}

fn query(vm: &mut Vm, a: &Args, max: usize) -> Res<Vec<NodeId>> {
    let id = this_node(vm, a)?;
    let selectors = selectors(vm, a)?;
    let page = page(vm);
    let found = selectors.below(page.doc(), page.states(), id, max);
    vm.tick(found.len() + 20)?;
    Ok(found)
}

fn put(vm: &mut Vm, a: &Args, first: bool) -> Res<Value> {
    let id = this_node(vm, a)?;
    if let Some(new) = dom::nodes_of(vm, a)? {
        let before = doc(vm).first_child(id).filter(|_| first);
        dom::insert(vm, id, new, before)?;
    }
    Ok(Value::UNDEFINED)
}

pub(crate) const PARENT: &[Member] = &[
    getter("children", |vm, a| {
        let id = this_node(vm, a)?;
        lists::own(vm, id, Part::Children, What::Children)
    }),
    near!("firstElementChild", |doc, id| doc
        .children(id)
        .find(is_element(doc))),
    near!("lastElementChild", |doc, id| {
        let before = |id: &NodeId| doc.prev_sibling(*id);
        std::iter::successors(doc.last_child(id), before).find(is_element(doc))
    }),
    getter("childElementCount", |vm, a| {
        let id = this_node(vm, a)?;
        let doc = doc(vm);
        let count = doc.children(id).filter(is_element(doc)).count();
        Ok(Value::int(count as i32))
    }),
    method("append", 0, |vm, a| put(vm, a, false)),
    method("prepend", 0, |vm, a| put(vm, a, true)),
    method("replaceChildren", 0, |vm, a| {
        let id = this_node(vm, a)?;
        let new = dom::nodes_of(vm, a)?;
        replace_children(vm, id, new)?;
        Ok(Value::UNDEFINED)
    }),
    method("querySelector", 1, |vm, a| {
        let found = query(vm, a, 1)?;
        Ok(wrap_some(vm, found.first().copied()))
    }),
    method("querySelectorAll", 1, |vm, a| {
        let found = query(vm, a, MAX_FOUND)?;
        lists::fixed(vm, &found)
    }),
];

/// `getElementsByTagName` and `getElementsByClassName`, for elements and documents.
pub(crate) const FIND: &[Member] = &[
    method("getElementsByTagName", 1, |vm, a| {
        let id = this_node(vm, a)?;
        let name = text_arg(vm, a, 0)?;
        let small = name.to_ascii_lowercase();
        lists::new(vm, id, What::Tags(name, small))
    }),
    method("getElementsByTagNameNS", 2, |vm, a| {
        let id = this_node(vm, a)?;
        let name = text_arg(vm, a, 1)?;
        lists::new(vm, id, What::Tags(name.clone(), name))
    }),
    method("getElementsByClassName", 1, |vm, a| {
        let id = this_node(vm, a)?;
        let text = text_arg(vm, a, 0)?;
        let classes = text.split_ascii_whitespace().map(str::to_owned).collect();
        lists::new(vm, id, What::Classes(classes))
    }),
];

// Texts

/// Text is counted in units of UTF-16.
pub(crate) fn units(vm: &mut Vm, id: NodeId) -> Vec<u16> {
    dom::data(doc(vm), id)
        .unwrap_or("")
        .encode_utf16()
        .collect()
}

fn splice(vm: &mut Vm, id: NodeId, at: usize, count: usize, new: &str) -> Res<()> {
    let old = units(vm, id);
    if at > old.len() {
        return fail(vm, "IndexSizeError", "The offset is larger than the text");
    }
    let end = old.len().min(at.saturating_add(count));
    let mut all = String::from_utf16_lossy(&old[..at]);
    all.push_str(new);
    all.push_str(&String::from_utf16_lossy(&old[end..]));
    dom::set_data(vm, id, &all);
    Ok(())
}

fn number(vm: &mut Vm, a: &Args, n: usize) -> Res<usize> {
    let v = vm.arg(a, n);
    Ok(vm.to_uint32(v)? as usize)
}

pub(crate) const DATA: &[Member] = &[
    accessor("data", value, set_value),
    getter("length", |vm, a| {
        let id = this_node(vm, a)?;
        Ok(Value::int(units(vm, id).len() as i32))
    }),
    method("appendData", 1, |vm, a| {
        let id = this_node(vm, a)?;
        let new = text_arg(vm, a, 0)?;
        let old = dom::data(doc(vm), id).unwrap_or("").to_owned();
        dom::set_data(vm, id, &(old + &new));
        Ok(Value::UNDEFINED)
    }),
    method("deleteData", 2, |vm, a| {
        let id = this_node(vm, a)?;
        let (at, count) = (number(vm, a, 0)?, number(vm, a, 1)?);
        splice(vm, id, at, count, "")?;
        Ok(Value::UNDEFINED)
    }),
    method("insertData", 2, |vm, a| {
        let id = this_node(vm, a)?;
        let at = number(vm, a, 0)?;
        let new = text_arg(vm, a, 1)?;
        splice(vm, id, at, 0, &new)?;
        Ok(Value::UNDEFINED)
    }),
    method("replaceData", 3, |vm, a| {
        let id = this_node(vm, a)?;
        let (at, count) = (number(vm, a, 0)?, number(vm, a, 1)?);
        let new = text_arg(vm, a, 2)?;
        splice(vm, id, at, count, &new)?;
        Ok(Value::UNDEFINED)
    }),
    method("substringData", 2, |vm, a| {
        let id = this_node(vm, a)?;
        let (at, count) = (number(vm, a, 0)?, number(vm, a, 1)?);
        let all = units(vm, id);
        if at > all.len() {
            return fail(vm, "IndexSizeError", "The offset is larger than the text");
        }
        let end = all.len().min(at.saturating_add(count));
        Ok(vm.string(&String::from_utf16_lossy(&all[at..end])))
    }),
    Member::All(CHILD),
];

pub(crate) const TEXT: &[Member] = &[
    getter("wholeText", |vm, a| {
        let id = this_node(vm, a)?;
        let doc = doc(vm);
        let is_text = |id: &NodeId| matches!(doc.kind(*id), NodeKind::Text(_));
        let before = |id: &NodeId| doc.prev_sibling(*id).filter(is_text);
        let first = std::iter::successors(Some(id), before).last();
        let after = |id: &NodeId| doc.next_sibling(*id).filter(is_text);
        let all = std::iter::successors(first, after);
        let text: String = all.filter_map(|id| dom::data(doc, id)).collect();
        Ok(vm.string(&text))
    }),
    method("splitText", 1, |vm, a| {
        let id = this_node(vm, a)?;
        let at = number(vm, a, 0)?;
        let all = units(vm, id);
        if at > all.len() {
            return fail(vm, "IndexSizeError", "The offset is larger than the text");
        }
        let new = dom::new_text(vm, &String::from_utf16_lossy(&all[at..]))?;
        let v = wrap(vm, new);
        if let Some(parent) = doc(vm).parent(id) {
            let next = doc(vm).next_sibling(id);
            dom::insert(vm, parent, new, next)?;
        }
        splice(vm, id, at, usize::MAX, "")?;
        Ok(v)
    }),
];

/// `new Text(...)`, `new Comment(...)` and `new DocumentFragment()`.
pub(crate) const MAKE: NativeFn = |vm, a| {
    let name = vm.native_name(a);
    let class = crate::table::by_name(name).unwrap_or(crate::table::Class::Text);
    let proto = vm.proto_of_new(a, class as u16)?;
    room(vm, 1)?;
    let v = vm.arg(a, 0);
    let text = match v.is_undefined() {
        true => String::new(),
        false => vm.to_text(v)?,
    };
    let doc = doc_mut(vm);
    let id = match name {
        "Comment" => doc.create(NodeData::Comment(text)),
        "DocumentFragment" => doc.create_fragment(),
        _ => doc.create(NodeData::Text(text)),
    };
    Ok(crate::world::wrap_as(vm, id, proto))
};

pub(crate) const DOCTYPE: &[Member] = &[
    getter("name", |vm, a| {
        let id = this_node(vm, a)?;
        let name = node_name(doc(vm), id);
        Ok(vm.string(&name))
    }),
    getter("publicId", |vm, a| doctype(vm, a, true)),
    getter("systemId", |vm, a| doctype(vm, a, false)),
    Member::All(CHILD),
];

fn doctype(vm: &mut Vm, a: &Args, public: bool) -> Res<Value> {
    let id = this_node(vm, a)?;
    let text = match doc(vm).kind(id) {
        NodeKind::Doctype(doctype) if public => doctype.public_id.to_string(),
        NodeKind::Doctype(doctype) => doctype.system_id.to_string(),
        _ => String::new(),
    };
    Ok(vm.string(&text))
}

pub(crate) const INSTRUCTION: &[Member] = &[getter("target", |vm, a| {
    let id = this_node(vm, a)?;
    let name = node_name(doc(vm), id);
    Ok(vm.string(&name))
})];
