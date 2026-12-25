//! The window, its location, and what a page may know about the browser.

use crate::bits::{decode, encode, random_uuid, random_values, set_url_part, url_part};
use crate::events::report;
use crate::table::Class;
use crate::world::{
    PLAIN, Thing, add_thing, fail, page, root, text_arg, this_element, world, wrap,
};
use crate::{act, bits, custom, element, html, storage, style, timers};
use fang_js::{Args, Member, Res, Value, Vm, accessor, getter, method};
use url::Url;

/// An object that exists once.
pub(crate) fn single(vm: &mut Vm, class: Class) -> Res<Value> {
    if let Some(v) = world(vm).singles.get(&class) {
        return Ok(*v);
    }
    let proto = vm.class_proto(class as u16);
    let v = add_thing(vm, &PLAIN, proto, Thing::Target)?;
    world(vm).singles.insert(class, v);
    Ok(v)
}

// `location`

pub(crate) fn get_location(vm: &mut Vm, _: &Args) -> Res<Value> {
    single(vm, Class::Location)
}

pub(crate) fn set_location(vm: &mut Vm, a: &Args) -> Res<Value> {
    go(vm, a, false)
}

fn go(vm: &mut Vm, a: &Args, replace: bool) -> Res<Value> {
    let text = text_arg(vm, a, 0)?;
    let Ok(url) = page(vm).base().join(text.trim()) else {
        return fail(vm, "SyntaxError", "The address is not valid");
    };
    go_to(vm, url, replace)
}

fn go_to(vm: &mut Vm, url: Url, replace: bool) -> Res<Value> {
    if url.scheme() == "javascript" {
        if let Some(text) = act::script_in(url.as_str()) {
            let name = page(vm).url().to_string();
            let result = vm.run_text(&name, &text);
            timers::finish(vm, result)?;
        }
    } else {
        page(vm).navigate(url, replace, false);
    }
    Ok(Value::UNDEFINED)
}

fn location_part(vm: &mut Vm, a: &Args) -> Res<Value> {
    let name = vm.native_name(a);
    let text = url_part(page(vm).url(), name);
    Ok(vm.string(&text))
}

fn set_location_part(vm: &mut Vm, a: &Args) -> Res<Value> {
    let name = vm.native_name(a);
    let text = text_arg(vm, a, 0)?;
    if name == "href" {
        return go(vm, a, false);
    }
    let old = page(vm).url().clone();
    let mut url = old.clone();
    set_url_part(&mut url, name, &text);
    if url == old {
        return Ok(Value::UNDEFINED);
    }
    go_to(vm, url, false)
}

pub(crate) const LOCATION: &[Member] = &[
    accessor("href", location_part, set_location_part),
    accessor("protocol", location_part, set_location_part),
    accessor("host", location_part, set_location_part),
    accessor("hostname", location_part, set_location_part),
    accessor("port", location_part, set_location_part),
    accessor("pathname", location_part, set_location_part),
    accessor("search", location_part, set_location_part),
    accessor("hash", location_part, set_location_part),
    getter("origin", location_part),
    method("assign", 1, set_location),
    method("replace", 1, |vm, a| go(vm, a, true)),
    method("reload", 0, |vm, _| {
        let url = page(vm).url().clone();
        go_to(vm, url, true)
    }),
    method("toString", 0, |vm, _| {
        let text = page(vm).url().to_string();
        Ok(vm.string(&text))
    }),
];

// `navigator` and `screen`

fn constant(vm: &mut Vm, a: &Args) -> Res<Value> {
    let text = match vm.native_name(a) {
        "appCodeName" => "Mozilla",
        "appName" => "Netscape",
        "platform" => "Win32",
        "product" => "Gecko",
        "productSub" => "20030107",
        _ => "",
    };
    Ok(vm.string(text))
}

/// Says the same on every computer, so that it does not help to recognize one.
pub(crate) const NAVIGATOR: &[Member] = &[
    getter("userAgent", |vm, _| {
        let (agent, _) = page(vm).agent();
        Ok(vm.string(&agent))
    }),
    getter("appVersion", |vm, _| {
        let (agent, _) = page(vm).agent();
        Ok(vm.string(agent.strip_prefix("Mozilla/").unwrap_or(&agent)))
    }),
    getter("language", |vm, _| {
        let (_, language) = page(vm).agent();
        Ok(vm.string(&language))
    }),
    getter("languages", |vm, _| {
        let (_, language) = page(vm).agent();
        let language = vm.string(&language);
        Ok(Value::obj(vm.array(vec![language])))
    }),
    getter("appCodeName", constant),
    getter("appName", constant),
    getter("platform", constant),
    getter("product", constant),
    getter("productSub", constant),
    getter("vendor", constant),
    getter("vendorSub", constant),
    getter("cookieEnabled", |_, _| Ok(Value::TRUE)),
    getter("onLine", |_, _| Ok(Value::TRUE)),
    getter("webdriver", |_, _| Ok(Value::FALSE)),
    getter("pdfViewerEnabled", |_, _| Ok(Value::FALSE)),
    getter("hardwareConcurrency", |_, _| Ok(Value::int(4))),
    getter("maxTouchPoints", |_, _| Ok(Value::int(0))),
    getter("doNotTrack", |_, _| Ok(Value::NULL)),
    getter("plugins", |vm, _| Ok(Value::obj(vm.array(Vec::new())))),
    getter("mimeTypes", |vm, _| Ok(Value::obj(vm.array(Vec::new())))),
    method("javaEnabled", 0, |_, _| Ok(Value::FALSE)),
    method("sendBeacon", 1, |vm, a| {
        let args = vm.args(a).to_vec();
        bits::call(vm, bits::File::Net, "sendBeacon", &args)
    }),
];

/// The size of the window, because the real one of the screen is nobody's business.
fn screen(vm: &mut Vm, a: &Args) -> Res<Value> {
    let look = page(vm).look();
    let is_width = vm.native_name(a).to_ascii_lowercase().ends_with("width");
    let size = if is_width { look.width } else { look.height };
    Ok(Value::int(size as i32))
}

pub(crate) const SCREEN: &[Member] = &[
    getter("width", screen),
    getter("height", screen),
    getter("availWidth", screen),
    getter("availHeight", screen),
    getter("colorDepth", |_, _| Ok(Value::int(24))),
    getter("pixelDepth", |_, _| Ok(Value::int(24))),
];

// The console

/// The arguments as a person would like to read them.
fn log(vm: &mut Vm, a: &Args) -> Res<Value> {
    let mut parts = Vec::new();
    for n in 0..a.len.min(50) {
        let v = vm.arg(a, n);
        let text = match v.is_obj() && !vm.is_callable(v) {
            // An error says more than its text.
            true => match vm.error_info(v) {
                fang_js::ScriptError::Thrown { name, .. } if name.is_empty() => vm.to_text(v),
                info => Ok(info.to_string()),
            },
            false => vm.to_text(v),
        };
        match text {
            Ok(text) => parts.push(text),
            Err(fang_js::Abrupt::Throw) => {
                vm.take_exception();
                parts.push("[object]".into());
            }
            Err(stop) => return Err(stop),
        }
    }
    let name = vm.native_name(a);
    let text = parts.join(" ");
    let end = text.floor_char_boundary(10_000);
    page(vm).log(&format!("{name}: {}", &text[..end]));
    Ok(Value::UNDEFINED)
}

fn nothing(_: &mut Vm, _: &Args) -> Res<Value> {
    Ok(Value::UNDEFINED)
}

pub(crate) const CONSOLE: &[Member] = &[
    method("log", 0, log),
    method("info", 0, log),
    method("warn", 0, log),
    method("error", 0, log),
    method("debug", 0, log),
    method("trace", 0, log),
    method("dir", 0, log),
    method("table", 0, log),
    method("group", 0, log),
    method("groupCollapsed", 0, log),
    method("groupEnd", 0, nothing),
    method("time", 0, nothing),
    method("timeEnd", 0, nothing),
    method("timeLog", 0, nothing),
    method("count", 0, nothing),
    method("countReset", 0, nothing),
    method("clear", 0, nothing),
    method("assert", 0, |vm, a| {
        let v = vm.arg(a, 0);
        if vm.to_bool(v) {
            Ok(Value::UNDEFINED)
        } else {
            log(vm, a)
        }
    }),
];

pub(crate) const CRYPTO: &[Member] = &[
    method("getRandomValues", 1, random_values),
    method("randomUUID", 0, random_uuid),
];

pub(crate) const REGISTRY: &[Member] = &[
    method("define", 2, custom::define),
    method("get", 1, custom::get),
    method("whenDefined", 1, custom::when_defined),
    method("upgrade", 1, custom::upgrade),
];

// The window

fn this_window(vm: &mut Vm, _: &Args) -> Res<Value> {
    Ok(Value::obj(vm.global))
}

fn size(vm: &mut Vm, a: &Args) -> Res<Value> {
    let look = page(vm).look();
    Ok(match vm.native_name(a) {
        "innerWidth" | "outerWidth" => Value::int(look.width as i32),
        "innerHeight" | "outerHeight" => Value::int(look.height as i32),
        "devicePixelRatio" => Value::num(look.scale.into()),
        "scrollY" | "pageYOffset" => Value::num(look.scroll.into()),
        _ => Value::int(0),
    })
}

fn scroll(vm: &mut Vm, a: &Args) -> Res<Value> {
    if let Some(y) = element::wanted_scroll(vm, a)? {
        let by = vm.native_name(a) == "scrollBy";
        let page = page(vm);
        let from = if by { page.look().scroll } else { 0.0 };
        page.scroll_to(from + y);
    }
    Ok(Value::UNDEFINED)
}

/// `alert` and similar. Dialogs would let a page hold the person up, so they only go to the
/// console for now.
fn dialog(vm: &mut Vm, a: &Args) -> Res<Value> {
    log(vm, a)?;
    Ok(match vm.native_name(a) {
        "confirm" => Value::FALSE,
        "prompt" => Value::NULL,
        _ => Value::UNDEFINED,
    })
}

fn open(vm: &mut Vm, a: &Args) -> Res<Value> {
    if a.len == 0 {
        return Ok(Value::NULL);
    }
    let text = text_arg(vm, a, 0)?;
    let Ok(url) = page(vm).base().join(text.trim()) else {
        return fail(vm, "SyntaxError", "The address is not valid");
    };
    let v = vm.arg(a, 1);
    let name = if v.is_undefined() {
        String::new()
    } else {
        vm.to_text(v)?
    };
    let own = matches!(name.as_str(), "_self" | "_top" | "_parent");
    // Only a click may open a tab.
    if own || world(vm).by_person {
        page(vm).navigate(url, false, !own);
    } else {
        page(vm).log("window.open was ignored, because nobody clicked");
    }
    Ok(Value::NULL)
}

pub(crate) const WINDOW: &[Member] = &[
    getter("window", this_window),
    accessor("self", this_window, replace),
    accessor("parent", this_window, replace),
    accessor("top", this_window, nothing),
    accessor("frames", this_window, replace),
    accessor("length", |_, _| Ok(Value::int(0)), replace),
    accessor("name", |vm, _| Ok(vm.string("")), replace),
    accessor("opener", |_, _| Ok(Value::NULL), replace),
    getter("closed", |_, _| Ok(Value::FALSE)),
    getter("frameElement", |_, _| Ok(Value::NULL)),
    getter("document", |vm, _| {
        let id = root(vm);
        Ok(wrap(vm, id))
    }),
    accessor("location", get_location, set_location),
    getter("navigator", |vm, _| single(vm, Class::Navigator)),
    getter("clientInformation", |vm, _| single(vm, Class::Navigator)),
    getter("history", |vm, _| single(vm, Class::History)),
    getter("localStorage", storage::get),
    getter("sessionStorage", storage::get),
    accessor("screen", |vm, _| single(vm, Class::Screen), replace),
    accessor("console", |vm, _| single(vm, Class::Console), replace),
    getter("crypto", |vm, _| single(vm, Class::Crypto)),
    getter("customElements", |vm, _| {
        single(vm, Class::CustomElementRegistry)
    }),
    accessor("event", |vm, _| Ok(world(vm).event), replace),
    accessor(
        "origin",
        |vm, _| {
            let text = url_part(page(vm).url(), "origin");
            Ok(vm.string(&text))
        },
        replace,
    ),
    getter("isSecureContext", |vm, _| {
        let secure = page(vm).url().scheme() == "https";
        Ok(Value::bool(secure))
    }),
    accessor("innerWidth", size, replace),
    accessor("innerHeight", size, replace),
    accessor("outerWidth", size, replace),
    accessor("outerHeight", size, replace),
    accessor("devicePixelRatio", size, replace),
    accessor("scrollX", size, replace),
    accessor("scrollY", size, replace),
    accessor("pageXOffset", size, replace),
    accessor("pageYOffset", size, replace),
    accessor("screenX", size, replace),
    accessor("screenY", size, replace),
    accessor("screenLeft", size, replace),
    accessor("screenTop", size, replace),
    method("scroll", 0, scroll),
    method("scrollTo", 0, scroll),
    method("scrollBy", 0, scroll),
    method("setTimeout", 1, timers::set),
    method("setInterval", 1, timers::set),
    method("clearTimeout", 0, timers::clear),
    method("clearInterval", 0, timers::clear),
    method("requestAnimationFrame", 1, timers::request_frame),
    method("cancelAnimationFrame", 1, timers::cancel_frame),
    method("queueMicrotask", 1, |vm, a| {
        let f = vm.arg(a, 0);
        if !vm.is_callable(f) {
            return vm.type_error("parameter 1 is not a function");
        }
        let run = vm.closure("", 0, run_microtask, vec![f]);
        vm.queue_job(Value::obj(run), Vec::new());
        Ok(Value::UNDEFINED)
    }),
    method("getComputedStyle", 1, |vm, a| {
        let v = vm.arg(a, 0);
        let mut inner = *a;
        inner.this = v;
        let id = this_element(vm, &inner)?;
        style::computed(vm, id)
    }),
    method("atob", 1, decode),
    method("btoa", 1, encode),
    method("alert", 0, dialog),
    method("confirm", 0, dialog),
    method("prompt", 0, dialog),
    method("print", 0, nothing),
    method("focus", 0, nothing),
    method("blur", 0, nothing),
    method("stop", 0, nothing),
    method("close", 0, nothing),
    method("open", 0, open),
    method("reportError", 1, |vm, a| {
        let error = vm.arg(a, 0);
        report(vm, error)?;
        Ok(Value::UNDEFINED)
    }),
    Member::All(html::HANDLERS),
    Member::All(html::WINDOW_HANDLERS),
];

fn run_microtask(vm: &mut Vm, a: &Args) -> Res<Value> {
    let f = vm.captured(a, 0);
    vm.call(f, Value::UNDEFINED, &[])
}

/// Scripts may write over these names of the window.
fn replace(vm: &mut Vm, a: &Args) -> Res<Value> {
    let (global, name, v) = (vm.global, vm.native_name(a), vm.arg(a, 0));
    vm.define_hidden(global, name, v)?;
    Ok(Value::UNDEFINED)
}
