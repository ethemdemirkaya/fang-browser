//! `localStorage` and `sessionStorage`. The page has a copy as soon as a script looks at one of
//! them, and tells the browser process about every change.

use crate::events::{Init, fire, is_heard};
use crate::table::Class;
use crate::world::{Target, Thing, World, add_thing, fail, page, thing_class, thing_of, world};
use fang_js::{Args, HostClass, Key, Member, Res, Value, Vm, getter, method};
use fang_sandbox::web::{Change, MAX_AREA};
use std::collections::BTreeMap;

/// What an origin keeps, and the object for it.
pub(crate) struct Area {
    pairs: BTreeMap<Vec<u8>, Vec<u8>>,
    /// Bytes of all names and values.
    size: usize,
    pub object: Value,
}

impl Area {
    /// Changes something, and gives back the old value of a name.
    fn apply(&mut self, change: Change) -> Option<Vec<u8>> {
        let old = match change {
            Change::Clear => {
                self.pairs.clear();
                self.size = 0;
                return None;
            }
            Change::Set(name, value) => {
                self.size += name.len() + value.len();
                let length = name.len();
                self.pairs
                    .insert(name, value)
                    .inspect(|_| self.size -= length)
            }
            Change::Remove(name) => self
                .pairs
                .remove(&name)
                .inspect(|_| self.size -= name.len()),
        };
        self.size -= old.as_ref().map_or(0, Vec::len);
        old
    }
}

/// The object for the storage of the origin, which stays (`always`) or belongs to the tab.
fn object(vm: &mut Vm, always: bool) -> Res<Value> {
    if let Some(area) = &world(vm).areas[usize::from(always)] {
        return Ok(area.object);
    }
    let Some(pairs) = page(vm).area(always) else {
        return fail(vm, "SecurityError", "This page may not keep anything");
    };
    let proto = vm.class_proto(Class::Storage as u16);
    let object = add_thing(vm, &STORAGE, proto, Thing::Area(always))?;
    let mut area = Area {
        pairs: BTreeMap::new(),
        size: 0,
        object,
    };
    for (name, value) in pairs {
        area.apply(Change::Set(name, value));
    }
    vm.charge(area.size);
    world(vm).areas[usize::from(always)] = Some(area);
    Ok(object)
}

pub(crate) fn get(vm: &mut Vm, a: &Args) -> Res<Value> {
    let always = vm.native_name(a) == "localStorage";
    object(vm, always)
}

fn which(world: &World, id: u64) -> Option<bool> {
    match world.thing(id as u32) {
        Some(Thing::Area(always)) => Some(*always),
        _ => None,
    }
}

fn this(vm: &mut Vm, a: &Args) -> Res<bool> {
    let id = thing_of(vm, a.this);
    match id.and_then(|id| which(world(vm), id.into())) {
        Some(always) => Ok(always),
        None => vm.type_error("Illegal invocation"),
    }
}

fn area(vm: &mut Vm, always: bool) -> &mut Area {
    let area = &mut world(vm).areas[usize::from(always)];
    area.as_mut().expect("its object was just used")
}

fn bytes(vm: &mut Vm, v: Value) -> Res<Vec<u8>> {
    let text = vm.to_string(v)?;
    Ok(vm.string_bytes(text))
}

fn argument(vm: &mut Vm, a: &Args, n: usize) -> Res<Vec<u8>> {
    if n >= a.len {
        return vm.type_error(&format!("{} arguments are needed", n + 1));
    }
    let v = vm.arg(a, n);
    bytes(vm, v)
}

/// The name for a property. `None` if it means something else.
fn name_of(vm: &mut Vm, key: Key) -> Option<Vec<u8>> {
    let name = match key {
        Key::Index(n) => n.to_string().into_bytes(),
        Key::Str(text) => vm.string_bytes(text),
        Key::Sym(_) => return None,
    };
    let own = [
        "length",
        "key",
        "getItem",
        "setItem",
        "removeItem",
        "clear",
        "constructor",
        "toString",
        "valueOf",
        "hasOwnProperty",
    ];
    (!own.iter().any(|own| own.as_bytes() == name)).then_some(name)
}

fn change(vm: &mut Vm, always: bool, change: Change) {
    area(vm, always).apply(change.clone());
    page(vm).keep(always, change);
}

fn set(vm: &mut Vm, always: bool, name: Vec<u8>, value: Vec<u8>) -> Res<()> {
    let area = area(vm, always);
    let old = area.pairs.get(&name);
    if old == Some(&value) {
        return Ok(());
    }
    let before = old.map_or(0, |old| old.len() + name.len());
    if area.size - before + name.len() + value.len() > MAX_AREA {
        return fail(vm, "QuotaExceededError", "The storage is full");
    }
    vm.charge(name.len() + value.len());
    change(vm, always, Change::Set(name, value));
    Ok(())
}

fn remove(vm: &mut Vm, always: bool, name: Vec<u8>) -> bool {
    let has = area(vm, always).pairs.contains_key(&name);
    if has {
        change(vm, always, Change::Remove(name));
    }
    has
}

static STORAGE: HostClass = HostClass {
    get: Some(|vm, id, key| {
        let Some(always) = which(world(vm), id) else {
            return Ok(None);
        };
        let Some(name) = name_of(vm, key) else {
            return Ok(None);
        };
        let value = area(vm, always).pairs.get(&name).cloned();
        Ok(value.map(|value| vm.string_from(&value)))
    }),
    set: Some(|vm, id, key, v| {
        let Some(always) = which(world(vm), id) else {
            return Ok(false);
        };
        let Some(name) = name_of(vm, key) else {
            return Ok(false);
        };
        let value = bytes(vm, v)?;
        set(vm, always, name, value)?;
        Ok(true)
    }),
    delete: Some(|vm, id, key| {
        let Some(always) = which(world(vm), id) else {
            return Ok(None);
        };
        let Some(name) = name_of(vm, key) else {
            return Ok(None);
        };
        Ok(remove(vm, always, name).then_some(true))
    }),
    keys: Some(|vm, id| {
        let Some(always) = which(world(vm), id) else {
            return Vec::new();
        };
        let names: Vec<_> = area(vm, always).pairs.keys().cloned().collect();
        let names = names.iter().map(|name| String::from_utf8_lossy(name));
        names.map(|name| vm.key(&name)).collect()
    }),
    ..thing_class("Storage")
};

pub(crate) const MEMBERS: &[Member] = &[
    getter("length", |vm, a| {
        let always = this(vm, a)?;
        Ok(Value::int(area(vm, always).pairs.len() as i32))
    }),
    method("key", 1, |vm, a| {
        let always = this(vm, a)?;
        let v = vm.arg(a, 0);
        let at = vm.to_uint32(v)? as usize;
        vm.tick(at.min(1 << 20))?;
        let name = area(vm, always).pairs.keys().nth(at).cloned();
        Ok(name.map_or(Value::NULL, |name| vm.string_from(&name)))
    }),
    method("getItem", 1, |vm, a| {
        let always = this(vm, a)?;
        let name = argument(vm, a, 0)?;
        let value = area(vm, always).pairs.get(&name).cloned();
        Ok(value.map_or(Value::NULL, |value| vm.string_from(&value)))
    }),
    method("setItem", 2, |vm, a| {
        let always = this(vm, a)?;
        let (name, value) = (argument(vm, a, 0)?, argument(vm, a, 1)?);
        set(vm, always, name, value)?;
        Ok(Value::UNDEFINED)
    }),
    method("removeItem", 1, |vm, a| {
        let always = this(vm, a)?;
        let name = argument(vm, a, 0)?;
        remove(vm, always, name);
        Ok(Value::UNDEFINED)
    }),
    method("clear", 0, |vm, a| {
        let always = this(vm, a)?;
        if !area(vm, always).pairs.is_empty() {
            change(vm, always, Change::Clear);
        }
        Ok(Value::UNDEFINED)
    }),
];

/// Another page of the same origin, at `url`, changed `localStorage`.
pub(crate) fn changed_elsewhere(vm: &mut Vm, changes: Vec<Change>, url: &str) -> Res<()> {
    let is_heard = is_heard(world(vm), None, "storage");
    for change in changes {
        let (name, new) = match &change {
            Change::Clear => (None, None),
            Change::Set(name, value) => (Some(name.clone()), Some(value.clone())),
            Change::Remove(name) => (Some(name.clone()), None),
        };
        let area = &mut world(vm).areas[1];
        let old = area.as_mut().and_then(|area| area.apply(change));
        if !is_heard {
            continue;
        }
        let storage = object(vm, true)?;
        let mut text =
            |bytes: Option<Vec<u8>>| bytes.map_or(Value::NULL, |bytes| vm.string_from(&bytes));
        let (name, old, new) = (text(name), text(old), text(new));
        let url = vm.string(url);
        let init = Init::new(Class::StorageEvent)
            .with("key", name)
            .with("oldValue", old)
            .with("newValue", new)
            .with("url", url)
            .with("storageArea", storage);
        fire(vm, Target::Window, "storage", init)?;
    }
    Ok(())
}
