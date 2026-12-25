(function (fang) {
"use strict";
function decode(text) {
    text = text.replaceAll("+", " ");
    if (!text.includes("%")) return text;
    const bytes = [];
    const from = new TextEncoder().encode(text);
    for (let n = 0; n < from.length; n++) {
        const code = from[n] == 37 && n + 2 < from.length
            ? String.fromCharCode(from[n + 1], from[n + 2]) : "";
        if (/^[0-9a-f]{2}$/i.test(code)) { bytes.push(parseInt(code, 16)); n += 2; }
        else bytes.push(from[n]);
    }
    return new TextDecoder("utf-8", { ignoreBOM: true }).decode(new Uint8Array(bytes));
}
function encode(text) {
    let out = "";
    for (const byte of new TextEncoder().encode(text)) {
        const sign = String.fromCharCode(byte);
        if (/[*\-._0-9A-Za-z]/.test(sign)) out += sign;
        else if (byte == 32) out += "+";
        else out += "%" + (byte < 16 ? "0" : "") + byte.toString(16).toUpperCase();
    }
    return out;
}
const read = text => text.split("&").filter(Boolean).map(part => {
    const at = part.indexOf("=");
    return at < 0 ? [decode(part), ""] : [decode(part.slice(0, at)), decode(part.slice(at + 1))];
});
const need = (args, count) => {
    if (args.length < count) throw new TypeError(count + " arguments are needed");
};

// Forms can have files, and everything else is text.
function held(own, value, name) {
    if (!(own instanceof FormData) || typeof value != "object" || value === null) {
        return String(value);
    }
    const { Blob, File } = fang.use("fang:blob");
    if (!(value instanceof Blob)) return String(value);
    if (value instanceof File && name === undefined) return value;
    return new File([value], name ?? "blob", { type: value.type });
}

// What lists of names and values have in common.
class Pairs {
    #list = [];
    #changed = null;
    static list(own) { return own.#list; }
    static fill(own, list, changed) {
        own.#list = list;
        if (changed) own.#changed = changed;
    }
    static change(own, list) { own.#list = list; own.#changed?.(); }
}
const { list, fill, change } = Pairs;
const shared = {
    append(name, value) {
        need(arguments, 2);
        change(this, [...list(this), [String(name), held(this, value, arguments[2])]]);
    },
    delete(name, value) {
        need(arguments, 1);
        change(this, list(this).filter(([own, v]) => own != name
            || value !== undefined && v != value));
    },
    get(name) { need(arguments, 1); return list(this).find(([own]) => own == name)?.[1] ?? null; },
    getAll(name) {
        need(arguments, 1);
        return list(this).filter(([own]) => own == name).map(([, value]) => value);
    },
    has(name, value) {
        need(arguments, 1);
        return list(this).some(([own, v]) => own == name && (value === undefined || v == value));
    },
    set(name, value) {
        need(arguments, 2);
        name = String(name);
        value = held(this, value, arguments[2]);
        let done = false;
        const made = list(this).filter(pair => {
            if (pair[0] != name) return true;
            if (done) return false;
            return done = true;
        }).map(pair => pair[0] == name ? [name, value] : pair);
        change(this, done ? made : [...made, [name, value]]);
    },
    forEach(f, self) { for (const [name, value] of list(this)) f.call(self, value, name, this); },
    *entries() { for (let n = 0; n < list(this).length; n++) yield [...list(this)[n]]; },
    *keys() { for (let n = 0; n < list(this).length; n++) yield list(this)[n][0]; },
    *values() { for (let n = 0; n < list(this).length; n++) yield list(this)[n][1]; },
};
class URLSearchParams extends Pairs {
    constructor(from = "") {
        super();
        let pairs;
        if (typeof from == "object" && from !== null) {
            if (from[Symbol.iterator]) {
                pairs = Array.from(from, pair => {
                    pair = Array.from(pair);
                    if (pair.length != 2) throw new TypeError("a pair has two parts");
                    return pair.map(String);
                });
            } else {
                pairs = Object.keys(from).map(name => [name, String(from[name])]);
            }
        } else {
            from = String(from);
            pairs = read(from[0] == "?" ? from.slice(1) : from);
        }
        fill(this, pairs);
    }
    get size() { return list(this).length; }
    sort() {
        change(this, [...list(this)].sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0));
    }
    toString() {
        return list(this).map(([name, value]) => encode(name) + "=" + encode(value)).join("&");
    }
}
class FormData extends Pairs {
    constructor(form, button) {
        super();
        if (form === undefined) return;
        if (!(form instanceof HTMLFormElement)) throw new TypeError("this is not a form");
        const flat = fang.entries(form, button), pairs = [];
        for (let n = 0; n < flat.length; n += 2) {
            const name = flat[n], value = flat[n + 1];
            if (typeof value == "string") {
                pairs.push([name, value]);
            } else if (value.length) {
                for (const file of value) pairs.push([name, file]);
            } else {
                const { File } = fang.use("fang:blob");
                pairs.push([name, new File([], "", { type: "application/octet-stream" })]);
            }
        }
        fill(this, pairs);
        form.dispatchEvent(new FormDataEvent("formdata", { bubbles: true, formData: this }));
    }
}
for (const type of [URLSearchParams, FormData]) {
    Object.setPrototypeOf(type, Function.prototype);
    for (const name of Object.keys(shared)) {
        Object.defineProperty(type.prototype, name,
            { value: shared[name], writable: true, configurable: true, enumerable: true });
    }
    Object.defineProperty(type.prototype, Symbol.iterator,
        { value: shared.entries, writable: true, configurable: true });
    Object.defineProperty(type.prototype, Symbol.toStringTag,
        { value: type.name, configurable: true });
}
Object.setPrototypeOf(URLSearchParams, Pairs);
Object.setPrototypeOf(FormData, Pairs);

class URL {
    #href; #params;
    constructor(text, base) {
        need(arguments, 1);
        const href = fang.url(String(text), base === undefined ? undefined : String(base));
        if (href === null) throw new TypeError("Invalid URL");
        this.#href = href;
    }
    static canParse(text, base) {
        return fang.url(String(text), base === undefined ? undefined : String(base)) !== null;
    }
    static parse(text, base) { return URL.canParse(text, base) ? new URL(text, base) : null; }
    static part(url, name) { return fang.urlPart(url.#href, name); }
    static put(url, name, text) {
        url.#href = fang.setUrlPart(url.#href, name, String(text));
        if (name == "search" && url.#params) fill(url.#params, read(url.search.slice(1)));
    }
    get href() { return this.#href; }
    set href(text) {
        const href = fang.url(String(text));
        if (href === null) throw new TypeError("Invalid URL");
        this.#href = href;
        if (this.#params) fill(this.#params, read(this.search.slice(1)));
    }
    get searchParams() {
        if (!this.#params) {
            this.#params = new URLSearchParams(this.search);
            fill(this.#params, list(this.#params), () => {
                this.#href = fang.setUrlPart(this.#href, "search", this.#params.toString());
            });
        }
        return this.#params;
    }
    static createObjectURL(blob) { return fang.use("fang:blob").createObjectURL(blob); }
    static revokeObjectURL(url) { fang.use("fang:blob").revokeObjectURL(url); }
    toString() { return this.#href; }
    toJSON() { return this.#href; }
}
const { part, put } = URL;
delete URL.part;
delete URL.put;
for (const name of ["protocol", "username", "password", "host", "hostname", "port", "pathname",
    "search", "hash"]) {
    Object.defineProperty(URL.prototype, name, {
        get() { return part(this, name); },
        set(text) { put(this, name, text); },
        configurable: true, enumerable: true,
    });
}
Object.defineProperty(URL.prototype, "origin",
    { get() { return part(this, "origin"); }, configurable: true, enumerable: true });
Object.defineProperty(URL.prototype, Symbol.toStringTag, { value: "URL", configurable: true });
return { URL, URLSearchParams, FormData, list };
})
