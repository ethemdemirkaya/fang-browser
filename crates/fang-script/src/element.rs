//! `Element`: attributes, HTML as text, and where it is on the page.

use crate::Rect;
use crate::dom::{self, set_attr, set_name};
use crate::lists::{self, What};
use crate::node::{CHILD, FIND, HTML, MATH, PARENT, SVG, selectors, tag_name};
use crate::table::Class;
use crate::world::{
    PLAIN, Part, Thing, World, add_thing, doc, fail, node_arg, page, part, text_arg, thing_class,
    thing_of, this_element, world, wrap, wrap_some,
};
use fang_css::Selectors;
use fang_dom::{Name, Namespace, NodeId};
use fang_js::{
    Args, HostClass, Key, Member, Res, Value, Vm, accessor, accessor_of, getter, method,
};

fn attr(vm: &mut Vm, id: NodeId, name: &str) -> Option<String> {
    let element = doc(vm).element(id);
    element.and_then(|e| e.attr(name)).map(str::to_owned)
}

fn or_null(vm: &mut Vm, text: Option<String>) -> Value {
    match text {
        Some(text) => vm.string(&text),
        None => Value::NULL,
    }
}

/// The name of an attribute as an argument. For HTML elements it is in small letters.
fn name_arg(vm: &mut Vm, a: &Args, id: NodeId, n: usize) -> Res<String> {
    let mut name = text_arg(vm, a, n)?;
    if doc(vm)
        .element(id)
        .is_some_and(|e| e.namespace == Namespace::Html)
    {
        name.make_ascii_lowercase();
    }
    Ok(name)
}

/// Whether text can be the name of an attribute.
fn check_name<T: Default>(vm: &mut Vm, name: &str) -> Res<T> {
    let wrong = |c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>' | '=' | '\0');
    if name.is_empty() || name.contains(wrong) {
        return fail(
            vm,
            "InvalidCharacterError",
            &format!("'{name}' is not a valid name"),
        );
    }
    Ok(T::default())
}

/// A name with its namespace, such as `xlink:href`.
fn qualified(name: &str) -> Name {
    Name::namespaced(name).unwrap_or_else(|| name.into())
}

fn local(name: &str) -> &str {
    name.split_once(':').map_or(name, |(_, local)| local)
}

// Text attributes that have the same name as the property

pub(crate) fn get_text(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let name = vm.extra(a);
    let text = attr(vm, id, name).unwrap_or_default();
    Ok(vm.string(&text))
}

pub(crate) fn set_text(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let name = vm.extra(a);
    let v = vm.arg(a, 0);
    let text = vm.to_text(v)?;
    set_attr(vm, id, name, Some(&text));
    Ok(Value::UNDEFINED)
}

/// Like [`get_text`], but nothing is null.
fn get_or_null(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let name = vm.extra(a);
    let text = attr(vm, id, name);
    Ok(or_null(vm, text))
}

fn set_or_null(vm: &mut Vm, a: &Args) -> Res<Value> {
    if !vm.arg(a, 0).is_nullish() {
        return set_text(vm, a);
    }
    let id = this_element(vm, a)?;
    let name = vm.extra(a);
    set_attr(vm, id, name, None);
    Ok(Value::UNDEFINED)
}

macro_rules! aria {
    ($name:literal, $attribute:literal) => {
        accessor_of($name, get_or_null, set_or_null, $attribute)
    };
}

// HTML as text

fn inner(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let text = dom::serialize(doc(vm), id, true);
    vm.charge(text.len());
    vm.tick(text.len() / 8)?;
    Ok(vm.string(&text))
}

fn html_arg(vm: &mut Vm, a: &Args, n: usize) -> Res<String> {
    let v = vm.arg(a, n);
    if v.is_null() {
        Ok(String::new())
    } else {
        vm.to_text(v)
    }
}

fn set_inner(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let text = html_arg(vm, a, 0)?;
    // Without any markup it is only text, which is common.
    let new = if text.is_empty() {
        None
    } else {
        Some(dom::parse(vm, id, &text)?)
    };
    let to = doc(vm).template_contents(id).unwrap_or(id);
    dom::replace_children(vm, to, new)?;
    Ok(Value::UNDEFINED)
}

fn outer(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let text = dom::serialize(doc(vm), id, false);
    vm.charge(text.len());
    Ok(vm.string(&text))
}

fn set_outer(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let text = html_arg(vm, a, 0)?;
    let Some(parent) = doc(vm).parent(id) else {
        return Ok(Value::UNDEFINED);
    };
    if parent == doc(vm).root() {
        return fail(
            vm,
            "NoModificationAllowedError",
            "The document has no element around it",
        );
    }
    let context = match doc(vm).element(parent) {
        Some(_) => parent,
        None => id,
    };
    let new = dom::parse(vm, context, &text)?;
    wrap(vm, new);
    crate::node::replace(vm, id, Some(new))?;
    Ok(Value::UNDEFINED)
}

/// Puts something next to or into an element, by the names of `insertAdjacentHTML`.
fn insert_at(vm: &mut Vm, id: NodeId, place: &str, new: NodeId) -> Res<bool> {
    let doc = doc(vm);
    let parent = doc.parent(id);
    let (parent, before) = match place.to_ascii_lowercase().as_str() {
        "beforebegin" => (parent, Some(id)),
        "afterend" => (parent, doc.next_sibling(id)),
        "afterbegin" => (Some(id), doc.first_child(id)),
        "beforeend" => (Some(id), None),
        _ => return fail(vm, "SyntaxError", "The place is not one of the four names"),
    };
    let Some(parent) = parent else {
        return Ok(false);
    };
    dom::insert(vm, parent, new, before)?;
    Ok(true)
}

fn adjacent_html(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let (place, text) = (text_arg(vm, a, 0)?, text_arg(vm, a, 1)?);
    let outside = matches!(
        place.to_ascii_lowercase().as_str(),
        "beforebegin" | "afterend"
    );
    let parent = doc(vm).parent(id).filter(|_| outside);
    if outside && parent.is_none_or(|parent| doc(vm).element(parent).is_none()) {
        return fail(
            vm,
            "NoModificationAllowedError",
            "The element has no parent",
        );
    }
    let new = dom::parse(vm, parent.unwrap_or(id), &text)?;
    wrap(vm, new);
    insert_at(vm, id, &place, new)?;
    Ok(Value::UNDEFINED)
}

fn adjacent_element(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let place = text_arg(vm, a, 0)?;
    let new = node_arg(vm, a, 1)?;
    Ok(match insert_at(vm, id, &place, new)? {
        true => vm.arg(a, 1),
        false => Value::NULL,
    })
}

fn adjacent_text(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let (place, text) = (text_arg(vm, a, 0)?, text_arg(vm, a, 1)?);
    let new = dom::new_text(vm, &text)?;
    insert_at(vm, id, &place, new)?;
    Ok(Value::UNDEFINED)
}

// Attributes

static ATTRIBUTES: HostClass = HostClass {
    get: Some(|vm, id, key| {
        let Some(Thing::Attributes(of)) = world(vm).thing(id as u32) else {
            return Ok(None);
        };
        let of = *of;
        let name = match key {
            Key::Index(n) => {
                let element = doc(vm).element(of);
                let found = element.and_then(|e| e.attrs.get(n as usize));
                found.map(|(name, _)| name.to_string())
            }
            Key::Str(name) => {
                let name = vm.text(name).to_rust();
                let element = doc(vm).element(of);
                Some(name).filter(|name| element.is_some_and(|e| e.attr(name).is_some()))
            }
            Key::Sym(_) => None,
        };
        name.map(|name| attribute(vm, of, &name)).transpose()
    }),
    keys: Some(|vm, id| {
        let count = match world(vm).thing(id as u32) {
            Some(Thing::Attributes(of)) => {
                let of = *of;
                doc(vm).element(of).map_or(0, |e| e.attrs.len())
            }
            _ => 0,
        };
        (0..count as u32).map(Key::Index).collect()
    }),
    ..thing_class("NamedNodeMap")
};

/// An object for one attribute.
fn attribute(vm: &mut Vm, of: NodeId, name: &str) -> Res<Value> {
    let proto = vm.class_proto(Class::Attr as u16);
    let thing = Thing::Attribute(Some(of), name.into(), "".into());
    add_thing(vm, &PLAIN, proto, thing)
}

pub(crate) fn new_attribute(vm: &mut Vm, name: &str) -> Res<Value> {
    check_name::<()>(vm, name)?;
    let proto = vm.class_proto(Class::Attr as u16);
    let thing = Thing::Attribute(None, name.into(), "".into());
    add_thing(vm, &PLAIN, proto, thing)
}

fn attributes_of(vm: &mut Vm, a: &Args) -> Res<NodeId> {
    let at = thing_of(vm, a.this);
    match at.and_then(|at| world(vm).thing(at)) {
        Some(Thing::Attributes(of)) => Ok(*of),
        _ => vm.type_error("Illegal invocation"),
    }
}

pub(crate) const NAMED_NODES: &[Member] = &[
    getter("length", |vm, a| {
        let of = attributes_of(vm, a)?;
        let count = doc(vm).element(of).map_or(0, |e| e.attrs.len());
        Ok(Value::int(count as i32))
    }),
    method("item", 1, |vm, a| {
        let of = attributes_of(vm, a)?;
        let v = vm.arg(a, 0);
        let n = vm.to_uint32(v)? as usize;
        let element = doc(vm).element(of);
        let name = element
            .and_then(|e| e.attrs.get(n))
            .map(|(name, _)| name.to_string());
        match name {
            Some(name) => attribute(vm, of, &name),
            None => Ok(Value::NULL),
        }
    }),
    method("getNamedItem", 1, |vm, a| {
        let of = attributes_of(vm, a)?;
        let name = name_arg(vm, a, of, 0)?;
        match attr(vm, of, &name) {
            Some(_) => attribute(vm, of, &name),
            None => Ok(Value::NULL),
        }
    }),
    method("setNamedItem", 1, |vm, a| {
        let of = attributes_of(vm, a)?;
        set_attribute_node(vm, a, of)
    }),
    method("removeNamedItem", 1, |vm, a| {
        let of = attributes_of(vm, a)?;
        let name = name_arg(vm, a, of, 0)?;
        if attr(vm, of, &name).is_none() {
            return fail(vm, "NotFoundError", "There is no attribute with this name");
        }
        let v = attribute(vm, of, &name)?;
        set_attr(vm, of, &name, None);
        Ok(v)
    }),
    Member::Iterator(fang_js::native("values", 0, crate::lists::iterate, "")),
];

fn this_attribute(vm: &mut Vm, v: Value) -> Res<(u32, Option<NodeId>, String, String)> {
    let at = thing_of(vm, v);
    if let Some(at) = at
        && let Some(Thing::Attribute(of, name, value)) = world(vm).thing(at)
    {
        let (of, name, value) = (*of, name.to_string(), value.to_string());
        let current = of.and_then(|of| attr(vm, of, &name));
        return Ok((at, of, name, current.unwrap_or(value)));
    }
    vm.type_error("this is not an attribute")
}

fn set_attribute_node(vm: &mut Vm, a: &Args, of: NodeId) -> Res<Value> {
    let v = vm.arg(a, 0);
    let (at, owner, name, value) = this_attribute(vm, v)?;
    if owner.is_some_and(|owner| owner != of) {
        return fail(
            vm,
            "InUseAttributeError",
            "The attribute belongs to another element",
        );
    }
    let old = match attr(vm, of, &name) {
        Some(_) => attribute(vm, of, &name)?,
        None => Value::NULL,
    };
    set_name(vm, of, qualified(&name), Some(&value));
    if let Some(Thing::Attribute(owner, ..)) = world(vm).thing_mut(at) {
        *owner = Some(of);
    }
    Ok(old)
}

fn attribute_value(vm: &mut Vm, a: &Args) -> Res<Value> {
    let (.., value) = this_attribute(vm, a.this)?;
    Ok(vm.string(&value))
}

fn set_attribute_value(vm: &mut Vm, a: &Args) -> Res<Value> {
    let (at, of, name, _) = this_attribute(vm, a.this)?;
    let text = text_arg(vm, a, 0)?;
    if let Some(of) = of {
        set_name(vm, of, qualified(&name), Some(&text));
    } else if let Some(Thing::Attribute(_, _, value)) = world(vm).thing_mut(at) {
        *value = text.into();
    }
    Ok(Value::UNDEFINED)
}

fn attribute_name(vm: &mut Vm, a: &Args) -> Res<Value> {
    let (_, _, name, _) = this_attribute(vm, a.this)?;
    Ok(vm.string(&name))
}

pub(crate) const ATTRIBUTE: &[Member] = &[
    getter("name", attribute_name),
    getter("nodeName", attribute_name),
    getter("localName", |vm, a| {
        let (_, _, name, _) = this_attribute(vm, a.this)?;
        Ok(vm.string(local(&name)))
    }),
    getter("nodeType", |_, _| Ok(Value::int(2))),
    accessor("value", attribute_value, set_attribute_value),
    accessor("nodeValue", attribute_value, set_attribute_value),
    accessor("textContent", attribute_value, set_attribute_value),
    getter("specified", |_, _| Ok(Value::TRUE)),
    getter("namespaceURI", |_, _| Ok(Value::NULL)),
    getter("prefix", |_, _| Ok(Value::NULL)),
    getter("ownerElement", |vm, a| {
        let (_, of, name, _) = this_attribute(vm, a.this)?;
        let of = of.filter(|of| attr(vm, *of, &name).is_some());
        Ok(wrap_some(vm, of))
    }),
];

fn get_attribute(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let name = name_arg(vm, a, id, 0)?;
    let text = attr(vm, id, &name);
    Ok(or_null(vm, text))
}

/// The attribute with this local name. Fang keeps its prefix in the name.
fn find_local(vm: &mut Vm, id: NodeId, name: &str) -> Option<String> {
    let element = doc(vm).element(id)?;
    let mut names = element.attrs.iter().map(|(own, _)| own.to_string());
    names.find(|own| own == name || local(own) == name && own.starts_with(['x', 'X']))
}

// Layout

/// The boxes of an element in the window.
fn areas(vm: &mut Vm, id: NodeId) -> Vec<Rect> {
    let page = page(vm);
    let mut areas = page.areas(id);
    let scroll = page.look().scroll;
    areas.iter_mut().for_each(|area| area.y -= scroll);
    areas
}

/// The smallest area around all these.
pub(crate) fn around(areas: &[Rect]) -> Rect {
    let Some(first) = areas.first() else {
        return Rect::default();
    };
    areas.iter().fold(*first, |all, area| {
        let (x, y) = (all.x.min(area.x), all.y.min(area.y));
        let right = (all.x + all.width).max(area.x + area.width);
        let bottom = (all.y + all.height).max(area.y + area.height);
        Rect {
            x,
            y,
            width: right - x,
            height: bottom - y,
        }
    })
}

pub(crate) fn rect(vm: &mut Vm, area: Rect) -> Value {
    let [x, y, width, height] = [area.x, area.y, area.width, area.height].map(f64::from);
    rect_of(vm, Class::DOMRect, [x, y, width, height])
}

fn rect_of(vm: &mut Vm, class: Class, [x, y, width, height]: [f64; 4]) -> Value {
    let proto = vm.class_proto(class as u16);
    let object = vm.object_with(Some(proto));
    fill_rect(vm, object, [x, y, width, height]);
    Value::obj(object)
}

fn fill_rect(vm: &mut Vm, object: fang_js::ObjId, [x, y, width, height]: [f64; 4]) {
    let fields = [
        ("x", x),
        ("y", y),
        ("width", width),
        ("height", height),
        ("top", y.min(y + height)),
        ("right", x.max(x + width)),
        ("bottom", y.max(y + height)),
        ("left", x.min(x + width)),
    ];
    for (name, n) in fields {
        // Our own plain object takes them all.
        let _ = vm.put_name(object, name, Value::num(n));
    }
}

/// `new DOMRect(x, y, width, height)`
pub(crate) fn new_rect(vm: &mut Vm, a: &Args) -> Res<Value> {
    let proto = vm.proto_of_new(a, Class::DOMRect as u16)?;
    let mut fields = [0.0; 4];
    for (n, field) in fields.iter_mut().enumerate() {
        let v = vm.arg(a, n);
        if !v.is_undefined() {
            *field = vm.to_number(v)?;
        }
    }
    let object = vm.object_with(Some(proto));
    fill_rect(vm, object, fields);
    Ok(Value::obj(object))
}

/// The size of a side in whole pixels.
fn whole(n: f32) -> Value {
    Value::int(n.round() as i32)
}

/// A size in pixels after all rules.
fn pixels(vm: &mut Vm, id: NodeId, property: &str) -> f32 {
    let text = page(vm).style(id, property).unwrap_or_default();
    text.trim_end_matches("px").parse().unwrap_or(0.0)
}

fn is_root(vm: &mut Vm, id: NodeId) -> bool {
    let doc = doc(vm);
    doc.parent(id) == Some(doc.root())
}

/// `clientWidth` and similar, by the name of the function.
fn size(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let name = vm.native_name(a);
    let look = page(vm).look();
    let is_root = is_root(vm, id);
    let is_width = name.ends_with("Width");
    if is_root && name.starts_with("client") {
        return Ok(whole(if is_width { look.width } else { look.height }));
    }
    if name.starts_with("scroll") && (is_root || dom::is_named(doc(vm), id, "body")) {
        let height = page(vm).height().max(look.height);
        return Ok(whole(if is_width { look.width } else { height }));
    }
    let area = around(&page(vm).areas(id));
    let mut size = if is_width { area.width } else { area.height };
    if !name.starts_with("offset") && size > 0.0 {
        let sides = if is_width {
            ["border-left-width", "border-right-width"]
        } else {
            ["border-top-width", "border-bottom-width"]
        };
        for side in sides {
            size -= pixels(vm, id, side);
        }
    }
    Ok(whole(size.max(0.0)))
}

/// The element that `offsetTop` is relative to.
fn offset_parent(vm: &mut Vm, id: NodeId) -> Option<NodeId> {
    let doc_ref = doc(vm);
    let parents: Vec<_> = std::iter::successors(doc_ref.parent(id), |id| doc_ref.parent(*id))
        .filter(|id| doc_ref.element(*id).is_some())
        .collect();
    if dom::is_named(doc_ref, id, "body") || page(vm).areas(id).is_empty() {
        return None;
    }
    if page(vm).style(id, "position").as_deref() == Some("fixed") {
        return None;
    }
    parents.into_iter().find(|parent| {
        dom::is_named(doc(vm), *parent, "body")
            || dom::is_named(doc(vm), *parent, "td")
            || dom::is_named(doc(vm), *parent, "th")
            || dom::is_named(doc(vm), *parent, "table")
            || page(vm)
                .style(*parent, "position")
                .is_some_and(|own| own != "static")
    })
}

fn offset(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let is_top = vm.native_name(a) == "offsetTop";
    let place = |area: Rect| if is_top { area.y } else { area.x };
    let own = page(vm).areas(id).first().copied().unwrap_or_default();
    let mut n = place(own);
    if let Some(parent) = offset_parent(vm, id)
        && !dom::is_named(doc(vm), parent, "body")
    {
        let area = page(vm).areas(parent).first().copied().unwrap_or_default();
        let side = if is_top {
            "border-top-width"
        } else {
            "border-left-width"
        };
        n -= place(area) + pixels(vm, parent, side);
    }
    Ok(whole(n))
}

/// How far down the window should go. Scrolling sideways is not possible.
pub(crate) fn wanted_scroll(vm: &mut Vm, a: &Args) -> Res<Option<f32>> {
    let v = vm.arg(a, 0);
    let y = match v.as_obj() {
        Some(options) => vm.get_name(options, "top")?,
        None => vm.arg(a, 1),
    };
    if y.is_undefined() {
        return Ok(None);
    }
    let y = vm.to_number(y)? as f32;
    Ok(Some(if y.is_finite() { y } else { 0.0 }))
}

fn scrolls_page(vm: &mut Vm, id: NodeId) -> bool {
    is_root(vm, id)
}

fn scroll_into_view(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let v = vm.arg(a, 0);
    let mut place = match v.is_undefined() || vm.to_bool(v) {
        true => "start".to_owned(),
        false => "end".to_owned(),
    };
    if let Some(options) = v.as_obj() {
        let block = vm.get_name(options, "block")?;
        if !block.is_undefined() {
            place = vm.to_text(block)?;
        }
    }
    let area = around(&page(vm).areas(id));
    let look = page(vm).look();
    let bottom = area.y + area.height;
    let y = match place.as_str() {
        "center" => area.y - (look.height - area.height) / 2.0,
        "end" => bottom - look.height,
        "nearest" if area.y >= look.scroll && bottom <= look.scroll + look.height => {
            return Ok(Value::UNDEFINED);
        }
        "nearest" if area.y >= look.scroll => bottom - look.height,
        _ => area.y,
    };
    page(vm).scroll_to(y);
    Ok(Value::UNDEFINED)
}

fn matches(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let selectors: Selectors = selectors(vm, a)?;
    let page = page(vm);
    let found = selectors.matches(page.doc(), page.states(), id, Some(id));
    vm.tick(20)?;
    Ok(Value::bool(found))
}

pub(crate) const ELEMENT: &[Member] = &[
    getter("tagName", |vm, a| {
        let id = this_element(vm, a)?;
        let name = tag_name(doc(vm), id);
        Ok(vm.string(&name))
    }),
    getter("localName", |vm, a| {
        let id = this_element(vm, a)?;
        let name = doc(vm).element(id).map(|e| local(&e.name).to_owned());
        Ok(vm.string(&name.unwrap_or_default()))
    }),
    getter("prefix", |vm, a| {
        let id = this_element(vm, a)?;
        let element = doc(vm).element(id);
        let prefix = element.and_then(|e| Some(e.name.split_once(':')?.0.to_owned()));
        Ok(or_null(vm, prefix))
    }),
    getter("namespaceURI", |vm, a| {
        let id = this_element(vm, a)?;
        let name = match doc(vm).element(id).map(|e| e.namespace) {
            Some(Namespace::Svg) => SVG,
            Some(Namespace::MathMl) => MATH,
            _ => HTML,
        };
        Ok(vm.string(name))
    }),
    accessor_of("id", get_text, set_text, "id"),
    accessor_of("className", get_text, set_text, "class"),
    accessor_of("slot", get_text, set_text, "slot"),
    aria!("role", "role"),
    aria!("ariaLabel", "aria-label"),
    aria!("ariaHidden", "aria-hidden"),
    aria!("ariaExpanded", "aria-expanded"),
    aria!("ariaSelected", "aria-selected"),
    aria!("ariaChecked", "aria-checked"),
    aria!("ariaDisabled", "aria-disabled"),
    aria!("ariaCurrent", "aria-current"),
    aria!("ariaLive", "aria-live"),
    accessor(
        "classList",
        |vm, a| {
            let id = this_element(vm, a)?;
            lists::own(vm, id, Part::Tokens("class"), What::Words("class"))
        },
        |vm, a| {
            let id = this_element(vm, a)?;
            let text = text_arg(vm, a, 0)?;
            set_attr(vm, id, "class", Some(&text));
            Ok(Value::UNDEFINED)
        },
    ),
    getter("attributes", |vm, a| {
        let id = this_element(vm, a)?;
        let class = (&ATTRIBUTES, Class::NamedNodeMap);
        part(vm, id, Part::Attributes, class, || Thing::Attributes(id))
    }),
    method("getAttribute", 1, get_attribute),
    method("getAttributeNS", 2, |vm, a| {
        let id = this_element(vm, a)?;
        let name = text_arg(vm, a, 1)?;
        let name = find_local(vm, id, &name);
        let text = name.and_then(|name| attr(vm, id, &name));
        Ok(or_null(vm, text))
    }),
    method("getAttributeNames", 0, |vm, a| {
        let id = this_element(vm, a)?;
        let element = doc(vm).element(id);
        let names = element.map_or(Vec::new(), |e| {
            e.attrs.iter().map(|(name, _)| name.to_string()).collect()
        });
        let names = names.iter().map(|name: &String| vm.string(name)).collect();
        Ok(Value::obj(vm.array(names)))
    }),
    method("hasAttribute", 1, |vm, a| {
        let id = this_element(vm, a)?;
        let name = name_arg(vm, a, id, 0)?;
        Ok(Value::bool(attr(vm, id, &name).is_some()))
    }),
    method("hasAttributeNS", 2, |vm, a| {
        let id = this_element(vm, a)?;
        let name = text_arg(vm, a, 1)?;
        Ok(Value::bool(find_local(vm, id, &name).is_some()))
    }),
    method("hasAttributes", 0, |vm, a| {
        let id = this_element(vm, a)?;
        Ok(Value::bool(
            doc(vm).element(id).is_some_and(|e| !e.attrs.is_empty()),
        ))
    }),
    method("setAttribute", 2, |vm, a| {
        let id = this_element(vm, a)?;
        let name = name_arg(vm, a, id, 0)?;
        let text = text_arg(vm, a, 1)?;
        check_name::<()>(vm, &name)?;
        set_attr(vm, id, &name, Some(&text));
        crate::custom::flush(vm)?;
        Ok(Value::UNDEFINED)
    }),
    method("setAttributeNS", 3, |vm, a| {
        let id = this_element(vm, a)?;
        let (name, text) = (text_arg(vm, a, 1)?, text_arg(vm, a, 2)?);
        check_name::<()>(vm, &name)?;
        set_name(vm, id, qualified(&name), Some(&text));
        crate::custom::flush(vm)?;
        Ok(Value::UNDEFINED)
    }),
    method("removeAttribute", 1, |vm, a| {
        let id = this_element(vm, a)?;
        let name = name_arg(vm, a, id, 0)?;
        set_attr(vm, id, &name, None);
        crate::custom::flush(vm)?;
        Ok(Value::UNDEFINED)
    }),
    method("removeAttributeNS", 2, |vm, a| {
        let id = this_element(vm, a)?;
        let name = text_arg(vm, a, 1)?;
        if let Some(name) = find_local(vm, id, &name) {
            set_attr(vm, id, &name, None);
        }
        Ok(Value::UNDEFINED)
    }),
    method("toggleAttribute", 1, |vm, a| {
        let id = this_element(vm, a)?;
        let name = name_arg(vm, a, id, 0)?;
        check_name::<()>(vm, &name)?;
        let v = vm.arg(a, 1);
        let has = attr(vm, id, &name).is_some();
        let wanted = if v.is_undefined() {
            !has
        } else {
            vm.to_bool(v)
        };
        if has != wanted {
            set_attr(vm, id, &name, wanted.then_some(""));
            crate::custom::flush(vm)?;
        }
        Ok(Value::bool(wanted))
    }),
    method("getAttributeNode", 1, |vm, a| {
        let id = this_element(vm, a)?;
        let name = name_arg(vm, a, id, 0)?;
        match attr(vm, id, &name) {
            Some(_) => attribute(vm, id, &name),
            None => Ok(Value::NULL),
        }
    }),
    method("setAttributeNode", 1, |vm, a| {
        let id = this_element(vm, a)?;
        set_attribute_node(vm, a, id)
    }),
    method("removeAttributeNode", 1, |vm, a| {
        let id = this_element(vm, a)?;
        let v = vm.arg(a, 0);
        let (_, _, name, _) = this_attribute(vm, v)?;
        set_attr(vm, id, &name, None);
        Ok(v)
    }),
    method("matches", 1, matches),
    method("webkitMatchesSelector", 1, matches),
    method("closest", 1, |vm, a| {
        let id = this_element(vm, a)?;
        let selectors = selectors(vm, a)?;
        let page = page(vm);
        let found = selectors.closest(page.doc(), page.states(), id);
        vm.tick(50)?;
        Ok(wrap_some(vm, found))
    }),
    accessor("innerHTML", inner, set_inner),
    accessor("outerHTML", outer, set_outer),
    method("insertAdjacentHTML", 2, adjacent_html),
    method("insertAdjacentElement", 2, adjacent_element),
    method("insertAdjacentText", 2, adjacent_text),
    method("getBoundingClientRect", 0, |vm, a| {
        let id = this_element(vm, a)?;
        let areas = areas(vm, id);
        Ok(rect(vm, around(&areas)))
    }),
    method("getClientRects", 0, |vm, a| {
        let id = this_element(vm, a)?;
        let areas = areas(vm, id);
        let rects = areas.into_iter().map(|area| rect(vm, area)).collect();
        Ok(Value::obj(vm.array(rects)))
    }),
    getter("clientWidth", size),
    getter("clientHeight", size),
    getter("scrollWidth", size),
    getter("scrollHeight", size),
    getter("clientLeft", |vm, a| {
        let id = this_element(vm, a)?;
        let n = pixels(vm, id, "border-left-width");
        Ok(whole(n))
    }),
    getter("clientTop", |vm, a| {
        let id = this_element(vm, a)?;
        let n = pixels(vm, id, "border-top-width");
        Ok(whole(n))
    }),
    accessor(
        "scrollTop",
        |vm, a| {
            let id = this_element(vm, a)?;
            let scroll = if scrolls_page(vm, id) {
                page(vm).look().scroll
            } else {
                0.0
            };
            Ok(Value::num(f64::from(scroll)))
        },
        |vm, a| {
            let id = this_element(vm, a)?;
            let v = vm.arg(a, 0);
            let y = vm.to_number(v)? as f32;
            if scrolls_page(vm, id) && y.is_finite() {
                page(vm).scroll_to(y);
            }
            Ok(Value::UNDEFINED)
        },
    ),
    accessor(
        "scrollLeft",
        |_, _| Ok(Value::int(0)),
        |_, _| Ok(Value::UNDEFINED),
    ),
    method("scrollIntoView", 0, scroll_into_view),
    method("scrollTo", 0, scroll_own),
    method("scroll", 0, scroll_own),
    method("scrollBy", 0, |vm, a| {
        let id = this_element(vm, a)?;
        if let Some(y) = wanted_scroll(vm, a)?
            && scrolls_page(vm, id)
        {
            let page = page(vm);
            page.scroll_to(page.look().scroll + y);
        }
        Ok(Value::UNDEFINED)
    }),
    method("setPointerCapture", 1, |_, _| Ok(Value::UNDEFINED)),
    method("releasePointerCapture", 1, |_, _| Ok(Value::UNDEFINED)),
    method("hasPointerCapture", 1, |_, _| Ok(Value::FALSE)),
    method("getAnimations", 0, |vm, _| {
        Ok(Value::obj(vm.array(Vec::new())))
    }),
    getter("shadowRoot", |_, _| Ok(Value::NULL)),
    getter("assignedSlot", |_, _| Ok(Value::NULL)),
    Member::All(PARENT),
    Member::All(FIND),
    Member::All(CHILD),
];

fn scroll_own(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    if let Some(y) = wanted_scroll(vm, a)?
        && scrolls_page(vm, id)
    {
        page(vm).scroll_to(y);
    }
    Ok(Value::UNDEFINED)
}

/// What `HTMLElement` and `SVGElement` have about their place.
pub(crate) const PLACE: &[Member] = &[
    getter("offsetWidth", size),
    getter("offsetHeight", size),
    getter("offsetTop", offset),
    getter("offsetLeft", offset),
    getter("offsetParent", |vm, a| {
        let id = this_element(vm, a)?;
        let parent = offset_parent(vm, id);
        Ok(wrap_some(vm, parent))
    }),
];

// `dataset`

/// `data-some-name` for `someName`.
fn data_name(name: &str) -> String {
    let mut out = String::from("data-");
    for c in name.chars() {
        if c.is_ascii_uppercase() {
            out.push('-');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

/// `someName` for `data-some-name`.
fn data_key(name: &str) -> Option<String> {
    let name = name.strip_prefix("data-")?;
    let mut out = String::new();
    let mut signs = name.chars().peekable();
    while let Some(c) = signs.next() {
        match signs.peek() {
            Some(next) if c == '-' && next.is_ascii_lowercase() => {
                out.push(next.to_ascii_uppercase());
                signs.next();
            }
            _ => out.push(c),
        }
    }
    Some(out)
}

fn dataset_of(world: &World, id: u64) -> Option<NodeId> {
    match world.thing(id as u32) {
        Some(Thing::Dataset(id)) => Some(*id),
        _ => None,
    }
}

static DATASET: HostClass = HostClass {
    get: Some(|vm, id, key| {
        let (Some(of), false) = (dataset_of(world(vm), id), matches!(key, Key::Sym(_))) else {
            return Ok(None);
        };
        let name = data_name(&vm.key_text(key));
        Ok(attr(vm, of, &name).map(|text| vm.string(&text)))
    }),
    set: Some(|vm, id, key, v| {
        let (Some(of), false) = (dataset_of(world(vm), id), matches!(key, Key::Sym(_))) else {
            return Ok(false);
        };
        let name = data_name(&vm.key_text(key));
        let text = vm.to_text(v)?;
        check_name::<()>(vm, &name)?;
        set_attr(vm, of, &name, Some(&text));
        Ok(true)
    }),
    delete: Some(|vm, id, key| {
        let (Some(of), false) = (dataset_of(world(vm), id), matches!(key, Key::Sym(_))) else {
            return Ok(None);
        };
        let name = data_name(&vm.key_text(key));
        if attr(vm, of, &name).is_none() {
            return Ok(None);
        }
        set_attr(vm, of, &name, None);
        Ok(Some(true))
    }),
    keys: Some(|vm, id| {
        let Some(of) = dataset_of(world(vm), id) else {
            return Vec::new();
        };
        let element = doc(vm).element(of);
        let names: Vec<_> = element.map_or(Vec::new(), |e| {
            e.attrs
                .iter()
                .filter_map(|(name, _)| data_key(name))
                .collect()
        });
        names.iter().map(|name| vm.key(name)).collect()
    }),
    ..thing_class("DOMStringMap")
};

pub(crate) fn dataset(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let class = (&DATASET, Class::DOMStringMap);
    part(vm, id, Part::Dataset, class, || Thing::Dataset(id))
}

/// Used by `document.createElement`: whether this can be the name of an element.
pub(crate) fn is_name(name: &str) -> bool {
    let first = |c: char| c.is_alphabetic() || matches!(c, '_' | ':') || !c.is_ascii();
    let rest = |c: char| first(c) || c.is_numeric() || matches!(c, '-' | '.' | '\u{b7}');
    name.starts_with(first) && name.chars().all(rest)
}
