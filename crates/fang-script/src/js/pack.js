(function (fang) {
"use strict";
const { DOMException } = fang.use("fang:misc");
// Values as text, for the history. What JSON cannot hold is an array that starts with a number:
// 0 undefined, 1 a number, 2 a bigint, 3 an object, by its place in the list.
function pack(value) {
    const nodes = [], seen = new Map();
    const bytes = buffer => fang.text([buffer], "bytes");
    const put = value => {
        switch (typeof value) {
            case "string": case "boolean": return value;
            case "undefined": return [0];
            case "bigint": return [2, String(value)];
            case "number": return Object.is(value, -0) ? [1, "-0"]
                : Number.isFinite(value) ? value : [1, String(value)];
            case "function": case "symbol":
                throw new DOMException(String(value) + " cannot be cloned", "DataCloneError");
        }
        if (value === null) return null;
        if (seen.has(value)) return [3, seen.get(value)];
        const at = nodes.length;
        seen.set(value, at);
        nodes.push(null);
        nodes[at] = node(value);
        return [3, at];
    };
    const node = value => {
        if (Array.isArray(value)) return ["a", Array.from(value, put)];
        if (value instanceof Date) return ["d", put(value.getTime())];
        if (value instanceof RegExp) return ["r", value.source, value.flags];
        if (value instanceof Map) return ["m", [...value].map(([k, v]) => [put(k), put(v)])];
        if (value instanceof Set) return ["s", [...value].map(put)];
        if (value instanceof ArrayBuffer) return ["b", bytes(value)];
        if (ArrayBuffer.isView(value)) {
            const size = value instanceof DataView ? value.byteLength : value.length;
            return ["v", value.constructor.name, put(value.buffer), value.byteOffset, size];
        }
        if (value instanceof Boolean || value instanceof Number || value instanceof String) {
            return ["p", put(value.valueOf())];
        }
        if (value instanceof Error) return ["e", String(value.name), String(value.message)];
        const { Blob } = fang.use("fang:blob");
        if (value instanceof EventTarget || value instanceof WeakMap || value instanceof WeakSet
            || value instanceof Promise || value instanceof Blob) {
            throw new DOMException("The object cannot be cloned", "DataCloneError");
        }
        return ["o", Object.keys(value).map(name => [name, put(value[name])])];
    };
    return JSON.stringify([put(value), nodes]);
}
const views = { Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array,
    Uint32Array, Float32Array, Float64Array, BigInt64Array, BigUint64Array, DataView };
const errors = { EvalError, RangeError, ReferenceError, SyntaxError, TypeError, URIError };
function unpack(text) {
    const [first, nodes] = JSON.parse(text), made = [];
    const get = value => {
        if (!Array.isArray(value)) return value;
        const [kind, own] = value;
        return kind == 0 ? undefined : kind == 1 ? Number(own) : kind == 2 ? BigInt(own)
            : own in made ? made[own] : make(own);
    };
    const make = at => {
        const [kind, own, more, start, size] = nodes[at];
        const keep = value => made[at] = value;
        switch (kind) {
            case "a": {
                const list = keep([]);
                for (const value of own) list.push(get(value));
                return list;
            }
            case "d": return keep(new Date(get(own)));
            case "r": return keep(new RegExp(own, more));
            case "m": {
                const map = keep(new Map());
                for (const [k, v] of own) map.set(get(k), get(v));
                return map;
            }
            case "s": {
                const set = keep(new Set());
                for (const value of own) set.add(get(value));
                return set;
            }
            case "b": return keep(Uint8Array.from(own, c => c.charCodeAt(0)).buffer);
            case "v": return keep(new views[own](get(more), start, size));
            case "p": return keep(Object(get(own)));
            case "e": return keep(new (errors[own] ?? Error)(more));
        }
        const object = keep({});
        for (const [name, value] of own) {
            Object.defineProperty(object, name, { value: get(value), writable: true,
                enumerable: true, configurable: true });
        }
        return object;
    };
    return get(first);
}
return { pack, unpack };
})
