//! The symbols that the language itself uses.

use crate::heap::{Heap, Marker};
use crate::value::{SymId, Value};

macro_rules! symbols {
    ($($id:ident = $text:literal),* $(,)?) => {
        #[derive(Clone, Copy)]
        pub(crate) struct Symbols { $(pub $id: SymId),* }
        impl Symbols {
            pub fn new(h: &mut Heap) -> Symbols {
                Symbols { $($id: {
                    let text = h.intern(concat!("Symbol.", $text));
                    h.symbol(Value::str(text), $text == "rawJSON")
                }),* }
            }
            pub fn trace(&self, m: &mut Marker) { $(m.value(Value::sym(self.$id));)* }
        }
    };
}

symbols! {
    iterator = "iterator", async_iterator = "asyncIterator", has_instance = "hasInstance",
    to_primitive = "toPrimitive", to_string_tag = "toStringTag", species = "species",
    is_concat_spreadable = "isConcatSpreadable", unscopables = "unscopables", match_ = "match",
    match_all = "matchAll", replace = "replace", search = "search", split = "split",
    // Marks what `JSON.rawJSON` made. Not a property of `Symbol`.
    raw_json = "rawJSON",
}
