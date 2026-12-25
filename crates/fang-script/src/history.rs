//! `history`: steps that a page adds to the history of its tab without being loaded again.

use crate::bits::{self, File};
use crate::events::{Init, fire};
use crate::table::Class;
use crate::world::{Target, fail, page, world};
use fang_js::{Args, Member, Res, Value, Vm, accessor, getter, method};
use fang_sandbox::message::MAX_STATE;
use url::Url;

/// So many steps a tab remembers.
pub const MAX_STEPS: u32 = 100;

/// What a page knows about the history of its tab.
#[derive(Default)]
pub(crate) struct History {
    pub steps: u32,
    /// What a script keeps with this step, as text, and as an object once somebody asked.
    pub state: Option<String>,
    pub value: Option<Value>,
}

impl History {
    /// The page is at another step. `new`: it was not there before.
    pub fn go(&mut self, state: Option<String>, new: bool) {
        self.state = state;
        self.value = None;
        if new {
            self.steps = (self.steps + 1).min(MAX_STEPS);
        }
    }
}

fn state(vm: &mut Vm) -> Res<Value> {
    if let Some(v) = world(vm).history.value {
        return Ok(v);
    }
    let v = match world(vm).history.state.clone() {
        Some(text) => {
            let text = vm.string(&text);
            bits::call(vm, File::Pack, "unpack", &[text])?
        }
        None => Value::NULL,
    };
    world(vm).history.value = Some(v);
    Ok(v)
}

/// Whether scripts of a page at `from` may show `to` as its address.
fn may_show(from: &Url, to: &Url) -> bool {
    from.origin() == to.origin()
        && matches!(to.scheme(), "http" | "https")
        && (from.username(), from.password()) == (to.username(), to.password())
}

/// `pushState` and `replaceState`
fn change(vm: &mut Vm, a: &Args) -> Res<Value> {
    if a.len < 2 {
        return vm.type_error("2 arguments are needed");
    }
    let replace = vm.native_name(a) == "replaceState";
    let v = vm.arg(a, 0);
    let state = if v.is_nullish() {
        None
    } else {
        let packed = bits::call(vm, File::Pack, "pack", &[v])?;
        Some(vm.to_text(packed)?)
    };
    if state.as_ref().is_some_and(|state| state.len() > MAX_STATE) {
        return fail(vm, "QuotaExceededError", "The state is too large");
    }
    let to = vm.arg(a, 2);
    let from = page(vm).url().clone();
    let url = if to.is_nullish() {
        from.clone()
    } else {
        let text = vm.to_text(to)?;
        match page(vm).base().join(text.trim()) {
            Ok(url) if may_show(&from, &url) => url,
            _ => return fail(vm, "SecurityError", "The page cannot have this address"),
        }
    };
    if page(vm).step(url, state.clone(), replace) {
        world(vm).history.go(state, !replace);
    }
    Ok(Value::UNDEFINED)
}

fn go(vm: &mut Vm, by: i32) -> Res<Value> {
    if by == 0 {
        let url = page(vm).url().clone();
        page(vm).navigate(url, true, false);
    } else {
        page(vm).go(by);
    }
    Ok(Value::UNDEFINED)
}

pub(crate) const HISTORY: &[Member] = &[
    getter("length", |vm, _| {
        Ok(Value::int(world(vm).history.steps.max(1) as i32))
    }),
    getter("state", |vm, _| state(vm)),
    // The browser always goes back to the old place.
    accessor(
        "scrollRestoration",
        |vm, _| Ok(vm.string("auto")),
        |_, _| Ok(Value::UNDEFINED),
    ),
    method("pushState", 2, change),
    method("replaceState", 2, change),
    method("back", 0, |vm, _| go(vm, -1)),
    method("forward", 0, |vm, _| go(vm, 1)),
    method("go", 0, |vm, a| {
        let v = vm.arg(a, 0);
        let by = vm.to_int32(v)?;
        go(vm, by)
    }),
];

/// The page has another address without having been loaded again.
pub(crate) fn moved(vm: &mut Vm, old: &Url) -> Res<()> {
    let state = state(vm)?;
    let init = Init::new(Class::PopStateEvent).with("state", state);
    fire(vm, Target::Window, "popstate", init)?;
    let new = page(vm).url().clone();
    if old.fragment() != new.fragment() {
        let (old, new) = (vm.string(old.as_str()), vm.string(new.as_str()));
        let init = Init::new(Class::HashChangeEvent)
            .with("oldURL", old)
            .with("newURL", new);
        fire(vm, Target::Window, "hashchange", init)?;
    }
    Ok(())
}
