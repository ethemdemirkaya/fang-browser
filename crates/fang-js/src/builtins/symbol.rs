//! `Symbol`

use super::*;
use crate::vm::{Args, Res};

pub(crate) const CTOR: NativeDef = ctor("Symbol", 0, |vm, a| {
    if !a.new_target.is_undefined() {
        return vm.type_error("Symbol cannot be used with new");
    }
    let text = vm.arg(a, 0);
    let text = if text.is_undefined() {
        text
    } else {
        Value::str(vm.to_string(text)?)
    };
    Ok(vm.hold_symbol(text))
});

impl Vm {
    fn hold_symbol(&mut self, text: Value) -> Value {
        let s = Value::sym(self.heap.symbol(text, false));
        self.hold(s)
    }
}

pub(crate) const STATICS: &[Item] = &[
    prototype(|i| i.symbol_proto),
    m("for", 1, |vm, a| {
        let k = vm.arg(a, 0);
        let k = vm.to_string(k)?;
        let k = vm.heap.atomize(k);
        if let Some(&s) = vm.heap.shared.get(&k) {
            return Ok(Value::sym(s));
        }
        let s = vm.heap.symbol(Value::str(k), false);
        vm.heap.sym_mut(s).shared = true;
        vm.heap.shared.insert(k, s);
        Ok(Value::sym(s))
    }),
    m("keyFor", 1, |vm, a| {
        let Some(s) = vm.arg(a, 0).as_sym() else {
            return vm.type_error("Symbol.keyFor needs a symbol");
        };
        let s = vm.heap.sym(s);
        Ok(if s.shared { s.text } else { Value::UNDEFINED })
    }),
    Item::Sym("asyncIterator", |s| s.async_iterator),
    Item::Sym("hasInstance", |s| s.has_instance),
    Item::Sym("isConcatSpreadable", |s| s.is_concat_spreadable),
    Item::Sym("iterator", |s| s.iterator),
    Item::Sym("match", |s| s.match_),
    Item::Sym("matchAll", |s| s.match_all),
    Item::Sym("replace", |s| s.replace),
    Item::Sym("search", |s| s.search),
    Item::Sym("species", |s| s.species),
    Item::Sym("split", |s| s.split),
    Item::Sym("toPrimitive", |s| s.to_primitive),
    Item::Sym("toStringTag", |s| s.to_string_tag),
    Item::Sym("unscopables", |s| s.unscopables),
];

fn this_symbol(vm: &mut Vm, a: &Args) -> Res<SymId> {
    if let Some(s) = a.this.as_sym() {
        return Ok(s);
    }
    if let Some(o) = a.this.as_obj()
        && let Kind::Prim(v) = vm.heap.obj(o).kind
        && let Some(s) = v.as_sym()
    {
        return Ok(s);
    }
    vm.type_error("this is not a symbol")
}

pub(crate) const PROTO: &[Item] = &[
    constructor(|i| i.symbol_ctor),
    m("toString", 0, |vm, a| {
        let s = this_symbol(vm, a)?;
        let mut b = crate::string::Buf::new();
        b.str("Symbol(");
        if let Some(t) = vm.heap.sym(s).text.as_str() {
            b.push(vm.heap.flat(t));
        }
        b.str(")");
        let s = vm.heap.string(b);
        Ok(Value::str(s))
    }),
    m("valueOf", 0, |vm, a| this_symbol(vm, a).map(Value::sym)),
    getter("description", "get description", |vm, a| {
        let s = this_symbol(vm, a)?;
        Ok(vm.heap.sym(s).text)
    }),
    tag("Symbol"),
    Item::SymMethod(
        |s| s.to_primitive,
        def("[Symbol.toPrimitive]", 1, |vm, a| {
            this_symbol(vm, a).map(Value::sym)
        }),
        attr::C,
    ),
];
