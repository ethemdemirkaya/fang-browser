(function (fang) {
"use strict";
const codes = { IndexSizeError: 1, HierarchyRequestError: 3, WrongDocumentError: 4,
    InvalidCharacterError: 5, NoModificationAllowedError: 7, NotFoundError: 8,
    NotSupportedError: 9, InUseAttributeError: 10, InvalidStateError: 11, SyntaxError: 12,
    InvalidModificationError: 13, NamespaceError: 14, InvalidAccessError: 15,
    TypeMismatchError: 17, SecurityError: 18, NetworkError: 19, AbortError: 20,
    URLMismatchError: 21, QuotaExceededError: 22, TimeoutError: 23, InvalidNodeTypeError: 24,
    DataCloneError: 25 };
const names = new WeakMap();
class DOMException {
    constructor(message = "", name = "Error") {
        const error = new Error(String(message));
        Object.setPrototypeOf(error, new.target.prototype);
        names.set(error, String(name));
        return error;
    }
    get name() { return names.get(this) || "Error"; }
    get code() { return codes[this.name] || 0; }
}
Object.setPrototypeOf(DOMException.prototype, Error.prototype);
Object.defineProperty(DOMException.prototype, Symbol.toStringTag,
    { value: "DOMException", configurable: true });
for (const name in codes) {
    const value = codes[name];
    const own = name.replace(/Error$/, "").replace(/([a-z])([A-Z])/g, "$1_$2").toUpperCase()
        .replace("IN_USE", "INUSE").replace("INDEX_SIZE", "INDEX_SIZE") + "_ERR";
    for (const to of [DOMException, DOMException.prototype]) {
        Object.defineProperty(to, own, { value, enumerable: true });
    }
}

// A property such as `onabort` that is a listener too.
function handler(type, name) {
    const known = new WeakMap();
    Object.defineProperty(type.prototype, "on" + name, {
        get() { return known.get(this)?.f ?? null; },
        set(f) {
            let own = known.get(this);
            if (!own) {
                own = { f: null };
                known.set(this, own);
                const target = this;
                target.addEventListener(name, event => {
                    if (typeof own.f == "function") return own.f.call(target, event);
                });
            }
            own.f = typeof f == "function" ? f : null;
        },
        configurable: true, enumerable: true,
    });
}

const token = {};
const signals = new WeakMap();
class AbortSignal extends EventTarget {
    constructor(own) {
        if (own !== token) throw new TypeError("Illegal constructor");
        super();
        signals.set(this, { aborted: false, reason: undefined, next: [] });
    }
    get aborted() { return signals.get(this).aborted; }
    get reason() { return signals.get(this).reason; }
    throwIfAborted() { if (this.aborted) throw this.reason; }
    static abort(reason) {
        const signal = new AbortSignal(token);
        abort(signal, reason);
        return signal;
    }
    static timeout(time) {
        const signal = new AbortSignal(token);
        setTimeout(() => abort(signal, new DOMException("The time is over", "TimeoutError")), time);
        return signal;
    }
    static any(list) {
        const signal = new AbortSignal(token);
        for (const other of list) {
            if (other.aborted) { abort(signal, other.reason); return signal; }
        }
        for (const other of list) signals.get(other).next.push(signal);
        return signal;
    }
}
handler(AbortSignal, "abort");
function abort(signal, reason) {
    const own = signals.get(signal);
    if (own.aborted) return;
    own.aborted = true;
    own.reason = reason === undefined
        ? new DOMException("The operation was aborted", "AbortError") : reason;
    signal.dispatchEvent(new Event("abort"));
    for (const next of own.next) abort(next, own.reason);
}
class AbortController {
    #signal = new AbortSignal(token);
    get signal() { return this.#signal; }
    abort(reason) { abort(this.#signal, reason); }
}

function clone(value, seen) {
    if (typeof value == "function" || typeof value == "symbol") {
        throw new DOMException(String(value) + " cannot be cloned", "DataCloneError");
    }
    if (typeof value != "object" || value === null) return value;
    if (seen.has(value)) return seen.get(value);
    const keep = made => { seen.set(value, made); return made; };
    if (value instanceof Date) return keep(new Date(value.getTime()));
    if (value instanceof RegExp) return keep(new RegExp(value.source, value.flags));
    if (value instanceof ArrayBuffer) return keep(value.slice(0));
    if (ArrayBuffer.isView(value)) {
        const buffer = clone(value.buffer, seen);
        const size = value instanceof DataView ? value.byteLength : value.length;
        return keep(new value.constructor(buffer, value.byteOffset, size));
    }
    if (value instanceof Boolean || value instanceof Number || value instanceof String) {
        return keep(Object(value.valueOf()));
    }
    if (value instanceof Map) {
        const made = keep(new Map());
        for (const [k, v] of [...value]) made.set(clone(k, seen), clone(v, seen));
        return made;
    }
    if (value instanceof Set) {
        const made = keep(new Set());
        for (const v of [...value]) made.add(clone(v, seen));
        return made;
    }
    if (value instanceof Error) {
        const made = keep(new Error(value.message));
        if (value.name != "Error") made.name = value.name;
        return made;
    }
    if (value instanceof EventTarget || value instanceof WeakMap || value instanceof WeakSet
        || value instanceof Promise) {
        throw new DOMException("The object cannot be cloned", "DataCloneError");
    }
    const made = keep(Array.isArray(value) ? new Array(value.length) : {});
    for (const key of Object.keys(value)) made[key] = clone(value[key], seen);
    return made;
}
function structuredClone(value) { return clone(value, new Map()); }

const ports = new WeakMap();
class MessagePort extends EventTarget {
    constructor(own) {
        if (own !== token) throw new TypeError("Illegal constructor");
        super();
        ports.set(this, { other: null, open: false, waiting: [], f: null });
    }
    postMessage(data) {
        const other = ports.get(this).other;
        if (!other) return;
        const copy = structuredClone(data);
        const own = ports.get(other);
        if (own.open) deliver(other, copy); else own.waiting.push(copy);
    }
    start() {
        const own = ports.get(this);
        if (own.open) return;
        own.open = true;
        for (const data of own.waiting.splice(0)) deliver(this, data);
    }
    close() {
        const own = ports.get(this);
        if (own.other) ports.get(own.other).other = null;
        own.other = null;
    }
    get onmessage() { return ports.get(this).f; }
    set onmessage(f) {
        const own = ports.get(this);
        if (!own.set) {
            own.set = true;
            this.addEventListener("message", event => own.f?.call(this, event));
        }
        own.f = typeof f == "function" ? f : null;
        this.start();
    }
}
function deliver(port, data) {
    fang.soon(() => port.dispatchEvent(new MessageEvent("message", { data })));
}
class MessageChannel {
    constructor() {
        this.port1 = new MessagePort(token);
        this.port2 = new MessagePort(token);
        ports.get(this.port1).other = this.port2;
        ports.get(this.port2).other = this.port1;
    }
}
// Only for the window itself, because there are no frames yet.
function postMessage(data, options) {
    const target = typeof options == "string" ? options : options?.targetOrigin ?? "/";
    const copy = structuredClone(data);
    if (target != "*" && target != "/" && fang.url(target) != location.origin + "/") return;
    fang.soon(() => dispatchEvent(new MessageEvent("message",
        { data: copy, origin: location.origin, source: window })));
}

class TextEncoder {
    get encoding() { return "utf-8"; }
    encode(text = "") { return new Uint8Array(fang.encode(String(text))); }
    encodeInto(text, out) {
        text = String(text);
        let read = 0, at = 0;
        while (read < text.length) {
            let c = text.codePointAt(read);
            const units = c > 0xFFFF ? 2 : 1;
            if (c >= 0xD800 && c < 0xE000) c = 0xFFFD;
            const size = c < 0x80 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4;
            if (at + size > out.length) break;
            if (size == 1) {
                out[at++] = c;
            } else {
                out[at++] = [0, 0, 0xC0, 0xE0, 0xF0][size] | c >> 6 * (size - 1);
                for (let n = size - 2; n >= 0; n--) out[at++] = 0x80 | c >> 6 * n & 63;
            }
            read += units;
        }
        return { read, written: at };
    }
}
class TextDecoder {
    #kind; #fatal; #keep; #rest = []; #first = true;
    constructor(label = "utf-8", options = {}) {
        this.#kind = fang.encoding(String(label).trim());
        if (this.#kind === null) {
            throw new RangeError("The encoding '" + label + "' is not supported");
        }
        this.#fatal = Boolean(options?.fatal);
        this.#keep = Boolean(options?.ignoreBOM);
    }
    get encoding() { return this.#kind; }
    get fatal() { return this.#fatal; }
    get ignoreBOM() { return this.#keep; }
    decode(input, options) {
        const more = Boolean(options?.stream);
        let bytes = input === undefined ? new Uint8Array(0)
            : ArrayBuffer.isView(input)
                ? new Uint8Array(input.buffer, input.byteOffset, input.byteLength)
                : new Uint8Array(input);
        if (this.#rest.length) bytes = new Uint8Array(fang.join([new Uint8Array(this.#rest), bytes]));
        // The start of a sign at the end waits for the rest.
        let end = bytes.length;
        if (more && this.#kind.startsWith("utf-16")) end -= end % 2;
        if (more && this.#kind == "utf-8") {
            for (let n = 1; n < 4 && n <= bytes.length; n++) {
                const byte = bytes[bytes.length - n];
                if (byte < 0x80) break;
                if (byte < 0xC0) continue;
                if (n < (byte < 0xE0 ? 2 : byte < 0xF0 ? 3 : 4)) end -= n;
                break;
            }
        }
        this.#rest = Array.from(bytes.subarray(end));
        const text = fang.text([bytes.subarray(0, end)], "raw;charset=" + this.#kind, this.#fatal);
        if (text === null) {
            this.#rest = [];
            this.#first = true;
            throw new TypeError("The data is not valid");
        }
        const first = this.#first;
        this.#first = !more || first && !text;
        return first && !this.#keep && text[0] == "\uFEFF" ? text.slice(1) : text;
    }
}

const lists = new Set();
const queries = new WeakMap();
class MediaQueryList extends EventTarget {
    constructor(own, query) {
        if (own !== token) throw new TypeError("Illegal constructor");
        super();
        queries.set(this, { query, matches: fang.media(query) });
    }
    get media() { return queries.get(this).query; }
    get matches() { return fang.media(this.media); }
    addListener(f) { this.addEventListener("change", f); }
    removeListener(f) { this.removeEventListener("change", f); }
    addEventListener(name, ...rest) {
        // Only those that somebody listens to have to be kept.
        if (name == "change") lists.add(this);
        super.addEventListener(name, ...rest);
    }
}
handler(MediaQueryList, "change");
let resized = false;
function matchMedia(query) {
    if (!resized) {
        resized = true;
        addEventListener("resize", () => {
            for (const list of lists) {
                const own = queries.get(list);
                if (own.matches == list.matches) continue;
                own.matches = list.matches;
                list.dispatchEvent(new MediaQueryListEvent("change",
                    { matches: own.matches, media: own.query }));
            }
        });
    }
    return new MediaQueryList(token, String(query));
}

const start = Date.now() - fang.now();
const marks = [];
const performance = {
    now() { return fang.now(); },
    timeOrigin: start,
    timing: { navigationStart: start, fetchStart: start, requestStart: start,
        responseStart: start, responseEnd: start, domLoading: start, domInteractive: start,
        domContentLoadedEventStart: start, domContentLoadedEventEnd: start, domComplete: start,
        loadEventStart: start, loadEventEnd: start },
    navigation: { type: 0, redirectCount: 0 },
    mark(name, options) {
        const entry = { name: String(name), entryType: "mark",
            startTime: options?.startTime ?? fang.now(), duration: 0,
            detail: options?.detail ?? null };
        if (marks.length < 10000) marks.push(entry);
        return entry;
    },
    measure(name, from, to) {
        if (from && typeof from == "object") ({ start: from, end: to } = from);
        const at = (own, normal) => typeof own == "number" ? own
            : own === undefined ? normal
            : marks.findLast(entry => entry.name == own)?.startTime ?? normal;
        const startTime = at(from, 0);
        const entry = { name: String(name), entryType: "measure", startTime,
            duration: at(to, fang.now()) - startTime, detail: null };
        if (marks.length < 10000) marks.push(entry);
        return entry;
    },
    clearMarks(name) { remove("mark", name); },
    clearMeasures(name) { remove("measure", name); },
    clearResourceTimings() {},
    setResourceTimingBufferSize() {},
    getEntries() { return marks.slice(); },
    getEntriesByType(type) { return marks.filter(entry => entry.entryType == type); },
    getEntriesByName(name) { return marks.filter(entry => entry.name == name); },
    toJSON() { return { timeOrigin: start }; },
};
function remove(type, name) {
    for (let n = marks.length - 1; n >= 0; n--) {
        const entry = marks[n];
        if (entry.entryType == type && (name === undefined || entry.name == name)) {
            marks.splice(n, 1);
        }
    }
}

const CSS = {
    escape(text) {
        text = String(text);
        let out = "";
        for (let n = 0; n < text.length; n++) {
            const sign = text[n], code = text.charCodeAt(n);
            const digit = sign >= "0" && sign <= "9";
            if (code == 0) {
                out += "\uFFFD";
            } else if (code < 32 || code == 127
                || digit && (n == 0 || n == 1 && text[0] == "-")) {
                out += "\\" + code.toString(16) + " ";
            } else if (sign == "-" && text.length == 1) {
                out += "\\-";
            } else if (code >= 128 || /[-\w]/.test(sign)) {
                out += sign;
            } else {
                out += "\\" + sign;
            }
        }
        return out;
    },
    supports(name, value) {
        if (value !== undefined) return fang.knows(String(name).trim().toLowerCase());
        const parts = [...String(name).matchAll(/\(\s*([-\w]+)\s*:/g)];
        const picked = /selector\((.*)\)/.exec(name);
        if (picked) return fang.selects(picked[1]);
        return parts.length > 0 && parts.every(part => fang.knows(part[1].toLowerCase()));
    },
};

function requestIdleCallback(f, options) {
    return setTimeout(() => {
        const end = fang.now() + 30;
        f({ didTimeout: false, timeRemaining: () => Math.max(0, end - fang.now()) });
    }, 1);
}
function cancelIdleCallback(id) { clearTimeout(id); }

const all = {
    ready: null, status: "loaded", size: 0,
    load() { return Promise.resolve([]); },
    check() { return true; },
    add() { return this; }, delete() { return false; }, clear() {}, forEach() {},
    addEventListener() {}, removeEventListener() {},
};
all.ready = Promise.resolve(all);
function fonts() { return all; }

return { handler, DOMException, AbortController, AbortSignal, MessageChannel, MessagePort, TextEncoder,
    TextDecoder, structuredClone, matchMedia, MediaQueryList, performance, CSS,
    requestIdleCallback, cancelIdleCallback, postMessage, fonts };
})
