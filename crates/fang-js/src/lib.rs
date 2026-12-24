//! A JavaScript engine. It knows nothing about pages: the host adds objects and functions.
//!
//! A `Runtime` is one world of objects with limits on memory, depth and work. Values that
//! the host wants to keep are held with a `Handle`; all others are only good until the
//! next call into the runtime.

#![forbid(unsafe_code)]
// `to_string` and others can run scripts here, so they need the whole engine.
#![allow(clippy::wrong_self_convention)]

mod ast;
mod bigint;
mod bind;
mod builtins;
mod code;
mod convert;
mod emit;
mod eval;
mod generator;
mod heap;
mod host;
mod interp;
mod lexer;
mod limits;
mod module;
mod names;
mod number;
mod object;
mod op;
mod parser;
mod props;
mod regexp;
mod runtime;
mod string;
mod symbols;
#[cfg(test)]
mod tests;
mod value;
mod vm;

pub use bind::{Group, Interface, Keeper, Member, accessor, accessor_of, getter, method, native};
pub(crate) use builtins::regexp::object as regexp_object;
pub use convert::Hint;
pub use host::{Host, ImportId, Loaded, NoHost};
pub use limits::Limits;
pub use object::{HostClass, HostDelete, HostGet, HostSet};
pub use runtime::{Handle, Interrupter, ModuleId, Runtime, ScriptError, TraceLine};
pub use string::{Buf, Text};
pub use value::{Key, ObjId, StrId, SymId, Unpacked, Value};
pub use vm::{Abrupt, Args, NativeDef, NativeFn, Res, StopReason, Vm};
