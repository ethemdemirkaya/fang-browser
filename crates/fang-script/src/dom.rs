//! Every change that scripts make to the document goes through here, so that observers, custom
//! elements, new scripts and the page itself hear about it.

use crate::world::{doc, doc_mut, fail, node_of, page, room, touch, world, wrap};
use crate::{Touch, custom, events, loading, observe};
use fang_dom::{Document, Element, InsertError, Name, Namespace, NodeData, NodeId, NodeKind};
use fang_js::{Args, Res, Value, Vm};

/// Deepest level that scripts can build. Later stages use recursion.
const MAX_DEPTH: usize = 2000;

pub(crate) fn is_connected(doc: &Document, id: NodeId) -> bool {
    top(doc, id) == doc.root()
}

/// The outermost node around this one.
pub(crate) fn top(doc: &Document, id: NodeId) -> NodeId {
    let mut at = id;
    while let Some(parent) = doc.parent(at) {
        at = parent;
    }
    at
}

pub(crate) fn is_named(doc: &Document, id: NodeId, name: &str) -> bool {
    doc.element(id)
        .is_some_and(|e| &*e.name == name && e.namespace == Namespace::Html)
}

/// Whether this can be a child of that, by the rules of the DOM standard.
fn check(
    doc: &Document,
    parent: NodeId,
    child: NodeId,
    before: Option<NodeId>,
) -> Option<&'static str> {
    let wrong = Some("HierarchyRequestError");
    let is_page = match doc.kind(parent) {
        NodeKind::Document => true,
        NodeKind::Fragment | NodeKind::Element(_) => false,
        _ => return wrong,
    };
    if matches!(doc.kind(child), NodeKind::Document) {
        return wrong;
    }
    let mut above = std::iter::successors(Some(parent), |id| doc.parent(*id));
    if above.any(|id| id == child) {
        return wrong;
    }
    if before.is_some_and(|id| doc.parent(id) != Some(parent)) {
        return Some("NotFoundError");
    }
    let is_doctype = matches!(doc.kind(child), NodeKind::Doctype(_));
    if !is_page {
        return is_doctype.then_some("HierarchyRequestError");
    }
    // A document has one element at most, and no text.
    let is_element = |id: &NodeId| doc.element(*id).is_some();
    let new = match doc.kind(child) {
        NodeKind::Fragment => {
            let mut children = doc.children(child);
            if children.any(|id| matches!(doc.kind(id), NodeKind::Text(_))) {
                return wrong;
            }
            doc.children(child).filter(is_element).count()
        }
        NodeKind::Text(_) => return wrong,
        _ => usize::from(is_element(&child)),
    };
    let others = doc.children(parent).filter(|id| *id != child);
    let old = others.filter(is_element).count();
    let has_type = || {
        let mut others = doc.children(parent).filter(|id| *id != child);
        others.any(|id| matches!(doc.kind(id), NodeKind::Doctype(_)))
    };
    if new > 0 && old + new > 1 || is_doctype && (has_type() || old > 0 && before.is_none()) {
        return wrong;
    }
    None
}

/// Inserts a node, or everything in a fragment.
pub(crate) fn insert(
    vm: &mut Vm,
    parent: NodeId,
    child: NodeId,
    before: Option<NodeId>,
) -> Res<()> {
    if let Some(error) = check(doc(vm), parent, child, before) {
        return fail(vm, error, "The node cannot be inserted here");
    }
    insert_checked(vm, parent, child, before)?;
    custom::flush(vm)?;
    loading::run_inserted(vm)
}

fn insert_checked(
    vm: &mut Vm,
    parent: NodeId,
    child: NodeId,
    mut before: Option<NodeId>,
) -> Res<()> {
    let nodes = match doc(vm).kind(child) {
        NodeKind::Fragment => doc(vm).children(child).collect(),
        _ => vec![child],
    };
    if nodes.is_empty() {
        return Ok(());
    }
    vm.tick(nodes.len())?;
    let depth = std::iter::successors(Some(parent), |id| doc(vm).parent(*id)).count();
    if depth > MAX_DEPTH {
        return fail(vm, "HierarchyRequestError", "The document is too deep");
    }
    if before == Some(child) {
        before = doc(vm).next_sibling(child);
    }
    if nodes[0] == child {
        detach(vm, child)?;
    } else {
        observe::children(vm, child, &[], &nodes, None, None);
    }
    let previous = match before {
        Some(next) => doc(vm).prev_sibling(next),
        None => doc(vm).last_child(parent),
    };
    for id in &nodes {
        match doc_mut(vm).insert_before(parent, *id, before) {
            Ok(()) => {}
            Err(InsertError::Cycle) => {
                return fail(
                    vm,
                    "HierarchyRequestError",
                    "A node cannot be inside itself",
                );
            }
            Err(_) => return fail(vm, "NotFoundError", "The node is not here"),
        }
    }
    observe::children(vm, parent, &nodes, &[], previous, before);
    touch(vm, Touch::Tree(parent));
    if is_connected(doc(vm), parent) {
        for id in &nodes {
            entered(vm, *id)?;
        }
    } else if world(vm).custom.is_used() {
        for id in nodes {
            custom::upgrade_tree(vm, id, false);
        }
    }
    Ok(())
}

/// A tree is part of the page now.
fn entered(vm: &mut Vm, top: NodeId) -> Res<()> {
    let mut count = 0;
    let mut scripts = Vec::new();
    let tree = doc(vm);
    for id in tree.subtree(top) {
        count += 1;
        if tree.element(id).is_some_and(|e| &*e.name == "script") {
            scripts.push(id);
        }
    }
    vm.tick(count)?;
    for id in scripts {
        loading::inserted(vm, id);
    }
    if world(vm).custom.is_used() {
        custom::upgrade_tree(vm, top, true);
    }
    Ok(())
}

/// Takes a node out of its parent.
pub(crate) fn detach(vm: &mut Vm, id: NodeId) -> Res<()> {
    let tree = doc(vm);
    let Some(parent) = tree.parent(id) else {
        return Ok(());
    };
    let (previous, next) = (tree.prev_sibling(id), tree.next_sibling(id));
    let connected = is_connected(tree, id);
    doc_mut(vm).detach(id);
    observe::children(vm, parent, &[], &[id], previous, next);
    touch(vm, Touch::Tree(parent));
    if connected && world(vm).custom.is_used() {
        custom::left(vm, id);
    }
    Ok(())
}

pub(crate) fn remove(vm: &mut Vm, id: NodeId) -> Res<()> {
    detach(vm, id)?;
    custom::flush(vm)
}

/// Puts new content in the place of everything in a node. `new` is a node or a fragment.
pub(crate) fn replace_children(vm: &mut Vm, parent: NodeId, new: Option<NodeId>) -> Res<()> {
    if let Some(new) = new
        && let Some(error) = check_all(doc(vm), parent, new)
    {
        return fail(vm, error, "The node cannot be inserted here");
    }
    let old: Vec<_> = doc(vm).children(parent).collect();
    vm.tick(old.len())?;
    let connected = is_connected(doc(vm), parent);
    for id in &old {
        doc_mut(vm).detach(*id);
    }
    observe::children(vm, parent, &[], &old, None, None);
    touch(vm, Touch::Tree(parent));
    let mut freed = false;
    for id in old {
        if connected && world(vm).custom.is_used() {
            custom::left(vm, id);
        }
        // Most old content was never seen by a script, so it need not wait for a collection.
        if Some(id) != new && is_unknown(vm, id) {
            doc_mut(vm).remove(id);
            freed = true;
        }
    }
    if freed {
        page(vm).pruned();
    }
    if let Some(new) = new {
        insert_checked(vm, parent, new, None)?;
    }
    custom::flush(vm)?;
    loading::run_inserted(vm)
}

/// Like [`check`] for a parent that will be empty.
fn check_all(doc: &Document, parent: NodeId, new: NodeId) -> Option<&'static str> {
    if matches!(doc.kind(parent), NodeKind::Document) {
        return (doc.element(new).is_none()).then_some("HierarchyRequestError");
    }
    check(doc, parent, new, None)
}

/// Whether nobody could notice that this tree is gone.
fn is_unknown(vm: &mut Vm, top: NodeId) -> bool {
    let mut held = page(vm).holds();
    let world = world(vm);
    held.extend(world.loading.holds());
    let doc = world.doc();
    if doc.templates().next().is_some() || !held.is_empty() && !world.is_free(&held, top) {
        return false;
    }
    doc.subtree(top).all(|id| world.is_unknown(id))
}

/// Changes an attribute. `None` takes it away.
pub(crate) fn set_attr(vm: &mut Vm, id: NodeId, name: &str, value: Option<&str>) {
    set_name(vm, id, name.into(), value);
}

pub(crate) fn set_name(vm: &mut Vm, id: NodeId, name: Name, value: Option<&str>) {
    vm.charge(value.map_or(0, str::len));
    let Some(element) = doc(vm).element(id) else {
        return;
    };
    let old: Option<Box<str>> = element.attr(&name).map(Into::into);
    match value {
        Some(value) => {
            let NodeData::Element(element) = doc_mut(vm).data_mut(id) else {
                return;
            };
            match element.attrs.iter_mut().find(|(key, _)| *key == name) {
                Some((_, old)) => *old = value.into(),
                None => {
                    let mut attrs = std::mem::take(&mut element.attrs).into_vec();
                    attrs.push((name.clone(), value.into()));
                    element.attrs = attrs.into();
                }
            }
        }
        None if old.is_none() => return,
        None => {
            doc_mut(vm).remove_attribute(id, &name);
        }
    }
    observe::attribute(vm, id, &name, old.as_deref());
    custom::attribute(vm, id, &name, old.as_deref(), value);
    events::attribute_changed(vm, id, &name);
    if old.as_deref() != value || matches!(&*name, "src" | "href") {
        touch(vm, Touch::Attribute(id, name.to_string()));
    }
}

/// The text of a text node, comment or similar.
pub(crate) fn data(doc: &Document, id: NodeId) -> Option<&str> {
    match doc.kind(id) {
        NodeKind::Text(text) | NodeKind::Comment(text) => Some(text),
        NodeKind::ProcessingInstruction { data, .. } => Some(data),
        _ => None,
    }
}

pub(crate) fn set_data(vm: &mut Vm, id: NodeId, text: &str) {
    vm.charge(text.len());
    let old = match doc_mut(vm).data_mut(id) {
        NodeData::Text(old) | NodeData::Comment(old) => std::mem::replace(old, text.to_owned()),
        _ => return,
    };
    observe::text(vm, id, &old);
    touch(vm, Touch::Text(id));
}

pub(crate) fn new_text(vm: &mut Vm, text: &str) -> Res<NodeId> {
    room(vm, 1)?;
    vm.charge(text.len());
    Ok(doc_mut(vm).create(NodeData::Text(text.into())))
}

/// Creates an element without running scripts of the page.
pub(crate) fn new_element(vm: &mut Vm, name: &str, namespace: Namespace) -> Res<NodeId> {
    room(vm, 2)?;
    let mut element = Element::new(name, Vec::new());
    element.namespace = namespace;
    Ok(doc_mut(vm).create_element(element))
}

/// Parses text as the content of `context`. Its scripts never run.
pub(crate) fn parse(vm: &mut Vm, context: NodeId, text: &str) -> Res<NodeId> {
    // One byte can become a node at most, because it takes one to open an element.
    room(vm, text.len() / 3 + 8)?;
    vm.charge(text.len());
    let fragment = fang_html::parse_fragment(doc_mut(vm), context, text, true);
    loading::disarm(vm, fragment);
    Ok(fragment)
}

/// The nodes of a call such as `append(...)`: nodes, and text for everything else.
pub(crate) fn nodes_of(vm: &mut Vm, a: &Args) -> Res<Option<NodeId>> {
    if a.len == 1
        && let Some(id) = {
            let v = vm.arg(a, 0);
            node_of(vm, v)
        }
    {
        return Ok(Some(id));
    }
    if a.len == 0 {
        return Ok(None);
    }
    room(vm, a.len + 1)?;
    let fragment = doc_mut(vm).create_fragment();
    // Something has to hold it while texts are made, which can run scripts.
    wrap(vm, fragment);
    for n in 0..a.len {
        let v = vm.arg(a, n);
        let id = match node_of(vm, v) {
            Some(id) => id,
            None => {
                let text = vm.to_text(v)?;
                new_text(vm, &text)?
            }
        };
        if let Some(error) = check(doc(vm), fragment, id, None) {
            return fail(vm, error, "The node cannot be inserted here");
        }
        insert_checked(vm, fragment, id, None)?;
    }
    Ok(Some(fragment))
}

// Writing HTML

fn escape(text: &str, attribute: bool, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

const VOID: &[&str] = &[
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "img", "input",
    "keygen", "link", "meta", "param", "source", "track", "wbr",
];

const RAW: &[&str] = &[
    "iframe",
    "noembed",
    "noframes",
    "noscript",
    "plaintext",
    "script",
    "style",
    "xmp",
];

/// The HTML of a node, or only of what is inside.
pub(crate) fn serialize(doc: &Document, top: NodeId, inner: bool) -> String {
    let mut out = String::new();
    // Closing tags wait here, because the depth is up to the page.
    enum Step {
        Node(NodeId),
        End(NodeId),
    }
    let inside = |id| doc.template_contents(id).unwrap_or(id);
    let push_children = |stack: &mut Vec<Step>, id| {
        let mut children: Vec<_> = doc.children(inside(id)).map(Step::Node).collect();
        children.reverse();
        stack.extend(children);
    };
    let mut stack = Vec::new();
    if inner {
        push_children(&mut stack, top);
    } else {
        stack.push(Step::Node(top));
    }
    while let Some(step) = stack.pop() {
        let id = match step {
            Step::End(id) => {
                let name = doc.element(id).map_or("", |e| &e.name);
                out.push_str(&format!("</{name}>"));
                continue;
            }
            Step::Node(id) => id,
        };
        match doc.kind(id) {
            NodeKind::Element(element) => {
                out.push('<');
                out.push_str(&element.name);
                for (name, value) in &element.attrs {
                    out.push(' ');
                    out.push_str(name);
                    out.push_str("=\"");
                    escape(value, true, &mut out);
                    out.push('"');
                }
                out.push('>');
                if VOID.contains(&&*element.name) && element.namespace == Namespace::Html {
                    continue;
                }
                stack.push(Step::End(id));
                push_children(&mut stack, id);
            }
            NodeKind::Text(text) => {
                let parent = doc.parent(id).and_then(|id| doc.element(id));
                let raw = parent
                    .is_some_and(|e| e.namespace == Namespace::Html && RAW.contains(&&*e.name));
                if raw {
                    out.push_str(text);
                } else {
                    escape(text, false, &mut out);
                }
            }
            NodeKind::Comment(text) => out.push_str(&format!("<!--{text}-->")),
            NodeKind::Doctype(doctype) => out.push_str(&format!("<!DOCTYPE {}>", doctype.name)),
            NodeKind::ProcessingInstruction { target, data } => {
                out.push_str(&format!("<?{target} {data}>"));
            }
            NodeKind::Document | NodeKind::Fragment => push_children(&mut stack, id),
        }
    }
    out
}

pub(crate) fn wrap_list(vm: &mut Vm, ids: &[NodeId]) -> Value {
    let values = ids.iter().map(|id| wrap(vm, *id)).collect();
    Value::obj(vm.array(values))
}
