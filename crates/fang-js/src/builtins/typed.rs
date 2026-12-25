//! `ArrayBuffer`, `DataView` and how numbers are kept in their bytes.

use super::*;
use crate::bigint::Big;
use crate::convert::Hint;
use crate::number::{from_f16, to_f16, to_int32};
use crate::string::Text;
use crate::vm::{Args, Res};

pub(crate) struct BufferData {
    pub bytes: Vec<u8>,
    /// How far it can grow, if it can.
    pub max: Option<usize>,
    pub detached: bool,
}

/// What a typed array or `DataView` shows of a buffer.
pub(crate) struct View {
    pub buffer: ObjId,
    pub offset: usize,
    /// Number of elements, or of bytes for a `DataView`. Without it the view follows the
    /// end of the buffer.
    pub length: Option<usize>,
    pub kind: Elem,
}

/// The type of an element. The numbers are used in tables.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Elem {
    I8,
    U8,
    Clamped,
    I16,
    U16,
    I32,
    U32,
    F16,
    F32,
    F64,
    Big64,
    BigU64,
}

impl Elem {
    pub const ALL: [Elem; 12] = [
        Elem::I8,
        Elem::U8,
        Elem::Clamped,
        Elem::I16,
        Elem::U16,
        Elem::I32,
        Elem::U32,
        Elem::F16,
        Elem::F32,
        Elem::F64,
        Elem::Big64,
        Elem::BigU64,
    ];

    pub const fn size(self) -> usize {
        match self {
            Elem::I8 | Elem::U8 | Elem::Clamped => 1,
            Elem::I16 | Elem::U16 | Elem::F16 => 2,
            Elem::I32 | Elem::U32 | Elem::F32 => 4,
            _ => 8,
        }
    }

    pub const fn is_big(self) -> bool {
        matches!(self, Elem::Big64 | Elem::BigU64)
    }

    /// Reads an element. The slice has its size.
    pub fn read(self, vm: &mut Vm, b: &[u8; 8]) -> Value {
        let u16_ = u16::from_le_bytes([b[0], b[1]]);
        let u32_ = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let u64_ = u64::from_le_bytes(*b);
        match self {
            Elem::I8 => Value::int(b[0] as i8 as i32),
            Elem::U8 | Elem::Clamped => Value::int(b[0] as i32),
            Elem::I16 => Value::int(u16_ as i16 as i32),
            Elem::U16 => Value::int(u16_ as i32),
            Elem::I32 => Value::int(u32_ as i32),
            Elem::U32 => Value::num(u32_ as f64),
            Elem::F16 => Value::num(from_f16(u16_)),
            Elem::F32 => Value::num(f32::from_bits(u32_) as f64),
            Elem::F64 => Value::num(f64::from_bits(u64_)),
            Elem::Big64 => vm.heap.big(Big::from_i64(u64_ as i64)),
            Elem::BigU64 => vm.heap.big(Big::from_u64(u64_)),
        }
    }

    /// The bytes of a value. This can run a script.
    pub fn write(self, vm: &mut Vm, v: Value) -> Res<[u8; 8]> {
        if self.is_big() {
            let b = super::bigint::to_bigint(vm, v)?;
            return Ok(vm.heap.get_big(b).wrap_u64().to_le_bytes());
        }
        let n = vm.to_number(v)?;
        let mut out = [0; 8];
        match self {
            Elem::I8 | Elem::U8 => out[0] = to_int32(n) as u8,
            // `as` keeps the number inside 0..=255 and turns NaN into 0.
            Elem::Clamped => out[0] = n.round_ties_even() as u8,
            Elem::I16 | Elem::U16 => out[..2].copy_from_slice(&(to_int32(n) as u16).to_le_bytes()),
            Elem::I32 | Elem::U32 => out[..4].copy_from_slice(&to_int32(n).to_le_bytes()),
            Elem::F16 => out[..2].copy_from_slice(&to_f16(n).to_le_bytes()),
            Elem::F32 => out[..4].copy_from_slice(&(n as f32).to_le_bytes()),
            _ => out = n.to_le_bytes(),
        }
        Ok(out)
    }
}

pub(crate) fn buffer(vm: &Vm, o: ObjId) -> &BufferData {
    match &vm.heap.obj(o).kind {
        Kind::Buffer(b) => b,
        _ => panic!("not a buffer"),
    }
}

pub(crate) fn buffer_mut(vm: &mut Vm, o: ObjId) -> &mut BufferData {
    match &mut vm.heap.obj_mut(o).kind {
        Kind::Buffer(b) => b,
        _ => panic!("not a buffer"),
    }
}

pub(crate) fn view(vm: &Vm, o: ObjId) -> &View {
    match &vm.heap.obj(o).kind {
        Kind::Typed(v) | Kind::DataView(v) => v,
        _ => panic!("not a view"),
    }
}

/// The number of elements that can be used now, or nothing if the view is out of bounds.
pub(crate) fn length(vm: &Vm, o: ObjId) -> Option<usize> {
    let v = view(vm, o);
    let b = buffer(vm, v.buffer);
    if b.detached {
        return None;
    }
    let size = if let Kind::DataView(_) = vm.heap.obj(o).kind {
        1
    } else {
        v.kind.size()
    };
    match v.length {
        Some(n) => (v.offset + n * size <= b.bytes.len()).then_some(n),
        None => Some(b.bytes.len().checked_sub(v.offset)? / size),
    }
}

/// Can the length never change?
pub(crate) fn fixed_length(vm: &Vm, o: ObjId) -> bool {
    let v = view(vm, o);
    v.length.is_some() && buffer(vm, v.buffer).max.is_none()
}

pub(crate) fn get_elem(vm: &mut Vm, o: ObjId, i: usize) -> Option<Value> {
    if i >= length(vm, o)? {
        return None;
    }
    let v = view(vm, o);
    let (kind, size) = (v.kind, v.kind.size());
    let from = v.offset + i * size;
    let mut b = [0; 8];
    b[..size].copy_from_slice(&buffer(vm, v.buffer).bytes[from..from + size]);
    Some(kind.read(vm, &b))
}

/// Writes bytes of an element if the place is there.
pub(crate) fn put_bytes(vm: &mut Vm, o: ObjId, i: usize, b: &[u8; 8]) {
    if length(vm, o).is_none_or(|n| i >= n) {
        return;
    }
    let v = view(vm, o);
    let size = v.kind.size();
    let (from, buffer) = (v.offset + i * size, v.buffer);
    buffer_mut(vm, buffer).bytes[from..from + size].copy_from_slice(&b[..size]);
}

/// Writes an element. Places outside are ignored, but the value is still looked at.
pub(crate) fn set_elem(vm: &mut Vm, o: ObjId, key: Key, v: Value) -> Res<()> {
    let b = view(vm, o).kind.write(vm, v)?;
    if let Key::Index(i) = key {
        put_bytes(vm, o, i as usize, &b);
    }
    Ok(())
}

/// Is the key the text of a number, which typed arrays treat as an index?
pub(crate) fn is_numeric(t: Text) -> bool {
    // A quick look first, because this is asked for all properties.
    let Some(first) = t.get(0) else { return false };
    if !matches!(first, 0x30..=0x39 | 0x2D | 0x49 | 0x4E) {
        return false;
    }
    if t.is("-0") {
        return true;
    }
    let n = crate::number::parse(t);
    t.is(&crate::number::to_string(n))
}

pub(crate) fn owns(vm: &Vm, key: Key) -> bool {
    match key {
        Key::Index(_) => true,
        Key::Str(s) => is_numeric(vm.heap.text(s)),
        Key::Sym(_) => false,
    }
}

// ArrayBuffer

/// Memory of a page for buffers has the same limit as everything else.
pub(crate) fn new_buffer(vm: &mut Vm, proto: ObjId, n: usize, max: Option<usize>) -> Res<ObjId> {
    check_size(vm, n)?;
    Ok(add_buffer(vm, proto, vec![0; n], max))
}

fn check_size(vm: &mut Vm, n: usize) -> Res<()> {
    if n.saturating_add(vm.heap.bytes) > vm.limits.memory {
        return vm.range_error("the buffer is too big");
    }
    vm.tick(n / 1024)
}

fn add_buffer(vm: &mut Vm, proto: ObjId, bytes: Vec<u8>, max: Option<usize>) -> ObjId {
    vm.heap.bytes += bytes.len();
    let d = BufferData {
        bytes,
        max,
        detached: false,
    };
    vm.object_of(proto, Kind::Buffer(Box::new(d)))
}

/// A buffer for the host.
pub(crate) fn with_bytes(vm: &mut Vm, bytes: Vec<u8>) -> Res<ObjId> {
    check_size(vm, bytes.len())?;
    Ok(add_buffer(vm, vm.intr.buffer_proto, bytes, None))
}

/// The bytes that a buffer or view shows. `None` for other objects.
pub(crate) fn bytes(vm: &Vm, o: ObjId) -> Option<&[u8]> {
    match &vm.heap.obj(o).kind {
        Kind::Buffer(b) => Some(&b.bytes),
        Kind::Typed(v) | Kind::DataView(v) => {
            let size = match vm.heap.obj(o).kind {
                Kind::DataView(_) => 1,
                _ => v.kind.size(),
            };
            let from = v.offset;
            let length = length(vm, o).unwrap_or(0) * size;
            buffer(vm, v.buffer).bytes.get(from..from + length)
        }
        _ => None,
    }
}

pub(crate) const BUFFER: NativeDef = ctor("ArrayBuffer", 1, |vm, a| {
    if a.new_target.is_undefined() {
        return vm.type_error("ArrayBuffer needs new");
    }
    let n = vm.arg(a, 0);
    let n = vm.to_index(n)?;
    let mut max = None;
    if let Some(o) = vm.arg(a, 1).as_obj() {
        let v = vm.get(o, Key::Str(vm.names.max_byte_length))?;
        if !v.is_undefined() {
            max = Some(vm.to_index(v)?);
        }
    }
    if max.is_some_and(|m| n > m) {
        return vm.range_error("the buffer is too big");
    }
    let p = vm.proto_for(a.new_target, |i| i.buffer_proto)?;
    if max.is_some_and(|m| m > vm.limits.memory) {
        return vm.range_error("the buffer is too big");
    }
    new_buffer(vm, p, n, max).map(Value::obj)
});

pub(crate) const BUFFER_STATICS: &[Item] = &[
    m("isView", 1, |vm, a| {
        let is = vm
            .arg(a, 0)
            .as_obj()
            .is_some_and(|o| matches!(vm.heap.obj(o).kind, Kind::Typed(_) | Kind::DataView(_)));
        Ok(Value::bool(is))
    }),
    prototype(|i| i.buffer_proto),
    SPECIES,
];

fn this_buffer(vm: &mut Vm, a: &Args) -> Res<ObjId> {
    match a
        .this
        .as_obj()
        .filter(|&o| matches!(vm.heap.obj(o).kind, Kind::Buffer(_)))
    {
        Some(o) => Ok(o),
        None => vm.type_error("this is not an ArrayBuffer"),
    }
}

fn attached(vm: &mut Vm, o: ObjId) -> Res<()> {
    if buffer(vm, o).detached {
        return vm.type_error("the buffer is detached");
    }
    Ok(())
}

pub(crate) fn detach(vm: &mut Vm, o: ObjId) -> Vec<u8> {
    let b = buffer_mut(vm, o);
    b.detached = true;
    b.max = b.max.map(|_| 0);
    std::mem::take(&mut b.bytes)
}

fn transfer(vm: &mut Vm, a: &Args, keep_max: bool) -> Res<Value> {
    let o = this_buffer(vm, a)?;
    let n = vm.arg(a, 0);
    let n = if n.is_undefined() {
        buffer(vm, o).bytes.len()
    } else {
        vm.to_index(n)?
    };
    attached(vm, o)?;
    let max = if keep_max { buffer(vm, o).max } else { None };
    if n > vm.limits.memory || max.is_some_and(|m| n > m) {
        return vm.range_error("the buffer is too big");
    }
    vm.reserve(n.saturating_sub(buffer(vm, o).bytes.len()))?;
    let new = new_buffer(vm, vm.intr.buffer_proto, 0, max)?;
    let mut bytes = detach(vm, o);
    bytes.resize(n, 0);
    buffer_mut(vm, new).bytes = bytes;
    Ok(Value::obj(new))
}

pub(crate) const BUFFER_PROTO: &[Item] = &[
    constructor(|i| i.buffer_ctor),
    getter("byteLength", "get byteLength", |vm, a| {
        let o = this_buffer(vm, a)?;
        Ok(Value::num(buffer(vm, o).bytes.len() as f64))
    }),
    getter("detached", "get detached", |vm, a| {
        let o = this_buffer(vm, a)?;
        Ok(Value::bool(buffer(vm, o).detached))
    }),
    getter("maxByteLength", "get maxByteLength", |vm, a| {
        let o = this_buffer(vm, a)?;
        let b = buffer(vm, o);
        Ok(Value::num(b.max.unwrap_or(b.bytes.len()) as f64))
    }),
    getter("resizable", "get resizable", |vm, a| {
        let o = this_buffer(vm, a)?;
        Ok(Value::bool(buffer(vm, o).max.is_some()))
    }),
    m("resize", 1, |vm, a| {
        let o = this_buffer(vm, a)?;
        if buffer(vm, o).max.is_none() {
            return vm.type_error("the buffer cannot change its size");
        }
        let n = vm.arg(a, 0);
        let n = vm.to_index(n)?;
        attached(vm, o)?;
        let b = buffer(vm, o);
        if b.max.is_none_or(|m| n > m) {
            return vm.range_error("the buffer cannot become so big");
        }
        let more = n.saturating_sub(b.bytes.len());
        vm.reserve(more)?;
        vm.heap.bytes += more;
        buffer_mut(vm, o).bytes.resize(n, 0);
        Ok(Value::UNDEFINED)
    }),
    m("slice", 2, |vm, a| {
        let o = this_buffer(vm, a)?;
        attached(vm, o)?;
        let len = buffer(vm, o).bytes.len() as f64;
        let (x, y) = (vm.arg(a, 0), vm.arg(a, 1));
        let (x, y) = (vm.relative(x, len, 0.0)?, vm.relative(y, len, len)?);
        let n = (y - x).max(0.0);
        let class = promise::species(vm, o, vm.intr.buffer_ctor)?;
        let new = vm.construct(class, &[Value::num(n)], class)?;
        let new = this_buffer(vm, &Args { this: new, ..*a })?;
        attached(vm, new)?;
        if new == o || (buffer(vm, new).bytes.len() as f64) < n {
            return vm.type_error("the species gave a wrong buffer");
        }
        attached(vm, o)?;
        // The size may have changed meanwhile.
        let (x, now) = (x as usize, buffer(vm, o).bytes.len());
        if x < now {
            let part = buffer(vm, o).bytes[x..(x + n as usize).min(now)].to_vec();
            buffer_mut(vm, new).bytes[..part.len()].copy_from_slice(&part);
        }
        Ok(Value::obj(new))
    }),
    m("transfer", 0, |vm, a| transfer(vm, a, true)),
    m("transferToFixedLength", 0, |vm, a| transfer(vm, a, false)),
    tag("ArrayBuffer"),
];

// DataView

pub(crate) const VIEW: NativeDef = ctor("DataView", 1, |vm, a| {
    if a.new_target.is_undefined() {
        return vm.type_error("DataView needs new");
    }
    let b = this_buffer(
        vm,
        &Args {
            this: vm.arg(a, 0),
            ..*a
        },
    )?;
    let x = vm.arg(a, 1);
    let offset = vm.to_index(x)?;
    attached(vm, b)?;
    let total = buffer(vm, b).bytes.len();
    if offset > total {
        return vm.range_error("the start is outside the buffer");
    }
    let n = vm.arg(a, 2);
    let mut length = None;
    if !n.is_undefined() {
        let n = vm.to_index(n)?;
        if offset.saturating_add(n) > total {
            return vm.range_error("the end is outside the buffer");
        }
        length = Some(n);
    } else if buffer(vm, b).max.is_none() {
        length = Some(total - offset);
    }
    let p = vm.proto_for(a.new_target, |i| i.view_proto)?;
    attached(vm, b)?;
    let total = buffer(vm, b).bytes.len();
    if offset.saturating_add(length.unwrap_or(0)) > total {
        return vm.range_error("the end is outside the buffer");
    }
    let v = View {
        buffer: b,
        offset,
        length,
        kind: Elem::U8,
    };
    Ok(Value::obj(vm.object_of(p, Kind::DataView(Box::new(v)))))
});

fn this_view(vm: &mut Vm, a: &Args) -> Res<ObjId> {
    match a
        .this
        .as_obj()
        .filter(|&o| matches!(vm.heap.obj(o).kind, Kind::DataView(_)))
    {
        Some(o) => Ok(o),
        None => vm.type_error("this is not a DataView"),
    }
}

fn in_bounds(vm: &mut Vm, o: ObjId) -> Res<usize> {
    match length(vm, o) {
        Some(n) => Ok(n),
        None => vm.type_error("the buffer is detached or too small"),
    }
}

/// `getInt8` and all others: argument 0 is the place, then comes the order of the bytes.
fn read(vm: &mut Vm, a: &Args, kind: Elem) -> Res<Value> {
    let o = this_view(vm, a)?;
    let at = vm.arg(a, 0);
    let at = vm.to_index(at)?;
    let little = vm.to_bool(vm.arg(a, 1));
    let n = in_bounds(vm, o)?;
    let size = kind.size();
    if at.saturating_add(size) > n {
        return vm.range_error("the place is outside the view");
    }
    let v = view(vm, o);
    let from = v.offset + at;
    let mut b = [0; 8];
    b[..size].copy_from_slice(&buffer(vm, v.buffer).bytes[from..from + size]);
    if !little {
        b[..size].reverse();
    }
    Ok(kind.read(vm, &b))
}

fn write(vm: &mut Vm, a: &Args, kind: Elem) -> Res<Value> {
    let o = this_view(vm, a)?;
    let at = vm.arg(a, 0);
    let at = vm.to_index(at)?;
    let v = vm.arg(a, 1);
    let mut b = kind.write(vm, v)?;
    let little = vm.to_bool(vm.arg(a, 2));
    let n = in_bounds(vm, o)?;
    let size = kind.size();
    if at.saturating_add(size) > n {
        return vm.range_error("the place is outside the view");
    }
    if !little {
        b[..size].reverse();
    }
    let v = view(vm, o);
    let (from, target) = (v.offset + at, v.buffer);
    buffer_mut(vm, target).bytes[from..from + size].copy_from_slice(&b[..size]);
    Ok(Value::UNDEFINED)
}

pub(crate) const VIEW_PROTO: &[Item] = &[
    constructor(|i| i.view_ctor),
    getter("buffer", "get buffer", |vm, a| {
        let o = this_view(vm, a)?;
        Ok(Value::obj(view(vm, o).buffer))
    }),
    getter("byteLength", "get byteLength", |vm, a| {
        let o = this_view(vm, a)?;
        Ok(Value::num(length(vm, o).unwrap_or(0) as f64))
    }),
    getter("byteOffset", "get byteOffset", |vm, a| {
        let o = this_view(vm, a)?;
        let at = length(vm, o).map_or(0, |_| view(vm, o).offset);
        Ok(Value::num(at as f64))
    }),
    m("getBigInt64", 1, |vm, a| read(vm, a, Elem::Big64)),
    m("getBigUint64", 1, |vm, a| read(vm, a, Elem::BigU64)),
    m("getFloat16", 1, |vm, a| read(vm, a, Elem::F16)),
    m("getFloat32", 1, |vm, a| read(vm, a, Elem::F32)),
    m("getFloat64", 1, |vm, a| read(vm, a, Elem::F64)),
    m("getInt8", 1, |vm, a| read(vm, a, Elem::I8)),
    m("getInt16", 1, |vm, a| read(vm, a, Elem::I16)),
    m("getInt32", 1, |vm, a| read(vm, a, Elem::I32)),
    m("getUint8", 1, |vm, a| read(vm, a, Elem::U8)),
    m("getUint16", 1, |vm, a| read(vm, a, Elem::U16)),
    m("getUint32", 1, |vm, a| read(vm, a, Elem::U32)),
    m("setBigInt64", 2, |vm, a| write(vm, a, Elem::Big64)),
    m("setBigUint64", 2, |vm, a| write(vm, a, Elem::BigU64)),
    m("setFloat16", 2, |vm, a| write(vm, a, Elem::F16)),
    m("setFloat32", 2, |vm, a| write(vm, a, Elem::F32)),
    m("setFloat64", 2, |vm, a| write(vm, a, Elem::F64)),
    m("setInt8", 2, |vm, a| write(vm, a, Elem::I8)),
    m("setInt16", 2, |vm, a| write(vm, a, Elem::I16)),
    m("setInt32", 2, |vm, a| write(vm, a, Elem::I32)),
    m("setUint8", 2, |vm, a| write(vm, a, Elem::U8)),
    m("setUint16", 2, |vm, a| write(vm, a, Elem::U16)),
    m("setUint32", 2, |vm, a| write(vm, a, Elem::U32)),
    tag("DataView"),
];

/// Used when a number is wanted as it would be stored.
pub(crate) fn number_for(vm: &mut Vm, kind: Elem, v: Value) -> Res<Value> {
    if kind.is_big() {
        return super::bigint::to_bigint(vm, v).map(Value::big);
    }
    let v = vm.to_primitive(v, Hint::Number)?;
    Ok(Value::num(vm.to_number(v)?))
}
