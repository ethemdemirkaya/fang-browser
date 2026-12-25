//! The classes of HTML elements. Most of their properties only stand for an attribute.

use crate::act::{self, kind};
use crate::dom::{self, is_named, set_attr};
use crate::element::{dataset, get_text, set_text};
use crate::events::{get_handler, put_handler};
use crate::lists::{self, What};
use crate::run::Press;
use crate::table::Class;
use crate::world::{
    PLAIN, Part, Thing, doc, maybe_node, page, part, text_arg, thing_of, this_element, touch,
    world, wrap, wrap_some,
};
use crate::{Touch, style};
use fang_dom::{Namespace, NodeId};
use fang_forms::{Fault, Kind, form_of};
use fang_js::{Args, Member, NativeFn, Res, Value, Vm, accessor, accessor_of, getter, method};

// What reflects an attribute

fn get_flag(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let name = vm.extra(a);
    let element = doc(vm).element(id);
    Ok(Value::bool(element.is_some_and(|e| e.attr(name).is_some())))
}

fn set_flag(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let name = vm.extra(a);
    let v = vm.arg(a, 0);
    set_attr(vm, id, name, vm.to_bool(v).then_some(""));
    Ok(Value::UNDEFINED)
}

/// An address, made complete.
fn get_url(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let name = vm.extra(a);
    let Some(text) = attr(vm, id, name) else {
        return Ok(vm.string(""));
    };
    let text = match page(vm).base().join(text.trim()) {
        Ok(url) => url.to_string(),
        Err(_) => text,
    };
    Ok(vm.string(&text))
}

/// The attribute and the value without it, as in `cols|20`.
fn split(extra: &'static str) -> (&'static str, &'static str) {
    extra.split_once('|').unwrap_or((extra, "0"))
}

fn get_number(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let (name, normal) = split(vm.extra(a));
    let text = attr(vm, id, name);
    let number = text.and_then(|text| integer(&text));
    let number = number.or_else(|| normal.parse().ok()).unwrap_or(0);
    Ok(Value::int(number))
}

/// The whole number at the start of a text.
fn integer(text: &str) -> Option<i32> {
    let text = text.trim_start();
    let sign = usize::from(text.starts_with(['-', '+']));
    let digits = text[sign..].bytes().take_while(u8::is_ascii_digit).count();
    text[..sign + digits].parse().ok()
}

fn set_number(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let (name, _) = split(vm.extra(a));
    let v = vm.arg(a, 0);
    let number = vm.to_int32(v)?;
    set_attr(vm, id, name, Some(&number.to_string()));
    Ok(Value::UNDEFINED)
}

/// One of a few words, as in `method|get|get,post,dialog`: attribute, normal value, all.
fn get_choice(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let mut parts = vm.extra(a).split('|');
    let (name, normal) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let mut all = parts.next().unwrap_or("").split(',');
    let text = attr(vm, id, name).unwrap_or_default().to_ascii_lowercase();
    let found = all.find(|own| **own == *text).unwrap_or(normal);
    Ok(vm.string(found))
}

fn set_choice(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let name = vm.extra(a).split('|').next().unwrap_or("");
    let text = text_arg(vm, a, 0)?;
    set_attr(vm, id, name, Some(&text));
    Ok(Value::UNDEFINED)
}

fn attr(vm: &mut Vm, id: NodeId, name: &str) -> Option<String> {
    let element = doc(vm).element(id);
    element.and_then(|e| e.attr(name)).map(str::to_owned)
}

macro_rules! text {
    ($name:literal) => {
        text!($name, $name)
    };
    ($name:literal, $attribute:literal) => {
        accessor_of($name, get_text, set_text, $attribute)
    };
}

macro_rules! flag {
    ($name:literal) => {
        flag!($name, $name)
    };
    ($name:literal, $attribute:literal) => {
        accessor_of($name, get_flag, set_flag, $attribute)
    };
}

macro_rules! url {
    ($name:literal) => {
        accessor_of($name, get_url, set_text, $name)
    };
}

macro_rules! number {
    ($name:literal) => {
        number!($name, $name)
    };
    ($name:literal, $attribute:literal) => {
        accessor_of($name, get_number, set_number, $attribute)
    };
}

macro_rules! choice {
    ($name:literal, $extra:literal) => {
        accessor_of($name, get_choice, set_choice, $extra)
    };
}

macro_rules! handlers {
    ($($name:literal)*) => {
        &[$(accessor_of(concat!("on", $name), get_handler, put_handler, $name)),*]
    };
}

/// Handlers of elements, documents and the window.
pub(crate) const HANDLERS: &[Member] = handlers![
    "abort" "animationcancel" "animationend" "animationiteration" "animationstart" "auxclick"
    "beforeinput" "blur" "cancel" "canplay" "canplaythrough" "change" "click" "close"
    "contextmenu" "copy" "cut" "dblclick" "drag" "dragend" "dragenter" "dragleave" "dragover"
    "dragstart" "drop" "durationchange" "emptied" "ended" "error" "focus" "formdata" "input"
    "invalid" "keydown" "keypress" "keyup" "load" "loadeddata" "loadedmetadata" "loadstart"
    "mousedown" "mouseenter" "mouseleave" "mousemove" "mouseout" "mouseover" "mouseup" "paste"
    "pause" "play" "playing" "pointercancel" "pointerdown" "pointerenter" "pointerleave"
    "pointermove" "pointerout" "pointerover" "pointerup" "progress" "ratechange" "reset"
    "resize" "scroll" "scrollend" "securitypolicyviolation" "seeked" "seeking" "select"
    "selectionchange" "selectstart" "slotchange" "stalled" "submit" "suspend" "timeupdate"
    "toggle" "transitioncancel" "transitionend" "transitionrun" "transitionstart"
    "volumechange" "waiting" "wheel"
];

pub(crate) const WINDOW_HANDLERS: &[Member] = handlers![
    "afterprint" "beforeprint" "beforeunload" "hashchange" "languagechange" "message"
    "messageerror" "offline" "online" "pagehide" "pageshow" "popstate" "rejectionhandled"
    "storage" "unhandledrejection" "unload"
];

fn click(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    act::click_by_script(vm, id)?;
    Ok(Value::UNDEFINED)
}

/// The text as a person sees it: lines where blocks begin, and nothing that is hidden.
fn inner_text(vm: &mut Vm, id: NodeId) -> String {
    let shown = |vm: &mut Vm, id| page(vm).style(id, "display").unwrap_or_default();
    if !dom::is_connected(doc(vm), id) || shown(vm, id) == "none" {
        return doc(vm).text(id);
    }
    let mut out = String::new();
    // `None` ends a line.
    let mut todo = vec![Some(id)];
    while let Some(next) = todo.pop() {
        let Some(id) = next else {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            continue;
        };
        let doc_ref = doc(vm);
        if let Some(text) = dom::data(doc_ref, id) {
            let is_text = matches!(doc_ref.kind(id), fang_dom::NodeKind::Text(_));
            let mut last = out.chars().next_back().unwrap_or('\n');
            for c in text.chars().filter(|_| is_text) {
                let c = if c.is_ascii_whitespace() { ' ' } else { c };
                if !(c == ' ' && last.is_whitespace()) {
                    out.push(c);
                    last = c;
                }
            }
            continue;
        }
        if is_named(doc(vm), id, "br") {
            out.push('\n');
            continue;
        }
        let display = shown(vm, id);
        if display == "none" || ["script", "style"].iter().any(|n| is_named(doc(vm), id, n)) {
            continue;
        }
        let breaks = !display.starts_with("inline") && display != "contents";
        if breaks {
            todo.push(None);
        }
        let children: Vec<_> = doc(vm).children(id).collect();
        todo.extend(children.into_iter().rev().map(Some));
        if breaks {
            todo.push(None);
        }
    }
    let lines = out
        .trim_matches('\n')
        .split('\n')
        .map(|line| line.trim_matches(' '));
    lines.collect::<Vec<_>>().join("\n")
}

fn get_inner_text(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let text = inner_text(vm, id);
    vm.charge(text.len());
    vm.tick(text.len())?;
    Ok(vm.string(&text))
}

fn set_inner_text(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let text = text_arg(vm, a, 0)?;
    let text = text.replace("\r\n", "\n");
    if !text.contains('\n') {
        let new = match text.is_empty() {
            true => None,
            false => Some(dom::new_text(vm, &text)?),
        };
        dom::replace_children(vm, id, new)?;
        return Ok(Value::UNDEFINED);
    }
    let fragment = crate::world::doc_mut(vm).create_fragment();
    wrap(vm, fragment);
    for (n, line) in text.split('\n').enumerate() {
        if n > 0 {
            let id = dom::new_element(vm, "br", Namespace::Html)?;
            dom::insert(vm, fragment, id, None)?;
        }
        if !line.is_empty() {
            let id = dom::new_text(vm, line)?;
            dom::insert(vm, fragment, id, None)?;
        }
    }
    dom::replace_children(vm, id, Some(fragment))?;
    Ok(Value::UNDEFINED)
}

fn tab_index(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let written = attr(vm, id, "tabindex").and_then(|text| integer(&text));
    let normal = if page(vm).can_focus(id) { 0 } else { -1 };
    Ok(Value::int(written.unwrap_or(normal)))
}

pub(crate) const ELEMENT: &[Member] = &[
    text!("title"),
    text!("lang"),
    text!("nonce"),
    text!("accessKey", "accesskey"),
    text!("enterKeyHint", "enterkeyhint"),
    text!("inputMode", "inputmode"),
    choice!("dir", "dir||ltr,rtl,auto"),
    choice!(
        "contentEditable",
        "contenteditable|inherit|true,false,plaintext-only"
    ),
    flag!("hidden"),
    flag!("autofocus"),
    flag!("inert"),
    getter("isContentEditable", |_, _| Ok(Value::FALSE)),
    accessor(
        "draggable",
        |vm, a| {
            let id = this_element(vm, a)?;
            Ok(Value::bool(
                attr(vm, id, "draggable").as_deref() == Some("true"),
            ))
        },
        |vm, a| {
            let id = this_element(vm, a)?;
            let v = vm.arg(a, 0);
            let text = if vm.to_bool(v) { "true" } else { "false" };
            set_attr(vm, id, "draggable", Some(text));
            Ok(Value::UNDEFINED)
        },
    ),
    choice!("spellcheck", "spellcheck|true|true,false"),
    accessor_of("tabIndex", tab_index, set_number, "tabindex"),
    accessor("innerText", get_inner_text, set_inner_text),
    getter("outerText", get_inner_text),
    getter("dataset", dataset),
    accessor(
        "style",
        |vm, a| {
            let id = this_element(vm, a)?;
            style::inline(vm, id)
        },
        |vm, a| {
            let id = this_element(vm, a)?;
            let text = text_arg(vm, a, 0)?;
            set_attr(vm, id, "style", Some(&text));
            Ok(Value::UNDEFINED)
        },
    ),
    method("click", 0, click),
    method("focus", 0, |vm, a| {
        let id = this_element(vm, a)?;
        act::focus(vm, id)?;
        Ok(Value::UNDEFINED)
    }),
    method("blur", 0, |vm, a| {
        let id = this_element(vm, a)?;
        act::blur(vm, id)?;
        Ok(Value::UNDEFINED)
    }),
    Member::All(crate::element::PLACE),
    Member::All(HANDLERS),
];

// Links

/// A part of the address of a link, by the name of the property.
fn link_part(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let name = vm.native_name(a);
    let href = attr(vm, id, "href");
    let url = href.and_then(|href| page(vm).base().join(href.trim()).ok());
    let text = match &url {
        Some(url) => crate::bits::url_part(url, name),
        None if name == "protocol" => ":".into(),
        None => String::new(),
    };
    Ok(vm.string(&text))
}

fn set_link_part(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let name = vm.native_name(a);
    let text = text_arg(vm, a, 0)?;
    let href = attr(vm, id, "href");
    if let Some(mut url) = href.and_then(|href| page(vm).base().join(href.trim()).ok()) {
        crate::bits::set_url_part(&mut url, name, &text);
        set_attr(vm, id, "href", Some(url.as_str()));
    }
    Ok(Value::UNDEFINED)
}

pub(crate) const ANCHOR: &[Member] = &[
    url!("href"),
    text!("target"),
    text!("download"),
    text!("rel"),
    text!("ping"),
    text!("hreflang"),
    text!("type"),
    text!("name"),
    text!("referrerPolicy", "referrerpolicy"),
    accessor("text", get_content, set_content),
    getter("origin", link_part),
    accessor("protocol", link_part, set_link_part),
    accessor("host", link_part, set_link_part),
    accessor("hostname", link_part, set_link_part),
    accessor("port", link_part, set_link_part),
    accessor("pathname", link_part, set_link_part),
    accessor("search", link_part, set_link_part),
    accessor("hash", link_part, set_link_part),
    accessor("username", link_part, set_link_part),
    accessor("password", link_part, set_link_part),
    getter("relList", rel_list),
    method("toString", 0, |vm, a| {
        let id = this_element(vm, a)?;
        let href = attr(vm, id, "href").unwrap_or_default();
        let text = page(vm)
            .base()
            .join(href.trim())
            .map_or(href.clone(), String::from);
        Ok(vm.string(&text))
    }),
];

fn rel_list(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    lists::own(vm, id, Part::Tokens("rel"), What::Words("rel"))
}

/// All text inside.
fn get_content(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let text = doc(vm).text(id);
    Ok(vm.string(&text))
}

fn set_content(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let text = text_arg(vm, a, 0)?;
    let new = match text.is_empty() {
        true => None,
        false => Some(dom::new_text(vm, &text)?),
    };
    dom::replace_children(vm, id, new)?;
    Ok(Value::UNDEFINED)
}

pub(crate) const LINK: &[Member] = &[
    url!("href"),
    text!("rel"),
    text!("media"),
    text!("type"),
    text!("as"),
    text!("integrity"),
    text!("hreflang"),
    text!("crossOrigin", "crossorigin"),
    text!("referrerPolicy", "referrerpolicy"),
    flag!("disabled"),
    getter("relList", rel_list),
    getter("sheet", crate::bits::sheet),
];

pub(crate) const STYLE: &[Member] = &[
    text!("media"),
    text!("type"),
    flag!("disabled"),
    getter("sheet", crate::bits::sheet),
];

pub(crate) const SCRIPT: &[Member] = &[
    url!("src"),
    text!("type"),
    text!("charset"),
    text!("integrity"),
    text!("crossOrigin", "crossorigin"),
    text!("referrerPolicy", "referrerpolicy"),
    flag!("defer"),
    flag!("noModule", "nomodule"),
    accessor("text", get_content, set_content),
    accessor(
        "async",
        |vm, a| {
            let id = this_element(vm, a)?;
            let is_set = attr(vm, id, "async").is_some();
            let world = world(vm);
            let is_new = world.loading.is_made(id) && !world.loading.in_order.contains(&id);
            Ok(Value::bool(is_set || is_new))
        },
        |vm, a| {
            let id = this_element(vm, a)?;
            let v = vm.arg(a, 0);
            let on = vm.to_bool(v);
            world(vm).loading.in_order.insert(id);
            set_attr(vm, id, "async", on.then_some(""));
            Ok(Value::UNDEFINED)
        },
    ),
];

pub(crate) const META: &[Member] = &[
    text!("content"),
    text!("name"),
    text!("httpEquiv", "http-equiv"),
    text!("media"),
];

pub(crate) const BASE: &[Member] = &[url!("href"), text!("target")];
pub(crate) const TITLE: &[Member] = &[accessor("text", get_content, set_content)];

// Pictures and media

fn picture_size(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let name = vm.native_name(a);
    let known = page(vm).picture(id);
    let is_width = name.ends_with("idth");
    let natural = known.map_or(0.0, |(w, h, _)| if is_width { w } else { h });
    if name.starts_with("natural") {
        return Ok(Value::int(natural as i32));
    }
    if dom::is_connected(doc(vm), id)
        && let Some(area) = page(vm).areas(id).first()
    {
        let size = if is_width { area.width } else { area.height };
        return Ok(Value::int(size.round() as i32));
    }
    let written = attr(vm, id, name).and_then(|text| integer(&text));
    Ok(Value::int(written.unwrap_or(natural as i32)))
}

pub(crate) const IMAGE: &[Member] = &[
    url!("src"),
    text!("srcset"),
    text!("sizes"),
    text!("alt"),
    text!("useMap", "usemap"),
    text!("name"),
    text!("crossOrigin", "crossorigin"),
    text!("referrerPolicy", "referrerpolicy"),
    text!("fetchPriority", "fetchpriority"),
    choice!("loading", "loading|eager|lazy,eager"),
    choice!("decoding", "decoding|auto|sync,async,auto"),
    flag!("isMap", "ismap"),
    accessor_of("width", picture_size, set_number, "width"),
    accessor_of("height", picture_size, set_number, "height"),
    getter("naturalWidth", picture_size),
    getter("naturalHeight", picture_size),
    getter("currentSrc", |vm, a| {
        let id = this_element(vm, a)?;
        let src = attr(vm, id, "src").unwrap_or_default();
        let text = page(vm)
            .base()
            .join(src.trim())
            .map_or(src.clone(), String::from);
        Ok(vm.string(&text))
    }),
    getter("complete", |vm, a| {
        let id = this_element(vm, a)?;
        let has_source = attr(vm, id, "src").is_some_and(|src| !src.is_empty());
        let done = page(vm).picture(id).is_some_and(|(_, _, done)| done);
        Ok(Value::bool(!has_source || done))
    }),
    method("decode", 0, |vm, _| {
        let promise = vm.new_promise();
        vm.settle(promise, Ok(Value::UNDEFINED));
        Ok(Value::obj(promise))
    }),
];

/// `new Image(width, height)`, `new Option(text, value, defaultSelected, selected)` and
/// `new Audio(src)`.
pub(crate) const MAKE: NativeFn = |vm, a| {
    let (name, class) = match vm.native_name(a) {
        "Option" => ("option", Class::HTMLOptionElement),
        "Audio" => ("audio", Class::HTMLAudioElement),
        _ => ("img", Class::HTMLImageElement),
    };
    let proto = vm.proto_of_new(a, class as u16)?;
    let id = dom::new_element(vm, name, Namespace::Html)?;
    let v = crate::world::wrap_as(vm, id, proto);
    let names: &[&str] = match name {
        "option" => &["", "value"],
        "audio" => &["src"],
        _ => &["width", "height"],
    };
    for (n, name) in names.iter().enumerate() {
        let v = vm.arg(a, n);
        if v.is_undefined() {
            continue;
        }
        let text = vm.to_text(v)?;
        if !name.is_empty() {
            set_attr(vm, id, name, Some(&text));
        } else if !text.is_empty() {
            let text = dom::new_text(vm, &text)?;
            dom::insert(vm, id, text, None)?;
        }
    }
    let (written, selected) = (vm.arg(a, 2), vm.arg(a, 3));
    if name == "option" && (vm.to_bool(written) || vm.to_bool(selected)) {
        set_attr(vm, id, "selected", Some(""));
    }
    Ok(v)
};

fn refuse(vm: &mut Vm, _: &Args) -> Res<Value> {
    let promise = vm.new_promise();
    let class = crate::bits::value(vm, crate::bits::File::Misc, "DOMException")?;
    let message = vm.string("Fang cannot play this yet");
    let name = vm.string("NotSupportedError");
    let error = vm.construct(class, &[message, name], class)?;
    vm.settle(promise, Err(error));
    Ok(Value::obj(promise))
}

fn nothing(_: &mut Vm, _: &Args) -> Res<Value> {
    Ok(Value::UNDEFINED)
}

pub(crate) const MEDIA: &[Member] = &[
    url!("src"),
    text!("preload"),
    text!("crossOrigin", "crossorigin"),
    flag!("autoplay"),
    flag!("loop"),
    flag!("controls"),
    flag!("defaultMuted", "muted"),
    flag!("muted"),
    getter("paused", |_, _| Ok(Value::TRUE)),
    getter("ended", |_, _| Ok(Value::FALSE)),
    getter("seeking", |_, _| Ok(Value::FALSE)),
    getter("duration", |_, _| Ok(Value::num(f64::NAN))),
    getter("readyState", |_, _| Ok(Value::int(0))),
    getter("networkState", |_, _| Ok(Value::int(3))),
    getter("error", |_, _| Ok(Value::NULL)),
    accessor("currentTime", |_, _| Ok(Value::int(0)), nothing),
    accessor("volume", |_, _| Ok(Value::int(1)), nothing),
    accessor("playbackRate", |_, _| Ok(Value::int(1)), nothing),
    method("play", 0, refuse),
    method("pause", 0, nothing),
    method("load", 0, nothing),
    // Fang plays nothing yet, so the honest answer is the empty one.
    method("canPlayType", 1, |vm, _| Ok(vm.string(""))),
];

pub(crate) const VIDEO: &[Member] = &[
    url!("poster"),
    number!("width"),
    number!("height"),
    flag!("playsInline", "playsinline"),
    getter("videoWidth", |_, _| Ok(Value::int(0))),
    getter("videoHeight", |_, _| Ok(Value::int(0))),
];

pub(crate) const CANVAS: &[Member] = &[
    number!("width", "width|300"),
    number!("height", "height|150"),
    method("getContext", 1, |_, _| Ok(Value::NULL)),
    method("toDataURL", 0, |vm, _| Ok(vm.string("data:,"))),
];

pub(crate) const FRAME: &[Member] = &[
    url!("src"),
    text!("srcdoc"),
    text!("name"),
    text!("width"),
    text!("height"),
    text!("allow"),
    text!("sandbox"),
    text!("loading"),
    text!("scrolling"),
    text!("frameBorder", "frameborder"),
    text!("referrerPolicy", "referrerpolicy"),
    flag!("allowFullscreen", "allowfullscreen"),
    getter("contentWindow", |_, _| Ok(Value::NULL)),
    getter("contentDocument", |_, _| Ok(Value::NULL)),
];

pub(crate) const SOURCE: &[Member] = &[
    url!("src"),
    text!("srcset"),
    text!("sizes"),
    text!("type"),
    text!("media"),
];

// Controls

fn held(vm: &mut Vm, id: NodeId) -> String {
    let page = page(vm);
    let (doc, controls) = (page.doc(), page.controls());
    match kind(doc, id) {
        Some(kind) if kind.is_text() => controls.text(doc, id).into_owned(),
        Some(Kind::Select) => {
            let chosen = controls.chosen(doc, id);
            chosen
                .first()
                .map_or(String::new(), |id| option_value(doc, *id))
        }
        Some(Kind::File) => match controls.files(id) {
            [first, ..] => format!("C:\\fakepath\\{}", first.name),
            [] => String::new(),
        },
        Some(Kind::Check | Kind::Radio) => {
            let written = doc.element(id).and_then(|e| e.attr("value"));
            written.unwrap_or("on").to_owned()
        }
        _ => {
            let written = doc.element(id).and_then(|e| e.attr("value"));
            written.unwrap_or("").to_owned()
        }
    }
}

pub(crate) fn option_value(doc: &fang_dom::Document, id: NodeId) -> String {
    let written = doc.element(id).and_then(|e| e.attr("value"));
    written.map_or_else(|| option_text(doc, id), str::to_owned)
}

fn option_text(doc: &fang_dom::Document, id: NodeId) -> String {
    let text = doc.text(id);
    text.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}

fn get_value(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let text = held(vm, id);
    Ok(vm.string(&text))
}

/// Changes what a control holds, without events.
fn set_value(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let v = vm.arg(a, 0);
    let text = if v.is_null() {
        String::new()
    } else {
        vm.to_text(v)?
    };
    match kind(doc(vm), id) {
        Some(kind) if kind.is_text() => {
            if held(vm, id) == text {
                return Ok(Value::UNDEFINED);
            }
            vm.charge(text.len());
            let (doc, controls) = page(vm).forms();
            controls.set_text(doc, id, &text);
            touch(vm, Touch::State(id));
            // The person did not write this, so it is no change of theirs.
            if world(vm).focused == Some(id) {
                world(vm).before = Some(held(vm, id));
            }
        }
        Some(Kind::Select) => {
            let page = page(vm);
            let mut options = fang_forms::options(page.doc(), id).into_iter();
            let found = options.find(|id| option_value(page.doc(), *id) == text);
            choose(vm, id, found.into_iter().collect());
        }
        Some(Kind::File) => {
            if text.is_empty() {
                page(vm).forms().1.set_files(id, Vec::new());
                touch(vm, Touch::State(id));
            }
        }
        _ => set_attr(vm, id, "value", Some(&text)),
    }
    Ok(Value::UNDEFINED)
}

pub(crate) fn choose(vm: &mut Vm, select: NodeId, options: Vec<NodeId>) {
    page(vm).forms().1.choose(select, options);
    touch(vm, Touch::State(select));
}

pub(crate) fn selected_index(vm: &mut Vm, select: NodeId) -> i32 {
    let page = page(vm);
    let chosen = page.controls().chosen(page.doc(), select);
    let mut options = fang_forms::options(page.doc(), select).into_iter();
    let at = chosen
        .first()
        .and_then(|first| options.position(|id| id == *first));
    at.map_or(-1, |at| at as i32)
}

pub(crate) fn select_index(vm: &mut Vm, select: NodeId, n: i32) {
    let options = fang_forms::options(doc(vm), select);
    let found = usize::try_from(n)
        .ok()
        .and_then(|n| options.get(n).copied());
    choose(vm, select, found.into_iter().collect());
}

fn get_checked(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let page = page(vm);
    Ok(Value::bool(page.controls().is_checked(page.doc(), id)))
}

fn set_checked(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let v = vm.arg(a, 0);
    act::check(vm, id, vm.to_bool(v));
    Ok(Value::UNDEFINED)
}

fn get_form(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let form = form_of(doc(vm), id);
    Ok(wrap_some(vm, form))
}

/// Which part of the text is selected, in units of UTF-16.
fn selection(vm: &mut Vm, id: NodeId) -> (usize, usize) {
    let page = page(vm);
    let text = page.controls().text(page.doc(), id);
    let Some(editor) = page.controls().editor(id) else {
        let end = text.encode_utf16().count();
        return (end, end);
    };
    let range = editor.selection();
    let units = |at: usize| text[..at].encode_utf16().count();
    (units(range.start), units(range.end))
}

fn select_range(vm: &mut Vm, id: NodeId, from: usize, to: usize) {
    let (doc, controls) = page(vm).forms();
    let Some(editor) = controls.edit(doc, id) else {
        return;
    };
    let place = |units: usize| {
        let mut seen = 0;
        let text = editor.text();
        let found = text.char_indices().find(|(_, c)| {
            seen += c.len_utf16();
            seen > units
        });
        found.map_or(text.len(), |(at, _)| at)
    };
    let (from, to) = (place(from.min(to)), place(to));
    editor.place(from, false);
    editor.place(to, true);
    touch(vm, Touch::State(id));
}

/// `selectionStart` and `selectionEnd`.
fn get_selected(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    if !kind(doc(vm), id).is_some_and(Kind::is_text) {
        return Ok(Value::NULL);
    }
    let (from, to) = selection(vm, id);
    let is_start = vm.native_name(a) == "selectionStart";
    Ok(Value::int(if is_start { from } else { to } as i32))
}

fn set_selected(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let v = vm.arg(a, 0);
    let n = vm.to_uint32(v)? as usize;
    let (from, to) = selection(vm, id);
    if vm.native_name(a) == "selectionStart" {
        select_range(vm, id, n, to.max(n));
    } else {
        select_range(vm, id, from.min(n), n);
    }
    Ok(Value::UNDEFINED)
}

/// What fields and buttons have in common.
const CONTROL: &[Member] = &[
    text!("name"),
    flag!("disabled"),
    flag!("required"),
    getter("form", get_form),
    getter("labels", |vm, a| {
        let id = this_element(vm, a)?;
        let label = fang_forms::label_of(doc(vm), id);
        let labels: Vec<_> = label.into_iter().collect();
        lists::fixed(vm, &labels)
    }),
    getter("willValidate", |vm, a| {
        let id = this_element(vm, a)?;
        let doc = doc(vm);
        let counts = kind(doc, id).is_some_and(|kind| !kind.is_button() && kind != Kind::Hidden);
        Ok(Value::bool(counts && !fang_forms::is_disabled(doc, id)))
    }),
    getter("validity", |vm, a| {
        let id = this_element(vm, a)?;
        let class = (&PLAIN, Class::ValidityState);
        part(vm, id, Part::Validity, class, || Thing::Validity(id))
    }),
    getter("validationMessage", |vm, a| {
        let id = this_element(vm, a)?;
        let text = match fault(vm, id) {
            Some(Fault::Custom(text)) => text,
            Some(_) => "Please correct this field.".into(),
            None => String::new(),
        };
        Ok(vm.string(&text))
    }),
    method("checkValidity", 0, |vm, a| {
        let id = this_element(vm, a)?;
        check_validity(vm, id)
    }),
    method("reportValidity", 0, |vm, a| {
        let id = this_element(vm, a)?;
        check_validity(vm, id)
    }),
    method("setCustomValidity", 1, |vm, a| {
        let id = this_element(vm, a)?;
        let text = text_arg(vm, a, 0)?;
        page(vm).forms().1.set_message(id, text);
        touch(vm, Touch::State(id));
        Ok(Value::UNDEFINED)
    }),
];

fn fault(vm: &mut Vm, id: NodeId) -> Option<Fault> {
    let page = page(vm);
    page.controls().fault(page.doc(), id)
}

fn check_validity(vm: &mut Vm, id: NodeId) -> Res<Value> {
    let wrong: Vec<_> = if is_named(doc(vm), id, "form") {
        let page = page(vm);
        let members = fang_forms::members(page.doc(), id).into_iter();
        let wrong = members.filter(|id| page.controls().fault(page.doc(), *id).is_some());
        wrong.collect()
    } else {
        fault(vm, id).map(|_| id).into_iter().collect()
    };
    for id in &wrong {
        let init = crate::events::Init::new(Class::Event).cancelable();
        crate::events::fire(vm, crate::world::Target::Node(*id), "invalid", init)?;
    }
    Ok(Value::bool(wrong.is_empty()))
}

/// `field.validity`, by the name of the property.
fn validity(vm: &mut Vm, a: &Args) -> Res<Value> {
    let at = thing_of(vm, a.this);
    let Some(Thing::Validity(id)) = at.and_then(|at| world(vm).thing(at)) else {
        return vm.type_error("Illegal invocation");
    };
    let id = *id;
    let name = match fault(vm, id) {
        None => "valid",
        Some(Fault::Missing | Fault::Unchecked | Fault::Unchosen) => "valueMissing",
        Some(Fault::Email | Fault::Url) => "typeMismatch",
        Some(Fault::Number) => "badInput",
        Some(Fault::Small(_)) => "rangeUnderflow",
        Some(Fault::Large(_)) => "rangeOverflow",
        Some(Fault::Step) => "stepMismatch",
        Some(Fault::Short(_)) => "tooShort",
        Some(Fault::Pattern(_)) => "patternMismatch",
        Some(Fault::Custom(_)) => "customError",
    };
    Ok(Value::bool(name == vm.native_name(a)))
}

pub(crate) const VALIDITY: &[Member] = &[
    getter("valid", validity),
    getter("valueMissing", validity),
    getter("typeMismatch", validity),
    getter("badInput", validity),
    getter("rangeUnderflow", validity),
    getter("rangeOverflow", validity),
    getter("stepMismatch", validity),
    getter("tooShort", validity),
    getter("tooLong", validity),
    getter("patternMismatch", validity),
    getter("customError", validity),
];

/// What `<input>` and `<textarea>` have in common.
const FIELD: &[Member] = &[
    text!("placeholder"),
    text!("autocomplete"),
    flag!("readOnly", "readonly"),
    number!("minLength", "minlength|-1"),
    number!("maxLength", "maxlength|-1"),
    accessor("value", get_value, set_value),
    accessor("selectionStart", get_selected, set_selected),
    accessor("selectionEnd", get_selected, set_selected),
    accessor("selectionDirection", |vm, _| Ok(vm.string("none")), nothing),
    method("select", 0, |vm, a| {
        let id = this_element(vm, a)?;
        select_range(vm, id, 0, usize::MAX);
        Ok(Value::UNDEFINED)
    }),
    method("setSelectionRange", 2, |vm, a| {
        let id = this_element(vm, a)?;
        let (from, to) = (vm.arg(a, 0), vm.arg(a, 1));
        let (from, to) = (vm.to_uint32(from)?, vm.to_uint32(to)?);
        select_range(vm, id, from as usize, to as usize);
        Ok(Value::UNDEFINED)
    }),
    method("setRangeText", 1, |vm, a| {
        let id = this_element(vm, a)?;
        let text = text_arg(vm, a, 0)?;
        let (from, to) = (vm.arg(a, 1), vm.arg(a, 2));
        if !from.is_undefined() {
            let (from, to) = (vm.to_uint32(from)?, vm.to_uint32(to)?);
            select_range(vm, id, from as usize, to as usize);
        }
        let (doc, controls) = page(vm).forms();
        if let Some(editor) = controls.edit(doc, id) {
            editor.insert(&text);
        }
        touch(vm, Touch::State(id));
        Ok(Value::UNDEFINED)
    }),
];

const INPUT_TYPES: &str = "type|text|hidden,text,search,tel,url,email,password,date,month,week,\
time,datetime-local,number,range,color,checkbox,radio,file,submit,image,reset,button";

pub(crate) const INPUT: &[Member] = &[
    accessor_of("type", get_choice, set_choice, INPUT_TYPES),
    text!("defaultValue", "value"),
    text!("accept"),
    text!("alt"),
    text!("min"),
    text!("max"),
    text!("step"),
    text!("pattern"),
    text!("formAction", "formaction"),
    text!("formMethod", "formmethod"),
    url!("src"),
    number!("size", "size|20"),
    number!("width"),
    number!("height"),
    flag!("multiple"),
    flag!("defaultChecked", "checked"),
    flag!("formNoValidate", "formnovalidate"),
    accessor("checked", get_checked, set_checked),
    accessor("indeterminate", get_kept, set_kept),
    accessor(
        "valueAsNumber",
        |vm, a| {
            let id = this_element(vm, a)?;
            let text = held(vm, id);
            Ok(Value::num(
                text.trim().replace(',', ".").parse().unwrap_or(f64::NAN),
            ))
        },
        set_value,
    ),
    getter("files", |vm, a| {
        let id = this_element(vm, a)?;
        if kind(doc(vm), id) != Some(Kind::File) {
            return Ok(Value::NULL);
        }
        // Only their names, until files can be read.
        let files: Vec<_> = page(vm).controls().files(id).to_vec();
        let mut list = Vec::new();
        for file in files {
            let object = vm.object();
            let name = vm.string(&file.name);
            vm.put_name(object, "name", name)?;
            vm.put_name(object, "size", Value::num(file.size as f64))?;
            let kind = vm.string("");
            vm.put_name(object, "type", kind)?;
            list.push(Value::obj(object));
        }
        Ok(Value::obj(vm.array(list)))
    }),
    method("stepUp", 0, step),
    method("stepDown", 0, step),
    method("showPicker", 0, nothing),
    Member::All(CONTROL),
    Member::All(FIELD),
];

fn step(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let v = vm.arg(a, 0);
    let count = if v.is_undefined() {
        1.0
    } else {
        vm.to_number(v)?
    };
    let step = attr(vm, id, "step").and_then(|step| step.trim().parse::<f64>().ok());
    let own: f64 = held(vm, id).trim().parse().unwrap_or(0.0);
    let by = count * step.unwrap_or(1.0);
    let new = if vm.native_name(a) == "stepUp" {
        own + by
    } else {
        own - by
    };
    let text = new.to_string();
    let (doc, controls) = page(vm).forms();
    controls.set_text(doc, id, &text);
    touch(vm, Touch::State(id));
    Ok(Value::UNDEFINED)
}

/// A property that only the object of the element knows. Fang does not show it yet.
fn get_kept(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    Ok(Value::bool(world(vm).marked.contains(&id)))
}

fn set_kept(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    let v = vm.arg(a, 0);
    if vm.to_bool(v) {
        world(vm).marked.insert(id);
    } else {
        world(vm).marked.remove(&id);
    }
    Ok(Value::UNDEFINED)
}

pub(crate) const AREA: &[Member] = &[
    getter("type", |vm, _| Ok(vm.string("textarea"))),
    accessor("defaultValue", get_content, set_content),
    getter("textLength", |vm, a| {
        let id = this_element(vm, a)?;
        let count = held(vm, id).encode_utf16().count();
        Ok(Value::int(count as i32))
    }),
    number!("rows", "rows|2"),
    number!("cols", "cols|20"),
    text!("wrap"),
    Member::All(CONTROL),
    Member::All(FIELD),
];

pub(crate) const BUTTON: &[Member] = &[
    choice!("type", "type|submit|submit,reset,button"),
    text!("value"),
    text!("formAction", "formaction"),
    text!("formMethod", "formmethod"),
    flag!("formNoValidate", "formnovalidate"),
    Member::All(CONTROL),
];

pub(crate) const SELECT: &[Member] = &[
    getter("type", |vm, a| {
        let id = this_element(vm, a)?;
        let many = attr(vm, id, "multiple").is_some();
        Ok(vm.string(if many {
            "select-multiple"
        } else {
            "select-one"
        }))
    }),
    flag!("multiple"),
    number!("size"),
    text!("autocomplete"),
    accessor("value", get_value, set_value),
    accessor(
        "selectedIndex",
        |vm, a| {
            let id = this_element(vm, a)?;
            Ok(Value::int(selected_index(vm, id)))
        },
        |vm, a| {
            let id = this_element(vm, a)?;
            let v = vm.arg(a, 0);
            let n = vm.to_int32(v)?;
            select_index(vm, id, n);
            Ok(Value::UNDEFINED)
        },
    ),
    getter("options", |vm, a| {
        let id = this_element(vm, a)?;
        lists::own(vm, id, Part::Options, What::Options)
    }),
    getter("selectedOptions", |vm, a| {
        let id = this_element(vm, a)?;
        lists::own(vm, id, Part::Selected, What::Selected)
    }),
    accessor(
        "length",
        |vm, a| {
            let id = this_element(vm, a)?;
            Ok(Value::int(fang_forms::options(doc(vm), id).len() as i32))
        },
        |vm, a| {
            let id = this_element(vm, a)?;
            let v = vm.arg(a, 0);
            let new = vm.to_uint32(v)? as usize;
            let old = fang_forms::options(doc(vm), id).len();
            lists::set_length(vm, id, old, new)?;
            Ok(Value::UNDEFINED)
        },
    ),
    method("add", 1, |vm, a| {
        let id = this_element(vm, a)?;
        lists::add_option(vm, a, id)
    }),
    method("item", 1, |vm, a| {
        let id = this_element(vm, a)?;
        let v = vm.arg(a, 0);
        let n = vm.to_uint32(v)? as usize;
        let found = fang_forms::options(doc(vm), id).get(n).copied();
        Ok(wrap_some(vm, found))
    }),
    // Without an argument it is the one of every element.
    method("remove", 0, |vm, a| {
        let id = this_element(vm, a)?;
        if a.len == 0 {
            dom::remove(vm, id)?;
            return Ok(Value::UNDEFINED);
        }
        let v = vm.arg(a, 0);
        let n = vm.to_uint32(v)? as usize;
        if let Some(id) = fang_forms::options(doc(vm), id).get(n).copied() {
            dom::remove(vm, id)?;
        }
        Ok(Value::UNDEFINED)
    }),
    Member::All(CONTROL),
];

fn select_around(vm: &mut Vm, id: NodeId) -> Option<NodeId> {
    let doc = doc(vm);
    let mut around = std::iter::successors(doc.parent(id), |id| doc.parent(*id));
    around.find(|id| is_named(doc, *id, "select"))
}

pub(crate) const OPTION: &[Member] = &[
    flag!("disabled"),
    flag!("defaultSelected", "selected"),
    accessor_of(
        "label",
        |vm, a| {
            let id = this_element(vm, a)?;
            let text = attr(vm, id, "label").unwrap_or_else(|| option_text(doc(vm), id));
            Ok(vm.string(&text))
        },
        set_text,
        "label",
    ),
    accessor_of(
        "value",
        |vm, a| {
            let id = this_element(vm, a)?;
            let text = option_value(doc(vm), id);
            Ok(vm.string(&text))
        },
        set_text,
        "value",
    ),
    accessor(
        "text",
        |vm, a| {
            let id = this_element(vm, a)?;
            let text = option_text(doc(vm), id);
            Ok(vm.string(&text))
        },
        set_content,
    ),
    getter("form", |vm, a| {
        let id = this_element(vm, a)?;
        let form = select_around(vm, id).and_then(|select| form_of(doc(vm), select));
        Ok(wrap_some(vm, form))
    }),
    getter("index", |vm, a| {
        let id = this_element(vm, a)?;
        let Some(select) = select_around(vm, id) else {
            return Ok(Value::int(0));
        };
        let mut options = fang_forms::options(doc(vm), select).into_iter();
        Ok(Value::int(
            options.position(|own| own == id).unwrap_or(0) as i32
        ))
    }),
    accessor(
        "selected",
        |vm, a| {
            let id = this_element(vm, a)?;
            let Some(select) = select_around(vm, id) else {
                return get_flag_named(vm, id, "selected");
            };
            let page = page(vm);
            Ok(Value::bool(
                page.controls().chosen(page.doc(), select).contains(&id),
            ))
        },
        |vm, a| {
            let id = this_element(vm, a)?;
            let v = vm.arg(a, 0);
            let on = vm.to_bool(v);
            let Some(select) = select_around(vm, id) else {
                set_attr(vm, id, "selected", on.then_some(""));
                return Ok(Value::UNDEFINED);
            };
            let many = attr(vm, select, "multiple").is_some();
            let page = page(vm);
            let old = page.controls().chosen(page.doc(), select);
            let options = fang_forms::options(page.doc(), select).into_iter();
            let chosen = options.filter(|own| match *own == id {
                true => on,
                false => old.contains(own) && (many || !on),
            });
            let chosen = chosen.collect();
            choose(vm, select, chosen);
            Ok(Value::UNDEFINED)
        },
    ),
];

fn get_flag_named(vm: &mut Vm, id: NodeId, name: &str) -> Res<Value> {
    Ok(Value::bool(attr(vm, id, name).is_some()))
}

pub(crate) const OPTGROUP: &[Member] = &[flag!("disabled"), text!("label")];

pub(crate) const FORM: &[Member] = &[
    accessor_of(
        "action",
        |vm, a| {
            let id = this_element(vm, a)?;
            let action = attr(vm, id, "action").unwrap_or_default();
            let url = match action.trim() {
                "" => page(vm).url().to_string(),
                action => page(vm)
                    .base()
                    .join(action)
                    .map_or(action.into(), String::from),
            };
            Ok(vm.string(&url))
        },
        set_text,
        "action",
    ),
    choice!("method", "method|get|get,post,dialog"),
    choice!(
        "enctype",
        "enctype|application/x-www-form-urlencoded|application/x-www-form-urlencoded,multipart/form-data,text/plain"
    ),
    text!("name"),
    text!("target"),
    text!("rel"),
    text!("acceptCharset", "accept-charset"),
    text!("autocomplete"),
    flag!("noValidate", "novalidate"),
    getter("elements", |vm, a| {
        let id = this_element(vm, a)?;
        lists::own(vm, id, Part::Elements, What::Controls)
    }),
    getter("length", |vm, a| {
        let id = this_element(vm, a)?;
        let list = lists::own(vm, id, Part::Elements, What::Controls)?;
        match list.as_obj() {
            Some(list) => vm.get_name(list, "length"),
            None => Ok(Value::int(0)),
        }
    }),
    method("submit", 0, |vm, a| {
        let id = this_element(vm, a)?;
        act::submit(vm, id, None, Press::default(), false)?;
        Ok(Value::UNDEFINED)
    }),
    method("requestSubmit", 0, |vm, a| {
        let id = this_element(vm, a)?;
        let button = maybe_node(vm, a, 0)?;
        act::submit(vm, id, button, Press::default(), true)?;
        Ok(Value::UNDEFINED)
    }),
    method("reset", 0, |vm, a| {
        let id = this_element(vm, a)?;
        act::reset(vm, id)?;
        Ok(Value::UNDEFINED)
    }),
    method("checkValidity", 0, |vm, a| {
        let id = this_element(vm, a)?;
        check_validity(vm, id)
    }),
    method("reportValidity", 0, |vm, a| {
        let id = this_element(vm, a)?;
        page(vm).check_form(id, None);
        check_validity(vm, id)
    }),
];

pub(crate) const LABEL: &[Member] = &[
    text!("htmlFor", "for"),
    getter("form", get_form),
    getter("control", |vm, a| {
        let id = this_element(vm, a)?;
        let control = fang_forms::labelled(doc(vm), id);
        Ok(wrap_some(vm, control))
    }),
];

pub(crate) const FIELDSET: &[Member] = &[
    text!("name"),
    flag!("disabled"),
    getter("form", get_form),
    getter("type", |vm, _| Ok(vm.string("fieldset"))),
    getter("elements", |vm, a| {
        let id = this_element(vm, a)?;
        lists::own(vm, id, Part::Elements, What::Controls)
    }),
];

pub(crate) const OUTPUT: &[Member] = &[
    text!("name"),
    getter("form", get_form),
    accessor("value", get_content, set_content),
    accessor("defaultValue", get_content, set_content),
];

pub(crate) const PROGRESS: &[Member] = &[number!("max", "max|1"), number!("value"), number!("min")];

// Tables

fn own_rows(vm: &mut Vm, a: &Args, what: What) -> Res<Value> {
    let id = this_element(vm, a)?;
    lists::own(vm, id, Part::Elements, what)
}

/// Adds a row to a table or a part of it, or a cell to a row.
fn insert_part(vm: &mut Vm, a: &Args, name: &str, what: &What) -> Res<Value> {
    let id = this_element(vm, a)?;
    let v = vm.arg(a, 0);
    let at = if v.is_undefined() {
        -1
    } else {
        vm.to_int32(v)?
    };
    let old = lists::find(world(vm), id, what);
    if at < -1 || at as i64 > old.len() as i64 {
        return crate::world::fail(vm, "IndexSizeError", "There are not so many");
    }
    let new = dom::new_element(vm, name, Namespace::Html)?;
    let v = wrap(vm, new);
    let before = usize::try_from(at).ok().and_then(|at| old.get(at).copied());
    let parent = match before.or(old.last().copied()) {
        Some(near) => doc(vm).parent(near).unwrap_or(id),
        None if is_named(doc(vm), id, "table") => {
            let doc = doc(vm);
            let body = doc.children(id).find(|id| is_named(doc, *id, "tbody"));
            match body {
                Some(body) => body,
                None => {
                    let body = dom::new_element(vm, "tbody", Namespace::Html)?;
                    dom::insert(vm, id, body, None)?;
                    body
                }
            }
        }
        None => id,
    };
    dom::insert(vm, parent, new, before)?;
    Ok(v)
}

fn delete_part(vm: &mut Vm, a: &Args, what: &What) -> Res<Value> {
    let id = this_element(vm, a)?;
    let v = vm.arg(a, 0);
    let at = vm.to_int32(v)?;
    let all = lists::find(world(vm), id, what);
    let at = if at == -1 { all.len() as i32 - 1 } else { at };
    match usize::try_from(at).ok().and_then(|at| all.get(at)) {
        Some(id) => dom::remove(vm, *id)?,
        None if all.is_empty() => {}
        None => return crate::world::fail(vm, "IndexSizeError", "There are not so many"),
    }
    Ok(Value::UNDEFINED)
}

pub(crate) const TABLE: &[Member] = &[
    getter("rows", |vm, a| own_rows(vm, a, What::Rows)),
    getter("tBodies", |vm, a| {
        let id = this_element(vm, a)?;
        lists::new(vm, id, What::Own(&["tbody"]))
    }),
    getter("tHead", |vm, a| table_part(vm, a, "thead")),
    getter("tFoot", |vm, a| table_part(vm, a, "tfoot")),
    getter("caption", |vm, a| table_part(vm, a, "caption")),
    method("insertRow", 0, |vm, a| {
        insert_part(vm, a, "tr", &What::Rows)
    }),
    method("deleteRow", 1, |vm, a| delete_part(vm, a, &What::Rows)),
    method("createTHead", 0, |vm, a| new_part(vm, a, "thead")),
    method("createTFoot", 0, |vm, a| new_part(vm, a, "tfoot")),
    method("createTBody", 0, |vm, a| new_part(vm, a, "tbody")),
    method("createCaption", 0, |vm, a| new_part(vm, a, "caption")),
    text!("width"),
    text!("border"),
    text!("align"),
];

fn table_part(vm: &mut Vm, a: &Args, name: &str) -> Res<Value> {
    let id = this_element(vm, a)?;
    let doc = doc(vm);
    let found = doc.children(id).find(|id| is_named(doc, *id, name));
    Ok(wrap_some(vm, found))
}

fn new_part(vm: &mut Vm, a: &Args, name: &str) -> Res<Value> {
    let old = table_part(vm, a, name)?;
    if !old.is_null() && name != "tbody" {
        return Ok(old);
    }
    let id = this_element(vm, a)?;
    let new = dom::new_element(vm, name, Namespace::Html)?;
    let v = wrap(vm, new);
    let before = doc(vm).first_child(id);
    let before = before.filter(|_| matches!(name, "thead" | "caption"));
    dom::insert(vm, id, new, before)?;
    Ok(v)
}

pub(crate) const SECTION: &[Member] = &[
    getter("rows", |vm, a| own_rows(vm, a, What::Own(&["tr"]))),
    method("insertRow", 0, |vm, a| {
        insert_part(vm, a, "tr", &What::Own(&["tr"]))
    }),
    method("deleteRow", 1, |vm, a| {
        delete_part(vm, a, &What::Own(&["tr"]))
    }),
];

/// The place of an element between others of its kind.
fn index_in(vm: &mut Vm, a: &Args, names: &[&str]) -> Res<Value> {
    let id = this_element(vm, a)?;
    let doc = doc(vm);
    let Some(parent) = doc.parent(id) else {
        return Ok(Value::int(-1));
    };
    let mut all = (doc.children(parent)).filter(|id| names.iter().any(|n| is_named(doc, *id, n)));
    Ok(Value::int(
        all.position(|own| own == id).map_or(-1, |at| at as i32),
    ))
}

pub(crate) const ROW: &[Member] = &[
    getter("cells", |vm, a| own_rows(vm, a, What::Own(&["td", "th"]))),
    getter("sectionRowIndex", |vm, a| index_in(vm, a, &["tr"])),
    getter("rowIndex", |vm, a| {
        let id = this_element(vm, a)?;
        let doc = doc(vm);
        let mut around = std::iter::successors(doc.parent(id), |id| doc.parent(*id));
        let table = around.find(|id| is_named(doc, *id, "table"));
        let Some(table) = table else {
            return Ok(Value::int(-1));
        };
        let mut rows = lists::find(world(vm), table, &What::Rows).into_iter();
        Ok(Value::int(
            rows.position(|own| own == id).map_or(-1, |at| at as i32),
        ))
    }),
    method("insertCell", 0, |vm, a| {
        insert_part(vm, a, "td", &What::Own(&["td", "th"]))
    }),
    method("deleteCell", 1, |vm, a| {
        delete_part(vm, a, &What::Own(&["td", "th"]))
    }),
];

pub(crate) const CELL: &[Member] = &[
    number!("colSpan", "colspan|1"),
    number!("rowSpan", "rowspan|1"),
    text!("headers"),
    text!("scope"),
    text!("abbr"),
    getter("cellIndex", |vm, a| index_in(vm, a, &["td", "th"])),
];

// Others

pub(crate) const TEMPLATE: &[Member] = &[getter("content", |vm, a| {
    let id = this_element(vm, a)?;
    let contents = doc(vm).template_contents(id);
    Ok(wrap_some(vm, contents))
})];

pub(crate) const DETAILS: &[Member] = &[flag!("open"), text!("name")];

fn show_dialog(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = this_element(vm, a)?;
    set_attr(vm, id, "open", Some(""));
    Ok(Value::UNDEFINED)
}

pub(crate) const DIALOG: &[Member] = &[
    flag!("open"),
    text!("returnValue", "data-fang-return"),
    method("show", 0, show_dialog),
    method("showModal", 0, show_dialog),
    method("close", 0, |vm, a| {
        let id = this_element(vm, a)?;
        if attr(vm, id, "open").is_some() {
            set_attr(vm, id, "open", None);
            crate::events::fire_plain(vm, crate::world::Target::Node(id), "close")?;
        }
        Ok(Value::UNDEFINED)
    }),
];

pub(crate) const LIST_ITEM: &[Member] = &[number!("value"), text!("type")];
pub(crate) const LIST: &[Member] = &[
    number!("start", "start|1"),
    flag!("reversed"),
    text!("type"),
];
pub(crate) const TIME: &[Member] = &[text!("dateTime", "datetime")];
pub(crate) const DATA: &[Member] = &[text!("value")];
pub(crate) const QUOTE: &[Member] = &[url!("cite")];
pub(crate) const OBJECT: &[Member] = &[url!("data"), text!("type"), text!("name")];
pub(crate) const EMBED: &[Member] = &[url!("src"), text!("type")];
pub(crate) const FONT: &[Member] = &[text!("color"), text!("face"), text!("size")];
pub(crate) const MAP: &[Member] = &[text!("name")];
pub(crate) const HEADING: &[Member] = &[text!("align")];

pub(crate) const SVG: &[Member] = &[
    getter("ownerSVGElement", |vm, a| {
        let id = this_element(vm, a)?;
        let doc = doc(vm);
        let mut around = std::iter::successors(doc.parent(id), |id| doc.parent(*id));
        let is_svg = |id: &NodeId| {
            let element = doc.element(*id);
            element.is_some_and(|e| &*e.name == "svg" && e.namespace == Namespace::Svg)
        };
        let found = around.find(is_svg);
        Ok(wrap_some(vm, found))
    }),
    getter("dataset", dataset),
    getter("style", |vm, a| {
        let id = this_element(vm, a)?;
        style::inline(vm, id)
    }),
    method("focus", 0, nothing),
    method("blur", 0, nothing),
    accessor_of("tabIndex", tab_index, set_number, "tabindex"),
    method("getBBox", 0, |vm, a| {
        let id = this_element(vm, a)?;
        let area = crate::element::around(&page(vm).areas(id));
        let area = crate::Rect {
            x: 0.0,
            y: 0.0,
            ..area
        };
        Ok(crate::element::rect(vm, area))
    }),
    Member::All(HANDLERS),
];
