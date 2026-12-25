//! Classes that are written in JavaScript, the native functions they need, and small helpers.
//!
//! A file is only read when a script first uses one of its names.

use crate::dom::{self, is_named};
use crate::host::random;
use crate::world::{doc, node_arg, node_of, page, text_arg, touch, world};
use crate::{Touch, act, document, net, timers};
use fang_dom::NodeId;
use fang_forms::Kind;
use fang_js::{Args, NativeFn, ObjId, Res, Value, Vm};
use url::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum File {
    Misc,
    Url,
    Ranges,
    Sheets,
    Watch,
    Blob,
    Stream,
    Net,
    Pack,
}

/// The files, and what they add to the window.
#[rustfmt::skip]
const FILES: &[(File, &str, &str, &[&str])] = &[
    (File::Misc, "fang:misc", include_str!("js/misc.js"), &[
        "DOMException", "AbortController", "AbortSignal", "MessageChannel", "MessagePort",
        "TextEncoder", "TextDecoder", "structuredClone", "matchMedia", "MediaQueryList",
        "performance", "CSS", "requestIdleCallback", "cancelIdleCallback", "postMessage",
    ]),
    (File::Url, "fang:url", include_str!("js/url.js"), &["URL", "URLSearchParams", "FormData"]),
    (File::Ranges, "fang:ranges", include_str!("js/ranges.js"), &[
        "Range", "Selection", "TreeWalker", "NodeIterator", "NodeFilter", "getSelection",
        "DOMParser", "XMLSerializer",
    ]),
    (File::Sheets, "fang:sheets", include_str!("js/sheets.js"), &[
        "CSSStyleSheet", "CSSRule", "CSSStyleRule",
    ]),
    (File::Watch, "fang:watch", include_str!("js/watch.js"), &[
        "IntersectionObserver", "IntersectionObserverEntry", "ResizeObserver",
        "ResizeObserverEntry",
    ]),
    (File::Blob, "fang:blob", include_str!("js/blob.js"), &[
        "Blob", "File", "FileList", "FileReader",
    ]),
    (File::Stream, "fang:stream", include_str!("js/stream.js"), &[
        "ReadableStream", "WritableStream", "TransformStream", "TextDecoderStream",
        "TextEncoderStream",
    ]),
    (File::Net, "fang:net", include_str!("js/net.js"), &[
        "Headers", "Request", "Response", "fetch", "XMLHttpRequest", "XMLHttpRequestEventTarget",
        "XMLHttpRequestUpload", "EventSource",
    ]),
    (File::Pack, "fang:pack", include_str!("js/pack.js"), &[]),
];

/// Functions for these files only.
const NATIVES: &[(&str, NativeFn)] = &[
    // What another file gives out.
    ("use", |vm, a| {
        let name = text_arg(vm, a, 0)?;
        match FILES.iter().position(|(_, own, ..)| *own == name) {
            Some(n) => read(vm, n).map(Value::obj),
            None => vm.type_error("there is no such file"),
        }
    }),
    ("url", |vm, a| {
        let (text, base) = (text_arg(vm, a, 0)?, vm.arg(a, 1));
        let url = if base.is_undefined() {
            Url::parse(&text)
        } else {
            let base = vm.to_text(base)?;
            Url::parse(&base).and_then(|base| base.join(&text))
        };
        Ok(url.map_or(Value::NULL, |url| vm.string(url.as_str())))
    }),
    ("urlPart", |vm, a| {
        let (url, name) = (text_arg(vm, a, 0)?, text_arg(vm, a, 1)?);
        let part = Url::parse(&url).map_or(String::new(), |url| url_part(&url, &name));
        Ok(vm.string(&part))
    }),
    ("setUrlPart", |vm, a| {
        let (url, name) = (text_arg(vm, a, 0)?, text_arg(vm, a, 1)?);
        let text = text_arg(vm, a, 2)?;
        let Ok(mut new) = Url::parse(&url) else {
            return Ok(vm.string(&url));
        };
        set_url_part(&mut new, &name, &text);
        Ok(vm.string(new.as_str()))
    }),
    ("entries", form_entries),
    ("parse", |vm, a| {
        let text = text_arg(vm, a, 0)?;
        document::parse(vm, &text)
    }),
    ("serialize", |vm, a| {
        let id = node_arg(vm, a, 0)?;
        let text = dom::serialize(doc(vm), id, false);
        Ok(vm.string(&text))
    }),
    ("fragment", |vm, a| {
        let id = node_arg(vm, a, 0)?;
        let text = text_arg(vm, a, 1)?;
        let new = dom::parse(vm, id, &text)?;
        Ok(crate::world::wrap(vm, new))
    }),
    ("compare", |vm, a| {
        let (one, other) = (node_arg(vm, a, 0)?, node_arg(vm, a, 1)?);
        Ok(Value::int(crate::node::compare(doc(vm), one, other)))
    }),
    ("media", |vm, a| {
        let query = text_arg(vm, a, 0)?;
        let look = page(vm).look();
        let viewport = fang_css::Viewport {
            width: look.width,
            height: look.height,
        };
        Ok(Value::bool(fang_css::media_matches(&query, viewport)))
    }),
    ("knows", |vm, a| {
        let name = text_arg(vm, a, 0)?;
        Ok(Value::bool(
            name.starts_with("--") || fang_css::knows(&name),
        ))
    }),
    ("selects", |vm, a| {
        let text = text_arg(vm, a, 0)?;
        Ok(Value::bool(fang_css::Selectors::parse(&text).is_some()))
    }),
    ("now", |vm, _| Ok(Value::num(crate::world::now(vm)))),
    ("soon", timers::soon),
    ("hook", |vm, a| {
        let f = vm.arg(a, 0);
        world(vm).frame_hook = Some(f).filter(|f| vm.is_callable(*f));
        Ok(Value::UNDEFINED)
    }),
    ("askFrame", |vm, _| {
        world(vm).frame_asked = true;
        Ok(Value::UNDEFINED)
    }),
    ("rules", rules),
    ("setRules", set_rules),
    ("isOther", |vm, a| {
        // Style sheets of other sites keep their rules to themselves.
        let id = node_arg(vm, a, 0)?;
        let href = doc(vm)
            .element(id)
            .and_then(|e| e.attr("href"))
            .map(str::to_owned);
        let page = page(vm);
        let url = href.and_then(|href| page.base().join(&href).ok());
        Ok(Value::bool(
            url.is_some_and(|url| url.origin() != page.url().origin()),
        ))
    }),
];

/// Gives the window everything from the files.
pub(crate) fn install(vm: &mut Vm) -> Res<()> {
    let global = vm.global;
    for (n, (.., names)) in FILES.iter().enumerate() {
        for name in *names {
            let data = vec![Value::int(n as i32), vm.string(name)];
            let get = vm.closure(name, 0, look_up, data.clone());
            let set = vm.closure(name, 1, write_over, data);
            vm.define_accessor(global, name, Value::obj(get), Value::obj(set))?;
        }
    }
    Ok(())
}

fn look_up(vm: &mut Vm, a: &Args) -> Res<Value> {
    let (n, name) = (vm.captured(a, 0), vm.captured(a, 1));
    let n = n.as_num().unwrap_or(0.0) as usize;
    let file = read(vm, n)?;
    let name = vm.to_text(name)?;
    let v = vm.get_name(file, &name)?;
    let global = vm.global;
    vm.define_hidden(global, &name, v)?;
    Ok(v)
}

fn write_over(vm: &mut Vm, a: &Args) -> Res<Value> {
    let name = vm.captured(a, 1);
    let name = vm.to_text(name)?;
    let (global, v) = (vm.global, vm.arg(a, 0));
    vm.define_hidden(global, &name, v)?;
    Ok(Value::UNDEFINED)
}

/// What a file gives out.
fn read(vm: &mut Vm, n: usize) -> Res<ObjId> {
    let (file, name, text, _) = &FILES[n];
    if let Some(found) = world(vm).files.get(file).and_then(|v| v.as_obj()) {
        return Ok(found);
    }
    let natives = vm.object();
    for (name, f) in NATIVES.iter().chain(net::NATIVES) {
        let f = vm.closure(name, 0, *f, Vec::new());
        vm.put_name(natives, name, Value::obj(f))?;
    }
    let make = vm.run_text(name, text)?;
    let made = vm.call(make, Value::UNDEFINED, &[Value::obj(natives)])?;
    world(vm).files.insert(*file, made);
    match made.as_obj() {
        Some(made) => Ok(made),
        None => vm.type_error("the file gives nothing out"),
    }
}

/// Calls a function of a file.
pub(crate) fn call(vm: &mut Vm, file: File, name: &str, args: &[Value]) -> Res<Value> {
    let f = value(vm, file, name)?;
    vm.call(f, Value::UNDEFINED, args)
}

/// Something that a file gives out, whatever the page has put in its place.
pub(crate) fn value(vm: &mut Vm, file: File, name: &str) -> Res<Value> {
    let n = FILES.iter().position(|(own, ..)| *own == file);
    let file = read(vm, n.unwrap_or(0))?;
    vm.get_name(file, name)
}

/// `sheet` of `<style>` and `<link>`.
pub(crate) fn sheet(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = crate::world::this_element(vm, a)?;
    if !dom::is_connected(doc(vm), id) {
        return Ok(Value::NULL);
    }
    call(vm, File::Sheets, "sheet", &[a.this])
}

/// The names and values that a form would send, one after the other.
fn form_entries(vm: &mut Vm, a: &Args) -> Res<Value> {
    let form = node_arg(vm, a, 0)?;
    let v = vm.arg(a, 1);
    let button = node_of(vm, v);
    let page = page(vm);
    let (doc, controls) = (page.doc(), page.controls());
    let mut found: Vec<(String, String)> = Vec::new();
    // The place in the list, and the field with the files.
    let mut files = Vec::new();
    for id in fang_forms::members(doc, form) {
        let Some(element) = doc.element(id) else {
            continue;
        };
        let name = element.attr("name").unwrap_or("").to_owned();
        let Some(kind) = act::kind(doc, id) else {
            continue;
        };
        if name.is_empty() || fang_forms::is_disabled(doc, id) {
            continue;
        }
        let written = |normal: &str| element.attr("value").unwrap_or(normal).to_owned();
        match kind {
            Kind::Check | Kind::Radio => {
                if controls.is_checked(doc, id) {
                    found.push((name, written("on")));
                }
            }
            Kind::Select => {
                for option in controls.chosen(doc, id) {
                    if !fang_forms::is_disabled(doc, option) {
                        found.push((name.clone(), crate::html::option_value(doc, option)));
                    }
                }
            }
            Kind::File => {
                files.push((2 * found.len() + 1, id));
                found.push((name, String::new()));
            }
            kind if kind.is_button() => {
                if button == Some(id) {
                    found.push((name, written("")));
                }
            }
            kind if kind.is_text() => found.push((name, controls.value(doc, id).into_owned())),
            _ => found.push((name, written(""))),
        }
    }
    let texts = found.into_iter().flat_map(|(name, value)| [name, value]);
    let mut texts: Vec<_> = texts.map(|text| vm.string(&text)).collect();
    for (at, id) in files {
        texts[at] = chosen_files(vm, id)?;
    }
    Ok(Value::obj(vm.array(texts)))
}

/// The files of a field as a `FileList`.
pub(crate) fn chosen_files(vm: &mut Vm, id: NodeId) -> Res<Value> {
    let files = page(vm).controls().files(id).to_vec();
    let mut flat = Vec::new();
    for file in files {
        flat.push(Value::num(file.number.into()));
        flat.push(vm.string(&file.name));
        flat.push(Value::num(file.size as f64));
    }
    let flat = Value::obj(vm.array(flat));
    call(vm, File::Blob, "chosen", &[flat])
}

/// The rules of a `<style>` element as texts.
fn rules(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id = node_arg(vm, a, 0)?;
    let known = page(vm).rules().get(&id).cloned();
    let rules = known.unwrap_or_else(|| match is_named(doc(vm), id, "style") {
        true => split_rules(&doc(vm).text(id)),
        false => Vec::new(),
    });
    vm.tick(rules.len())?;
    let texts = rules.iter().map(|rule| vm.string(rule)).collect();
    Ok(Value::obj(vm.array(texts)))
}

fn set_rules(vm: &mut Vm, a: &Args) -> Res<Value> {
    let id: NodeId = node_arg(vm, a, 0)?;
    let mut rules = Vec::new();
    if let Some(list) = vm.arg(a, 1).as_obj() {
        let length = vm.get_name(list, "length")?;
        for n in 0..vm.to_uint32(length)?.min(1 << 18) {
            let rule = vm.get(list, fang_js::Key::Index(n))?;
            rules.push(vm.to_text(rule)?);
        }
    }
    vm.charge(rules.iter().map(String::len).sum());
    page(vm).rules().insert(id, rules);
    touch(vm, Touch::State(id));
    Ok(Value::UNDEFINED)
}

/// Cuts a style sheet between its outermost rules.
pub(crate) fn split_rules(css: &str) -> Vec<String> {
    let mut rules = Vec::new();
    let (mut start, mut depth) = (0, 0_u32);
    let mut quote = None;
    let bytes = css.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        match (quote, byte) {
            (_, b'\\') => at += 1,
            (Some(own), _) if own == byte => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(byte),
            (None, b'/') if bytes.get(at + 1) == Some(&b'*') => {
                let end = css[at..].find("*/").map_or(bytes.len(), |end| at + end + 2);
                if depth == 0 && css[start..at].trim().is_empty() {
                    start = end;
                }
                at = end;
                continue;
            }
            (None, b'{') => depth += 1,
            (None, b'}' | b';') => {
                depth = depth.saturating_sub(u32::from(byte == b'}'));
                if depth == 0 {
                    rules.push(css[start..=at].trim().to_owned());
                    start = at + 1;
                }
            }
            _ => {}
        }
        at += 1;
    }
    rules.retain(|rule| !matches!(rule.as_str(), "" | ";" | "}"));
    rules
}

/// Part of an address, as `location` and links have it.
pub(crate) fn url_part(url: &Url, name: &str) -> String {
    let with = |mark: &str, text: Option<&str>| match text {
        Some(text) if !text.is_empty() => format!("{mark}{text}"),
        _ => String::new(),
    };
    match name {
        "href" => url.to_string(),
        "origin" => url.origin().ascii_serialization(),
        "protocol" => format!("{}:", url.scheme()),
        "hostname" => url.host_str().unwrap_or("").to_owned(),
        "port" => url.port().map_or(String::new(), |port| port.to_string()),
        "host" => {
            let port = url.port().map_or(String::new(), |port| format!(":{port}"));
            format!("{}{port}", url.host_str().unwrap_or(""))
        }
        "pathname" => url.path().to_owned(),
        "search" => with("?", url.query()),
        "hash" => with("#", url.fragment()),
        "username" => url.username().to_owned(),
        "password" => url.password().unwrap_or("").to_owned(),
        _ => String::new(),
    }
}

/// Wrong values change nothing, as in all browsers.
pub(crate) fn set_url_part(url: &mut Url, name: &str, text: &str) {
    let rest = |mark: char| Some(text.strip_prefix(mark).unwrap_or(text)).filter(|t| !t.is_empty());
    match name {
        "protocol" => {
            let _ = url.set_scheme(text.split(':').next().unwrap_or(""));
        }
        "hostname" => {
            let _ = url.set_host(Some(text));
        }
        "host" => {
            let (host, port) = match text.rsplit_once(':') {
                Some((host, port)) if !port.contains(']') => (host, Some(port)),
                _ => (text, None),
            };
            if url.set_host(Some(host)).is_ok()
                && let Some(port) = port
            {
                let _ = url.set_port(port.parse().ok());
            }
        }
        "port" => {
            let _ = url.set_port(text.parse().ok());
        }
        "pathname" => url.set_path(text),
        "search" => url.set_query(rest('?')),
        "hash" => url.set_fragment(rest('#')),
        "username" => {
            let _ = url.set_username(text);
        }
        "password" => {
            let _ = url.set_password(Some(text).filter(|text| !text.is_empty()));
        }
        _ => {}
    }
}

/// Text with signs such as `%20` put back.
/// Resolves signs such as `%20`. What is no UTF-8 is replaced.
pub fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let code = bytes.get(at + 1..at + 3).filter(|_| bytes[at] == b'%');
        let code = code.and_then(|code| std::str::from_utf8(code).ok());
        match code.and_then(|code| u8::from_str_radix(code, 16).ok()) {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Names and addresses from the text of `<script type=importmap>`.
pub(crate) fn import_map(vm: &mut Vm, text: &str) -> Res<Vec<(String, String)>> {
    let read = vm.run_text(
        "fang:map",
        "(text => Object.entries(JSON.parse(text).imports || {}).flat().map(String))",
    )?;
    let text = vm.string(text);
    let list = vm.call(read, Value::UNDEFINED, &[text])?;
    let mut found = Vec::new();
    if let Some(list) = list.as_obj() {
        let length = vm.get_name(list, "length")?;
        for n in 0..vm.to_uint32(length)?.min(20_000) / 2 {
            let name = vm.get(list, fang_js::Key::Index(2 * n))?;
            let to = vm.get(list, fang_js::Key::Index(2 * n + 1))?;
            found.push((vm.to_text(name)?, vm.to_text(to)?));
        }
    }
    Ok(found)
}

const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// `btoa`
pub(crate) fn encode(vm: &mut Vm, a: &Args) -> Res<Value> {
    let text = text_arg(vm, a, 0)?;
    if text.chars().any(|c| c as u32 > 255) {
        return crate::world::fail(vm, "InvalidCharacterError", "The text is not only bytes");
    }
    let bytes: Vec<u8> = text.chars().map(|c| c as u32 as u8).collect();
    let mut out = String::with_capacity(bytes.len() * 4 / 3 + 4);
    for part in bytes.chunks(3) {
        let all = part.iter().fold(0, |all, byte| all << 8 | u32::from(*byte));
        let all = all << (8 * (3 - part.len()));
        for n in 0..4 {
            match n <= part.len() {
                true => out.push(LETTERS[(all >> (18 - 6 * n) & 63) as usize].into()),
                false => out.push('='),
            }
        }
    }
    Ok(vm.string(&out))
}

/// `atob`
pub(crate) fn decode(vm: &mut Vm, a: &Args) -> Res<Value> {
    let mut text = text_arg(vm, a, 0)?;
    text.retain(|c| !c.is_ascii_whitespace());
    let end = match text.len() % 4 {
        0 => text.strip_suffix("==").or(text.strip_suffix('=')),
        _ => None,
    };
    let text = end.unwrap_or(&text);
    let mut out = String::with_capacity(text.len());
    let (mut all, mut bits) = (0_u32, 0);
    let mut wrong = text.len() % 4 == 1;
    for byte in text.bytes() {
        let Some(at) = LETTERS.iter().position(|own| *own == byte) else {
            wrong = true;
            break;
        };
        all = (all << 6 | at as u32) & 0xFFFF;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(char::from((all >> bits) as u8));
        }
    }
    if wrong {
        return crate::world::fail(vm, "InvalidCharacterError", "The text is not base64");
    }
    Ok(vm.string(&out))
}

/// `crypto.getRandomValues`
pub(crate) fn random_values(vm: &mut Vm, a: &Args) -> Res<Value> {
    let v = vm.arg(a, 0);
    let Some(list) = v.as_obj() else {
        return vm.type_error("parameter 1 is not an array of numbers");
    };
    let length = vm.get_name(list, "length")?;
    let size = vm.get_name(list, "BYTES_PER_ELEMENT")?;
    let (length, size) = (vm.to_uint32(length)?, vm.to_uint32(size)?);
    if length.saturating_mul(size) > 65536 {
        return crate::world::fail(vm, "QuotaExceededError", "These are too many bytes");
    }
    let mut bytes = vec![0; length as usize * 4];
    if !random(&mut bytes) {
        return crate::world::fail(vm, "OperationError", "There is no chance now");
    }
    for (n, part) in bytes.chunks(4).enumerate() {
        let number = u32::from_le_bytes([part[0], part[1], part[2], part[3]]);
        vm.put(
            list,
            fang_js::Key::Index(n as u32),
            Value::num(number.into()),
        )?;
    }
    Ok(v)
}

/// `crypto.randomUUID`
pub(crate) fn random_uuid(vm: &mut Vm, _: &Args) -> Res<Value> {
    let mut bytes = [0; 16];
    if !random(&mut bytes) {
        return crate::world::fail(vm, "OperationError", "There is no chance now");
    }
    bytes[6] = bytes[6] & 0x0F | 0x40;
    bytes[8] = bytes[8] & 0x3F | 0x80;
    let mut text = String::new();
    for (n, byte) in bytes.iter().enumerate() {
        if matches!(n, 4 | 6 | 8 | 10) {
            text.push('-');
        }
        text.push_str(&format!("{byte:02x}"));
    }
    Ok(vm.string(&text))
}
