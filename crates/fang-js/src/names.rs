//! Names that the engine itself uses, interned once.

use crate::heap::Heap;
use crate::value::StrId;

macro_rules! names {
    ($($id:ident $(= $text:literal)?),* $(,)?) => {
        #[derive(Clone, Copy)]
        pub(crate) struct Names { $(pub $id: StrId),* }
        impl Names {
            pub fn new(h: &mut Heap) -> Names {
                Names { $($id: h.intern(names!(@ $id $($text)?))),* }
            }
            pub fn all(&self) -> Vec<StrId> { vec![$(self.$id),*] }
        }
    };
    (@ $id:ident $text:literal) => { $text };
    (@ $id:ident) => { stringify!($id) };
}

names! {
    // Words that are special only in some places.
    kw_let = "let", kw_static = "static", kw_async = "async", kw_of = "of", get, set,
    kw_await = "await", kw_yield = "yield", kw_as = "as", from, target, meta, kw_enum = "enum",
    eval, arguments, constructor, use_strict = "use strict", implements, interface, package,
    kw_private = "private", kw_protected = "protected", kw_public = "public", accessor,
    kw_source = "source", kw_defer = "defer", kw_using = "using",
    // Variables that the compiler adds. No script can spell them.
    this = "this", new_target = "new.target", home = "%home", static_home = "%static",
    fields = "%fields", default_export = "*default*",
    // Properties.
    length, name, prototype, proto = "__proto__", value, done, next, kw_return = "return", kw_throw = "throw",
    writable, enumerable, configurable, message, stack, cause, errors, index, input, groups,
    indices, last_index = "lastIndex", flags, exec, global, unicode, unicode_sets = "unicodeSets",
    sticky, ignore_case = "ignoreCase", multiline, dot_all = "dotAll", has_indices = "hasIndices",
    source, raw, then, resolve, reject, promise, status, reason, fulfilled, rejected, to_string = "toString",
    value_of = "valueOf", to_json = "toJSON", join, size, has, keys, add, callee, default,
    kw_undefined = "undefined", kw_null = "null", kw_true = "true", kw_false = "false", object, function, number, string, boolean,
    symbol, bigint, nan = "NaN", infinity = "Infinity", apply, construct, define_property = "defineProperty",
    delete_property = "deleteProperty", get_own = "getOwnPropertyDescriptor",
    get_proto = "getPrototypeOf", is_extensible = "isExtensible", own_keys = "ownKeys",
    prevent_extensions = "preventExtensions", set_proto = "setPrototypeOf", number_big = "Number",
    error, suppressed, dispose, anonymous, proxy, revoke, max_byte_length = "maxByteLength",
    url, buffer, byte_length = "byteLength", with, mode, padding, zip_strict = "strict",
}
