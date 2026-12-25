//! What the person does: events for the mouse, the keyboard, the focus and forms, and what
//! follows if no script prevents it.

use crate::dom::{is_connected, is_named};
use crate::events::{Init, dispatch, fire};
use crate::run::{Press, Stroke};
use crate::table::Class;
use crate::world::{Target, doc, page, touch, world, wrap_some};
use crate::{Page, Touch};
use fang_dom::{Document, NodeId};
use fang_forms::{Kind, form_of, is_disabled, labelled};
use fang_js::{Res, Value, Vm};

pub(crate) fn kind(doc: &Document, id: NodeId) -> Option<Kind> {
    Kind::of(doc.element(id)?)
}

fn at(doc: &Document, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    std::iter::successors(Some(id), |id| doc.parent(*id))
}

/// An event of the mouse with everything that is known.
fn mouse(vm: &mut Vm, class: Class, press: Press, down: bool) -> Init {
    let num = |n: f32| Value::num(f64::from(n));
    let window = Value::obj(vm.global);
    let mut init = Init::new(class)
        .with("view", window)
        .with("detail", Value::int(press.clicks.into()))
        .with("clientX", num(press.x))
        .with("clientY", num(press.y))
        .with("screenX", num(press.x))
        .with("screenY", num(press.y))
        .with("shiftKey", Value::bool(press.shift))
        .with("ctrlKey", Value::bool(press.control))
        .with("buttons", Value::int(down.into()));
    if class == Class::PointerEvent {
        let kind = vm.string("mouse");
        init = init
            .with("pointerId", Value::int(1))
            .with("pointerType", kind)
            .with("isPrimary", Value::TRUE)
            .with("width", Value::int(1))
            .with("height", Value::int(1))
            .with("pressure", Value::num(if down { 0.5 } else { 0.0 }));
    }
    init
}

/// The element at this place, or the whole page.
fn under(vm: &mut Vm, press: Press) -> Option<NodeId> {
    let found = page(vm).hit(press.x, press.y);
    found.or_else(|| {
        let doc = doc(vm);
        doc.children(doc.root())
            .find(|id| doc.element(*id).is_some())
    })
}

pub(crate) fn press(vm: &mut Vm, press: Press) -> Res<bool> {
    let Some(id) = under(vm, press) else {
        return Ok(true);
    };
    world(vm).pressed = Some(id);
    let target = Target::Node(id);
    // Controls that cannot be used hear nothing.
    if is_disabled(doc(vm), id) && kind(doc(vm), id).is_some() {
        return Ok(true);
    }
    let init = mouse(vm, Class::PointerEvent, press, true);
    fire(vm, target, "pointerdown", init.bubbles().cancelable())?;
    if !doc(vm).contains(id) {
        return Ok(true);
    }
    let init = mouse(vm, Class::MouseEvent, press, true);
    fire(vm, target, "mousedown", init.bubbles().cancelable())
}

/// Gives true: what a click means comes later, from [`click`].
pub(crate) fn release(vm: &mut Vm, press: Press) -> Res<bool> {
    let Some(id) = under(vm, press) else {
        return Ok(true);
    };
    let target = Target::Node(id);
    if is_disabled(doc(vm), id) && kind(doc(vm), id).is_some() {
        return Ok(true);
    }
    let init = mouse(vm, Class::PointerEvent, press, false);
    fire(vm, target, "pointerup", init.bubbles().cancelable())?;
    if doc(vm).contains(id) {
        let init = mouse(vm, Class::MouseEvent, press, false);
        fire(vm, target, "mouseup", init.bubbles().cancelable())?;
    }
    // A click goes to the innermost element that saw both.
    let Some(pressed) = world(vm).pressed.take() else {
        return Ok(true);
    };
    let doc = doc(vm);
    if !doc.contains(id) || !doc.contains(pressed) {
        return Ok(true);
    }
    let common = at(doc, id).find(|id| at(doc, pressed).any(|other| other == *id));
    let Some(common) = common.filter(|id| doc.element(*id).is_some()) else {
        return Ok(true);
    };
    click(vm, common, press)?;
    if press.clicks == 2 {
        let init = mouse(vm, Class::MouseEvent, press, false);
        fire(
            vm,
            Target::Node(common),
            "dblclick",
            init.bubbles().cancelable(),
        )?;
    }
    Ok(true)
}

pub(crate) fn point(vm: &mut Vm, press: Option<Press>, moved: bool) -> Res<()> {
    let new = match press {
        Some(press) => under(vm, press),
        None => None,
    };
    let old = std::mem::replace(&mut world(vm).hovered, new);
    let press = press.unwrap_or_default();
    let both = [
        ("pointer", Class::PointerEvent),
        ("mouse", Class::MouseEvent),
    ];
    if old != new {
        for (start, class) in both {
            let doc = doc(vm);
            let old = old.filter(|id| doc.contains(*id));
            let new = new.filter(|id| doc.contains(*id));
            let left: Vec<_> = old.iter().flat_map(|id| at(doc, *id)).collect();
            let entered: Vec<_> = new.iter().flat_map(|id| at(doc, *id)).collect();
            let (other_old, other_new) = (wrap_some(vm, old), wrap_some(vm, new));
            if let Some(id) = old {
                let init = mouse(vm, class, press, false).with("relatedTarget", other_new);
                let name = format!("{start}out");
                fire(vm, Target::Node(id), &name, init.bubbles().cancelable())?;
            }
            for id in left.iter().filter(|id| !entered.contains(id)) {
                let init = mouse(vm, class, press, false).with("relatedTarget", other_new);
                fire(vm, Target::Node(*id), &format!("{start}leave"), init)?;
            }
            if let Some(id) = new {
                let init = mouse(vm, class, press, false).with("relatedTarget", other_old);
                let name = format!("{start}over");
                fire(vm, Target::Node(id), &name, init.bubbles().cancelable())?;
            }
            for id in entered.iter().rev().filter(|id| !left.contains(id)) {
                let init = mouse(vm, class, press, false).with("relatedTarget", other_old);
                fire(vm, Target::Node(*id), &format!("{start}enter"), init)?;
            }
        }
    }
    if moved && let Some(id) = new {
        for (start, class) in both {
            let init = mouse(vm, class, press, false);
            let name = format!("{start}move");
            fire(vm, Target::Node(id), &name, init.bubbles().cancelable())?;
        }
    }
    Ok(())
}

/// A click by the person.
pub(crate) fn click(vm: &mut Vm, id: NodeId, press: Press) -> Res<bool> {
    if is_disabled(doc(vm), id) && kind(doc(vm), id).is_some() {
        return Ok(true);
    }
    let init = mouse(vm, Class::PointerEvent, press, false);
    let v = crate::events::made(vm, "click", init.bubbles().cancelable(), true)?;
    let before = std::mem::replace(&mut world(vm).by_person, true);
    let result = click_as(vm, id, v, press);
    world(vm).by_person = before;
    result
}

/// `element.click()`.
pub(crate) fn click_by_script(vm: &mut Vm, id: NodeId) -> Res<()> {
    if is_disabled(doc(vm), id) && kind(doc(vm), id).is_some() {
        return Ok(());
    }
    let init = mouse(vm, Class::PointerEvent, Press::default(), false);
    let v = crate::events::made(vm, "click", init.bubbles().cancelable(), false)?;
    click_as(vm, id, v, Press::default()).map(drop)
}

/// Dispatches a click that a script has made, and does what it means.
pub(crate) fn click_with(vm: &mut Vm, id: NodeId, v: Value) -> Res<bool> {
    click_as(vm, id, v, Press::default())
}

/// The element around this one that does something when it is clicked.
fn active(doc: &Document, id: NodeId) -> Option<NodeId> {
    at(doc, id).find(|id| {
        let Some(element) = doc.element(*id) else {
            return false;
        };
        match &*element.name {
            "a" | "area" => element.attr("href").is_some(),
            "label" | "summary" => true,
            _ => kind(doc, *id).is_some(),
        }
    })
}

/// What a check box or radio button was before a click.
enum Before {
    Check(bool),
    Radio(Option<NodeId>),
}

fn click_as(vm: &mut Vm, id: NodeId, v: Value, press: Press) -> Res<bool> {
    let found = active(doc(vm), id);
    // Boxes change before the event, and back if it was prevented.
    let before = match found.map(|id| (id, kind(doc(vm), id))) {
        Some((id, Some(kind @ (Kind::Check | Kind::Radio)))) if !is_disabled(doc(vm), id) => {
            let checked = is_checked(vm, id);
            let page = page(vm);
            let before = match kind {
                Kind::Check => Before::Check(checked),
                _ => Before::Radio(radio(page, id)),
            };
            check(vm, id, kind == Kind::Radio || !checked);
            Some((id, checked, before))
        }
        _ => None,
    };
    let allowed = dispatch(vm, Target::Node(id), v)?;
    let Some(found) = found.filter(|id| doc(vm).contains(*id)) else {
        return Ok(allowed);
    };
    if let Some((id, checked, before)) = before {
        if !allowed {
            match before {
                Before::Check(checked) => check(vm, id, checked),
                Before::Radio(Some(old)) => check(vm, old, true),
                Before::Radio(None) => check(vm, id, false),
            }
        } else if is_checked(vm, id) != checked && is_connected(doc(vm), id) {
            edited(vm, id, None, true)?;
        }
        return Ok(allowed);
    }
    if !allowed {
        return Ok(false);
    }
    follow(vm, found, id, press)?;
    Ok(true)
}

fn is_checked(vm: &mut Vm, id: NodeId) -> bool {
    let page = page(vm);
    page.controls().is_checked(page.doc(), id)
}

/// The button of the same group that is chosen.
fn radio(page: &dyn Page, id: NodeId) -> Option<NodeId> {
    let group = fang_forms::group(page.doc(), id).into_iter();
    group
        .chain([id])
        .find(|id| page.controls().is_checked(page.doc(), *id))
}

pub(crate) fn check(vm: &mut Vm, id: NodeId, checked: bool) {
    let (doc, controls) = page(vm).forms();
    controls.set_checked(doc, id, checked);
    touch(vm, Touch::State(id));
}

/// What a click means: `found` is the element that does something, `id` was clicked.
fn follow(vm: &mut Vm, found: NodeId, id: NodeId, press: Press) -> Res<()> {
    if is_named(doc(vm), found, "label") {
        let Some(target) = labelled(doc(vm), found) else {
            return Ok(());
        };
        // Something else inside the label was clicked, which does its own thing.
        let doc = doc(vm);
        let own = at(doc, id).take_while(|id| *id != found);
        let has_own = own.filter(|id| kind(doc, *id).is_some()).count() > 0;
        if has_own || is_disabled(doc, target) {
            return Ok(());
        }
        if page(vm).can_focus(target) {
            page(vm).set_focus(Some(target));
            focus_moved(vm)?;
        }
        return match world(vm).by_person {
            true => click(vm, target, Press::default()).map(drop),
            false => click_by_script(vm, target),
        };
    }
    if is_disabled(doc(vm), found) {
        return Ok(());
    }
    match kind(doc(vm), found) {
        Some(Kind::Submit | Kind::Image) => {
            if let Some(form) = form_of(doc(vm), found) {
                submit(vm, form, Some(found), press, true)?;
            }
        }
        Some(Kind::Reset) => {
            if let Some(form) = form_of(doc(vm), found) {
                reset(vm, form)?;
            }
        }
        Some(Kind::File) if !world(vm).by_person => {}
        Some(Kind::File) => page(vm).activate(found, false),
        Some(_) => {}
        None => {
            let address = doc(vm).element(found).and_then(|e| e.attr("href"));
            let script = address.and_then(script_in);
            if let Some(text) = script {
                let name = page(vm).url().to_string();
                let result = vm.run_text(&name, &text);
                return crate::timers::finish(vm, result);
            }
            let new_tab = press.control && world(vm).by_person;
            page(vm).activate(found, new_tab);
        }
    }
    Ok(())
}

/// The script in an address such as `javascript:void(0)`.
pub(crate) fn script_in(address: &str) -> Option<String> {
    let address = address.trim();
    let start = address.get(.."javascript:".len())?;
    if !start.eq_ignore_ascii_case("javascript:") {
        return None;
    }
    Some(crate::bits::percent_decoded(&address[start.len()..]))
}

pub(crate) fn reset(vm: &mut Vm, form: NodeId) -> Res<()> {
    let init = Init::new(Class::Event).bubbles().cancelable();
    if fire(vm, Target::Node(form), "reset", init)? {
        let (doc, controls) = page(vm).forms();
        controls.reset(doc, form);
        touch(vm, Touch::State(form));
    }
    Ok(())
}

/// Sends a form. `asks`: scripts can prevent it, and mistakes too.
pub(crate) fn submit(
    vm: &mut Vm,
    form: NodeId,
    button: Option<NodeId>,
    press: Press,
    asks: bool,
) -> Res<bool> {
    if !is_connected(doc(vm), form) {
        return Ok(false);
    }
    if asks {
        if !page(vm).check_form(form, button) {
            invalid(vm, form)?;
            return Ok(false);
        }
        let submitter = wrap_some(vm, button);
        let init = Init::new(Class::SubmitEvent)
            .bubbles()
            .cancelable()
            .with("submitter", submitter);
        if !fire(vm, Target::Node(form), "submit", init)? || !doc(vm).contains(form) {
            return Ok(false);
        }
    }
    let area = match button {
        Some(button) if doc(vm).contains(button) => page(vm).areas(button).first().copied(),
        _ => None,
    };
    let scroll = page(vm).look().scroll;
    let place = area.map_or((0, 0), |area| {
        let (x, y) = (press.x - area.x, press.y + scroll - area.y);
        (x.max(0.0) as i32, y.max(0.0) as i32)
    });
    let new_tab = press.control && world(vm).by_person;
    page(vm).send_form(form, button, place, new_tab);
    Ok(true)
}

/// Tells the fields with mistakes.
fn invalid(vm: &mut Vm, form: NodeId) -> Res<()> {
    let page = page(vm);
    let doc = page.doc();
    let wrong = fang_forms::members(doc, form).into_iter();
    let wrong: Vec<_> = wrong
        .filter(|id| page.controls().fault(doc, *id).is_some())
        .collect();
    for id in wrong {
        let init = Init::new(Class::Event).cancelable();
        fire(vm, Target::Node(id), "invalid", init)?;
    }
    Ok(())
}

pub(crate) fn edited(vm: &mut Vm, id: NodeId, text: Option<&str>, done: bool) -> Res<bool> {
    if !doc(vm).contains(id) {
        return Ok(true);
    }
    let class = match kind(doc(vm), id) {
        Some(kind) if kind.is_text() => Class::InputEvent,
        _ => Class::Event,
    };
    let mut init = Init::new(class).bubbles();
    if class == Class::InputEvent {
        let data = text.map_or(Value::NULL, |text| vm.string(text));
        let how = if text.is_some() {
            "insertText"
        } else {
            "deleteContentBackward"
        };
        init = init.with("data", data).with("inputType", vm.string(how));
    }
    fire(vm, Target::Node(id), "input", init)?;
    if done && doc(vm).contains(id) {
        fire(
            vm,
            Target::Node(id),
            "change",
            Init::new(Class::Event).bubbles(),
        )?;
    }
    Ok(true)
}

pub(crate) fn before_text(vm: &mut Vm, text: &str) -> Res<bool> {
    let Some(id) = page(vm).focus() else {
        return Ok(true);
    };
    let how = vm.string("insertText");
    let init = Init::new(Class::InputEvent)
        .with("data", vm.string(text))
        .with("inputType", how);
    fire(
        vm,
        Target::Node(id),
        "beforeinput",
        init.bubbles().cancelable(),
    )
}

/// Where keys go.
fn keyed(vm: &mut Vm) -> Target {
    let focus = page(vm).focus();
    let doc = doc(vm);
    let id = focus.or_else(|| doc.find("body")).unwrap_or(doc.root());
    Target::Node(id)
}

pub(crate) fn key(vm: &mut Vm, stroke: Stroke) -> Res<bool> {
    let init = |vm: &mut Vm, number: u32, code: u32| {
        let window = Value::obj(vm.global);
        Init::new(Class::KeyboardEvent)
            .with("view", window)
            .with("key", vm.string(stroke.key))
            .with("code", vm.string(stroke.code))
            .with("keyCode", Value::int(number as i32))
            .with("which", Value::int(number as i32))
            .with("charCode", Value::int(code as i32))
            .with("shiftKey", Value::bool(stroke.shift))
            .with("ctrlKey", Value::bool(stroke.control))
            .bubbles()
            .cancelable()
    };
    let target = keyed(vm);
    let down = init(vm, stroke.number, 0);
    let mut allowed = fire(vm, target, "keydown", down)?;
    let mut signs = stroke.key.chars();
    let sign = match (signs.next(), signs.next()) {
        (Some(sign), None) => Some(sign as u32),
        _ => (stroke.key == "Enter").then_some(13),
    };
    if let Some(sign) = sign.filter(|_| allowed && !stroke.control) {
        let press = init(vm, sign, sign);
        let target = keyed(vm);
        allowed = fire(vm, target, "keypress", press)?;
    }
    // The browser process does not tell when a key goes up, so it does at once.
    let up = init(vm, stroke.number, 0);
    let target = keyed(vm);
    fire(vm, target, "keyup", up)?;
    Ok(allowed)
}

/// What a text field holds, to find out later whether it changed.
fn held(page: &dyn Page, id: NodeId) -> Option<String> {
    let kind = kind(page.doc(), id)?;
    kind.is_text()
        .then(|| page.controls().text(page.doc(), id).into_owned())
}

/// Sends `change` for the field with the focus, if it holds something else than before.
pub(crate) fn entered(vm: &mut Vm) -> Res<()> {
    let Some(id) = page(vm).focus().filter(|id| doc(vm).contains(*id)) else {
        return Ok(());
    };
    let now = held(page(vm), id);
    if now.is_some() && world(vm).before != now {
        world(vm).before = now;
        fire(
            vm,
            Target::Node(id),
            "change",
            Init::new(Class::Event).bubbles(),
        )?;
    }
    Ok(())
}

/// Sends the events for a new focus.
pub(crate) fn focus_moved(vm: &mut Vm) -> Res<()> {
    let new = page(vm).focus();
    let old = std::mem::replace(&mut world(vm).focused, new);
    if old == new {
        return Ok(());
    }
    let before = world(vm).before.take();
    let old = old.filter(|id| doc(vm).contains(*id));
    let (from, to) = (wrap_some(vm, old), wrap_some(vm, new));
    if let Some(id) = old {
        if before.is_some() && held(page(vm), id) != before {
            let init = Init::new(Class::Event).bubbles();
            fire(vm, Target::Node(id), "change", init)?;
        }
        let init = Init::new(Class::FocusEvent).with("relatedTarget", to);
        fire(vm, Target::Node(id), "blur", init)?;
        let init = Init::new(Class::FocusEvent).with("relatedTarget", to);
        fire(vm, Target::Node(id), "focusout", init.bubbles())?;
    }
    // A script may have moved it again.
    if world(vm).focused != new {
        return Ok(());
    }
    if let Some(id) = new.filter(|id| doc(vm).contains(*id)) {
        world(vm).before = held(page(vm), id);
        let init = Init::new(Class::FocusEvent).with("relatedTarget", from);
        fire(vm, Target::Node(id), "focus", init)?;
        let init = Init::new(Class::FocusEvent).with("relatedTarget", from);
        fire(vm, Target::Node(id), "focusin", init.bubbles())?;
    }
    Ok(())
}

pub(crate) fn blur(vm: &mut Vm, id: NodeId) -> Res<()> {
    if page(vm).focus() == Some(id) {
        page(vm).set_focus(None);
        focus_moved(vm)?;
    }
    Ok(())
}

pub(crate) fn focus(vm: &mut Vm, id: NodeId) -> Res<()> {
    if is_connected(doc(vm), id) && page(vm).can_focus(id) {
        page(vm).set_focus(Some(id));
        focus_moved(vm)?;
    }
    Ok(())
}
