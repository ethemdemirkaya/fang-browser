//! `Document`: finds and makes nodes, and knows how far the page is.

use crate::dom::{self, is_named};
use crate::lists::{self, What};
use crate::loading::{self, Stage};
use crate::node::{FIND, MATH, PARENT, SVG};
use crate::table::Class;
use crate::world::{
    doc, doc_mut, fail, maybe_node, node_arg, page, room, root, text_arg, this_node, world, wrap,
    wrap_some,
};
use crate::{bits, custom, element, events, html, window};
use fang_dom::{Doctype, Document, Namespace, NodeData, NodeId, NodeKind};
use fang_js::{Args, Member, Res, Value, Vm, accessor, accessor_of, getter, method};

fn this(vm: &mut Vm, a: &Args) -> Res<NodeId> {
    let id = this_node(vm, a)?;
    match doc(vm).kind(id) {
        NodeKind::Document => Ok(id),
        _ => vm.type_error("Illegal invocation"),
    }
}

/// The `<html>` element.
pub(crate) fn top_element(doc: &Document, id: NodeId) -> Option<NodeId> {
    doc.children(id).find(|id| doc.element(*id).is_some())
}

fn part(doc: &Document, id: NodeId, names: &[&str]) -> Option<NodeId> {
    let html = top_element(doc, id)?;
    let named = |id: &NodeId| names.iter().any(|name| is_named(doc, *id, name));
    doc.children(html).find(named)
}

fn new_node(vm: &mut Vm, data: NodeData) -> Res<Value> {
    room(vm, 1)?;
    let id = doc_mut(vm).create(data);
    Ok(wrap(vm, id))
}

fn create_element(vm: &mut Vm, a: &Args) -> Res<Value> {
    this(vm, a)?;
    let name = text_arg(vm, a, 0)?;
    if !element::is_name(&name) {
        let short: String = name.chars().take(100).collect();
        return fail(
            vm,
            "InvalidCharacterError",
            &format!("'{short}' is not a valid name"),
        );
    }
    make(vm, &name.to_ascii_lowercase(), Namespace::Html)
}

fn make(vm: &mut Vm, name: &str, namespace: Namespace) -> Res<Value> {
    let id = dom::new_element(vm, name, namespace)?;
    if namespace == Namespace::Html {
        if name == "script" {
            world(vm).loading.made.insert(id);
        }
        return custom::create(vm, name, id);
    }
    Ok(wrap(vm, id))
}

fn create_element_ns(vm: &mut Vm, a: &Args) -> Res<Value> {
    this(vm, a)?;
    let v = vm.arg(a, 0);
    let namespace = if v.is_nullish() {
        String::new()
    } else {
        vm.to_text(v)?
    };
    let name = text_arg(vm, a, 1)?;
    if !element::is_name(&name) {
        return fail(vm, "InvalidCharacterError", "The name is not valid");
    }
    match namespace.as_str() {
        SVG => make(vm, &name, Namespace::Svg),
        MATH => make(vm, &name, Namespace::MathMl),
        // Fang only knows three namespaces.
        _ => make(vm, &name, Namespace::Html),
    }
}

/// The first element with this id. After a second search the ids are remembered until the
/// document changes.
fn by_id(vm: &mut Vm, top: NodeId, wanted: &str) -> Option<NodeId> {
    let world = world(vm);
    let version = world.version;
    if top == world.doc().root() {
        if world.ids_for == version && world.ids.is_none() {
            let doc = world.doc();
            let mut ids = std::collections::HashMap::new();
            for id in doc.subtree(top) {
                if let Some(name) = doc.element(id).and_then(|e| e.attr("id")) {
                    ids.entry(name.into()).or_insert(id);
                }
            }
            world.ids = Some(ids);
        } else if world.ids_for != version {
            (world.ids_for, world.ids) = (version, None);
        }
        if let Some(ids) = &world.ids {
            return ids.get(wanted).copied();
        }
    }
    let doc = world.doc();
    doc.subtree(top).find(|id| {
        doc.element(*id)
            .is_some_and(|e| e.attr("id") == Some(wanted))
    })
}

fn get_by_id(vm: &mut Vm, a: &Args) -> Res<Value> {
    let top = this_node(vm, a)?;
    let wanted = text_arg(vm, a, 0)?;
    if wanted.is_empty() {
        return Ok(Value::NULL);
    }
    let found = by_id(vm, top, &wanted);
    Ok(wrap_some(vm, found))
}

fn get_title(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this(vm, a)?;
    let doc = doc(vm);
    let title = doc.subtree(id).find(|id| is_named(doc, *id, "title"));
    let text = title.map_or(String::new(), |id| doc.text(id));
    let text = text.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
    Ok(vm.string(&text))
}

fn set_title(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this(vm, a)?;
    let text = text_arg(vm, a, 0)?;
    let doc = doc(vm);
    let mut title = doc.subtree(id).find(|id| is_named(doc, *id, "title"));
    if title.is_none()
        && let Some(head) = part(doc, id, &["head"])
    {
        let new = dom::new_element(vm, "title", Namespace::Html)?;
        dom::insert(vm, head, new, None)?;
        title = Some(new);
    }
    if let Some(title) = title {
        let new = match text.is_empty() {
            true => None,
            false => Some(dom::new_text(vm, &text)?),
        };
        dom::replace_children(vm, title, new)?;
    }
    Ok(Value::UNDEFINED)
}

fn list(vm: &mut Vm, a: &Args, what: What) -> Res<Value> {
    let id = this(vm, a)?;
    lists::new(vm, id, what)
}

fn write(vm: &mut Vm, a: &Args) -> Res<Value> {
    this(vm, a)?;
    let mut text = String::new();
    for n in 0..a.len {
        let v = vm.arg(a, n);
        text.push_str(&vm.to_text(v)?);
    }
    if vm.native_name(a) == "writeln" {
        text.push('\n');
    }
    loading::write(vm, &text)?;
    Ok(Value::UNDEFINED)
}

fn place(vm: &mut Vm, a: &Args) -> Res<Option<NodeId>> {
    let (x, y) = (vm.arg(a, 0), vm.arg(a, 1));
    let (x, y) = (vm.to_number(x)? as f32, vm.to_number(y)? as f32);
    let look = page(vm).look();
    let inside = x >= 0.0 && y >= 0.0 && x < look.width && y < look.height;
    if !inside {
        return Ok(None);
    }
    let found = page(vm).hit(x, y);
    let doc = doc(vm);
    Ok(found.or_else(|| top_element(doc, doc.root())))
}

fn adopt(vm: &mut Vm, a: &Args) -> Res<Value> {
    this(vm, a)?;
    let id = node_arg(vm, a, 0)?;
    if matches!(doc(vm).kind(id), NodeKind::Document) {
        return fail(vm, "NotSupportedError", "A document cannot be adopted");
    }
    dom::remove(vm, id)?;
    Ok(vm.arg(a, 0))
}

/// A call of a class that is written in JavaScript.
fn scripted(vm: &mut Vm, a: &Args) -> Res<Value> {
    this(vm, a)?;
    let mut args = vm.args(a).to_vec();
    args.insert(0, a.this);
    bits::call(vm, bits::File::Ranges, vm.native_name(a), &args)
}

fn text(vm: &mut Vm, text: &str) -> Res<Value> {
    Ok(vm.string(text))
}

pub(crate) const DOCUMENT: &[Member] = &[
    getter("documentElement", |vm, a| {
        let id = this(vm, a)?;
        let found = top_element(doc(vm), id);
        Ok(wrap_some(vm, found))
    }),
    getter("head", |vm, a| {
        let id = this(vm, a)?;
        let found = part(doc(vm), id, &["head"]);
        Ok(wrap_some(vm, found))
    }),
    accessor(
        "body",
        |vm, a| {
            let id = this(vm, a)?;
            let found = part(doc(vm), id, &["body", "frameset"]);
            Ok(wrap_some(vm, found))
        },
        |vm, a| {
            let id = this(vm, a)?;
            let new = node_arg(vm, a, 0)?;
            match part(doc(vm), id, &["body", "frameset"]) {
                Some(old) => crate::node::replace(vm, old, Some(new))?,
                None => {
                    if let Some(html) = top_element(doc(vm), id) {
                        dom::insert(vm, html, new, None)?;
                    }
                }
            }
            Ok(Value::UNDEFINED)
        },
    ),
    accessor("title", get_title, set_title),
    getter("doctype", |vm, a| {
        let id = this(vm, a)?;
        let doc = doc(vm);
        let found = (doc.children(id)).find(|id| matches!(doc.kind(*id), NodeKind::Doctype(_)));
        Ok(wrap_some(vm, found))
    }),
    getter("URL", |vm, a| {
        let id = this(vm, a)?;
        let url = match id == root(vm) {
            true => page(vm).url().to_string(),
            false => "about:blank".into(),
        };
        text(vm, &url)
    }),
    getter("documentURI", |vm, _| {
        let url = page(vm).url().to_string();
        text(vm, &url)
    }),
    accessor("location", window::get_location, window::set_location),
    getter("referrer", |vm, _| {
        let referrer = page(vm).referrer().to_owned();
        text(vm, &referrer)
    }),
    getter("domain", |vm, _| {
        let host = page(vm).url().host_str().unwrap_or("").to_owned();
        text(vm, &host)
    }),
    accessor(
        "cookie",
        |vm, a| match this(vm, a)? == root(vm) {
            true => {
                let cookies = page(vm).cookies();
                text(vm, &cookies)
            }
            false => text(vm, ""),
        },
        |vm, a| {
            let cookie = text_arg(vm, a, 0)?;
            if this(vm, a)? == root(vm) {
                page(vm).set_cookie(&cookie);
            }
            Ok(Value::UNDEFINED)
        },
    ),
    getter("readyState", |vm, a| {
        let stage = match this(vm, a)? == root(vm) {
            true => world(vm).loading.stage,
            false => Stage::Complete,
        };
        let name = match stage {
            Stage::Loading => "loading",
            Stage::Interactive => "interactive",
            Stage::Complete => "complete",
        };
        text(vm, name)
    }),
    getter("characterSet", |vm, _| {
        let name = page(vm).charset();
        text(vm, name)
    }),
    getter("charset", |vm, _| {
        let name = page(vm).charset();
        text(vm, name)
    }),
    getter("inputEncoding", |vm, _| {
        let name = page(vm).charset();
        text(vm, name)
    }),
    getter("contentType", |vm, _| text(vm, "text/html")),
    getter("compatMode", |vm, a| {
        let id = this(vm, a)?;
        let doc = doc(vm);
        let is_old = id == doc.root() && doc.quirks == fang_dom::QuirksMode::Quirks;
        text(vm, if is_old { "BackCompat" } else { "CSS1Compat" })
    }),
    getter("lastModified", |vm, _| text(vm, "01/01/1970 00:00:00")),
    getter("visibilityState", |vm, _| {
        let hidden = page(vm).look().hidden;
        text(vm, if hidden { "hidden" } else { "visible" })
    }),
    getter("hidden", |vm, _| Ok(Value::bool(page(vm).look().hidden))),
    getter("activeElement", |vm, a| {
        let id = this(vm, a)?;
        let focus = page(vm).focus().filter(|_| id == root(vm));
        let found = focus.or_else(|| part(doc(vm), id, &["body"]));
        Ok(wrap_some(vm, found))
    }),
    method("hasFocus", 0, |vm, _| {
        let look = page(vm).look();
        Ok(Value::bool(look.active && !look.hidden))
    }),
    getter("currentScript", |vm, _| {
        let id = world(vm).script;
        Ok(wrap_some(vm, id))
    }),
    getter("defaultView", |vm, a| {
        Ok(match this(vm, a)? == root(vm) {
            true => Value::obj(vm.global),
            false => Value::NULL,
        })
    }),
    getter("forms", |vm, a| list(vm, a, What::Kinds(&["form"]))),
    getter("images", |vm, a| list(vm, a, What::Kinds(&["img"]))),
    getter("scripts", |vm, a| list(vm, a, What::Kinds(&["script"]))),
    getter("embeds", |vm, a| list(vm, a, What::Kinds(&["embed"]))),
    getter("plugins", |vm, a| list(vm, a, What::Kinds(&["embed"]))),
    getter("links", |vm, a| list(vm, a, What::Links)),
    getter("anchors", |vm, a| list(vm, a, What::Anchors)),
    getter("scrollingElement", |vm, a| {
        let id = this(vm, a)?;
        let found = top_element(doc(vm), id);
        Ok(wrap_some(vm, found))
    }),
    getter("styleSheets", |vm, a| {
        let id = this(vm, a)?;
        let doc = doc(vm);
        let is_sheet = |id: &NodeId| {
            let link = is_named(doc, *id, "link");
            let rel = doc.element(*id).and_then(|e| e.attr("rel")).unwrap_or("");
            is_named(doc, *id, "style") || link && rel.eq_ignore_ascii_case("stylesheet")
        };
        let ids: Vec<_> = doc.subtree(id).filter(is_sheet).collect();
        let mut sheets = Vec::new();
        for id in ids {
            let v = wrap(vm, id);
            sheets.push(bits::call(vm, bits::File::Sheets, "sheet", &[v])?);
        }
        Ok(Value::obj(vm.array(sheets)))
    }),
    getter("implementation", |vm, a| {
        this(vm, a)?;
        window::single(vm, Class::DOMImplementation)
    }),
    getter("fonts", |vm, _| {
        bits::call(vm, bits::File::Misc, "fonts", &[])
    }),
    getter("fullscreenElement", |_, _| Ok(Value::NULL)),
    getter("pointerLockElement", |_, _| Ok(Value::NULL)),
    method("createElement", 1, create_element),
    method("createElementNS", 2, create_element_ns),
    method("createTextNode", 1, |vm, a| {
        let text = text_arg(vm, a, 0)?;
        let id = dom::new_text(vm, &text)?;
        Ok(wrap(vm, id))
    }),
    method("createComment", 1, |vm, a| {
        let text = text_arg(vm, a, 0)?;
        vm.charge(text.len());
        new_node(vm, NodeData::Comment(text))
    }),
    method("createProcessingInstruction", 2, |vm, a| {
        let (target, data) = (text_arg(vm, a, 0)?, text_arg(vm, a, 1)?);
        if !element::is_name(&target) || data.contains("?>") {
            return fail(
                vm,
                "InvalidCharacterError",
                "The name or the text is not valid",
            );
        }
        room(vm, 1)?;
        let id = doc_mut(vm).create_instruction(&target, data);
        Ok(wrap(vm, id))
    }),
    method("createDocumentFragment", 0, |vm, _| {
        new_node(vm, NodeData::Document)
    }),
    method("createAttribute", 1, |vm, a| {
        let name = text_arg(vm, a, 0)?.to_ascii_lowercase();
        element::new_attribute(vm, &name)
    }),
    method("createAttributeNS", 2, |vm, a| {
        let name = text_arg(vm, a, 1)?;
        element::new_attribute(vm, &name)
    }),
    method("createEvent", 1, |vm, a| {
        let name = text_arg(vm, a, 0)?;
        events::create(vm, &name)
    }),
    method("createRange", 0, scripted),
    method("createTreeWalker", 1, scripted),
    method("createNodeIterator", 1, scripted),
    method("getSelection", 0, scripted),
    method("importNode", 1, |vm, a| {
        this(vm, a)?;
        let id = node_arg(vm, a, 0)?;
        if matches!(doc(vm).kind(id), NodeKind::Document) {
            return fail(vm, "NotSupportedError", "A document cannot be imported");
        }
        let v = vm.arg(a, 1);
        let deep = vm.to_bool(v);
        let new = crate::node::clone(vm, id, deep)?;
        Ok(wrap(vm, new))
    }),
    method("adoptNode", 1, adopt),
    method("getElementById", 1, get_by_id),
    method("getElementsByName", 1, |vm, a| {
        let id = this(vm, a)?;
        let name = text_arg(vm, a, 0)?;
        lists::new(vm, id, What::Named(name))
    }),
    method("elementFromPoint", 2, |vm, a| {
        let found = place(vm, a)?;
        Ok(wrap_some(vm, found))
    }),
    method("elementsFromPoint", 2, |vm, a| {
        let found = place(vm, a)?;
        let doc = doc(vm);
        let around = std::iter::successors(found, |id| doc.parent(*id));
        let all: Vec<_> = around.filter(|id| doc.element(*id).is_some()).collect();
        Ok(dom::wrap_list(vm, &all))
    }),
    method("write", 0, write),
    method("writeln", 0, write),
    method("open", 0, |_, a| Ok(a.this)),
    method("close", 0, |_, _| Ok(Value::UNDEFINED)),
    method("execCommand", 1, |_, _| Ok(Value::FALSE)),
    method("queryCommandSupported", 1, |_, _| Ok(Value::FALSE)),
    method("exitFullscreen", 0, |vm, _| {
        let promise = vm.new_promise();
        vm.settle(promise, Ok(Value::UNDEFINED));
        Ok(Value::obj(promise))
    }),
    accessor_of(
        "onreadystatechange",
        events::get_handler,
        events::put_handler,
        "readystatechange",
    ),
    accessor_of(
        "onvisibilitychange",
        events::get_handler,
        events::put_handler,
        "visibilitychange",
    ),
    Member::All(html::HANDLERS),
    Member::All(PARENT),
    Member::All(FIND),
];

/// `getElementById` of fragments.
pub(crate) const FRAGMENT: &[Member] =
    &[method("getElementById", 1, get_by_id), Member::All(PARENT)];

/// An empty document that is not shown.
pub(crate) fn construct(vm: &mut Vm, a: &Args) -> Res<Value> {
    let proto = vm.proto_of_new(a, Class::Document as u16)?;
    room(vm, 1)?;
    let id = doc_mut(vm).create_page();
    Ok(crate::world::wrap_as(vm, id, proto))
}

/// Parses a whole page that is not shown. Its scripts never run.
pub(crate) fn parse(vm: &mut Vm, text: &str) -> Res<Value> {
    vm.charge(text.len());
    let other = fang_html::parse(text);
    room(vm, other.len() * 2)?;
    let id = doc_mut(vm).create_page();
    if !doc_mut(vm).import(&other, id) {
        return vm.range_error("too many nodes");
    }
    loading::disarm(vm, id);
    Ok(wrap(vm, id))
}

pub(crate) const IMPLEMENTATION: &[Member] = &[
    method("createHTMLDocument", 0, |vm, a| {
        let v = vm.arg(a, 0);
        let title = if v.is_undefined() {
            None
        } else {
            Some(vm.to_text(v)?)
        };
        let new = parse(vm, "<!DOCTYPE html><html><head></head><body></body></html>")?;
        if let Some(title) = title {
            let id = crate::world::node_of(vm, new).unwrap_or(root(vm));
            if let Some(head) = part(doc(vm), id, &["head"]) {
                let element = dom::new_element(vm, "title", Namespace::Html)?;
                let text = dom::new_text(vm, &title)?;
                dom::insert(vm, element, text, None)?;
                dom::insert(vm, head, element, None)?;
            }
        }
        Ok(new)
    }),
    method("createDocument", 2, |vm, a| {
        let (namespace, name) = (vm.arg(a, 0), vm.arg(a, 1));
        let namespace = if namespace.is_nullish() {
            String::new()
        } else {
            vm.to_text(namespace)?
        };
        let name = if name.is_nullish() {
            String::new()
        } else {
            vm.to_text(name)?
        };
        let doctype = maybe_node(vm, a, 2)?;
        room(vm, 1)?;
        let id = doc_mut(vm).create_page();
        let v = wrap(vm, id);
        if let Some(doctype) = doctype {
            dom::insert(vm, id, doctype, None)?;
        }
        if !name.is_empty() {
            let namespace = match namespace.as_str() {
                SVG => Namespace::Svg,
                MATH => Namespace::MathMl,
                _ => Namespace::Html,
            };
            let new = dom::new_element(vm, &name, namespace)?;
            dom::insert(vm, id, new, None)?;
        }
        Ok(v)
    }),
    method("createDocumentType", 3, |vm, a| {
        let doctype = Doctype {
            name: text_arg(vm, a, 0)?.into(),
            public_id: text_arg(vm, a, 1)?.into(),
            system_id: text_arg(vm, a, 2)?.into(),
        };
        room(vm, 1)?;
        let id = doc_mut(vm).create_doctype(doctype);
        Ok(wrap(vm, id))
    }),
    method("hasFeature", 0, |_, _| Ok(Value::TRUE)),
];
