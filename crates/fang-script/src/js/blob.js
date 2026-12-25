(function (fang) {
"use strict";
const { handler, DOMException } = fang.use("fang:misc");

// The content of a blob is a list of byte arrays, and of files that the person chose, as
// `{ number, start, size }`. Those are only read when a script wants to see them.
class Blob {
    #parts = []; #size = 0; #type = "";
    constructor(list = [], options = {}) {
        if (typeof list != "object" || !list[Symbol.iterator]) {
            throw new TypeError("parameter 1 is not a list");
        }
        const type = String(options?.type ?? "");
        this.#type = /^[\x20-\x7e]*$/.test(type) ? type.toLowerCase() : "";
        for (let part of list) {
            if (part instanceof Blob) {
                this.#parts.push(...part.#parts);
                this.#size += part.#size;
                continue;
            }
            if (part instanceof ArrayBuffer) part = new Uint8Array(part.slice(0));
            else if (ArrayBuffer.isView(part)) {
                part = new Uint8Array(part.buffer.slice(part.byteOffset,
                    part.byteOffset + part.byteLength));
            } else {
                part = String(part);
                if (options?.endings == "native") part = part.replace(/\r?\n/g, "\r\n");
                part = new Uint8Array(fang.encode(part));
            }
            this.#parts.push(part);
            this.#size += part.length;
        }
    }
    get size() { return this.#size; }
    get type() { return this.#type; }
    static parts(blob) { return blob.#parts; }
    // A blob around content that nobody else changes.
    static around(parts, size, type) {
        const blob = new Blob();
        blob.#parts = parts;
        blob.#size = size;
        blob.#type = type;
        return blob;
    }
    static fill(blob, parts, size) { blob.#parts = parts; blob.#size = size; }
    slice(from = 0, to = this.#size, type = "") {
        const size = this.#size;
        const place = at => (at = Math.trunc(Number(at)) || 0,
            at < 0 ? Math.max(size + at, 0) : Math.min(at, size));
        from = place(from);
        to = Math.max(place(to), from);
        const parts = [];
        let start = 0;
        for (const part of this.#parts) {
            const length = part.length ?? part.size;
            const first = Math.max(from - start, 0), last = Math.min(to - start, length);
            if (first < last) {
                parts.push(part.length === undefined
                    ? { number: part.number, start: part.start + first, size: last - first }
                    : part.subarray(first, last));
            }
            start += length;
        }
        return around(parts, to - from, String(type).toLowerCase());
    }
    arrayBuffer() { return read(this).then(fang.join); }
    bytes() { return this.arrayBuffer().then(buffer => new Uint8Array(buffer)); }
    text() { return read(this).then(list => fang.text(list, "")); }
    stream() {
        const blob = this;
        const { ReadableStream } = fang.use("fang:stream");
        return new ReadableStream({
            async start(to) {
                const bytes = new Uint8Array(fang.join(await read(blob)));
                if (bytes.length) to.enqueue(bytes);
                to.close();
            },
        });
    }
}
const { parts, around, fill } = Blob;
for (const name of ["parts", "around", "fill"]) delete Blob[name];
Object.defineProperty(Blob.prototype, Symbol.toStringTag, { value: "Blob", configurable: true });

// The bytes of a blob, as a promise.
async function read(blob) {
    const list = [];
    for (const part of parts(blob)) {
        if (part.length !== undefined) list.push(part);
        else list.push(...await fang.use("fang:net").readFile(part));
    }
    return list;
}

class File extends Blob {
    #name; #changed;
    constructor(list, name, options = {}) {
        if (arguments.length < 2) throw new TypeError("2 arguments are needed");
        super(list, options);
        this.#name = String(name);
        this.#changed = options?.lastModified === undefined
            ? Date.now() : Math.trunc(options.lastModified);
    }
    get name() { return this.#name; }
    get lastModified() { return this.#changed; }
    get lastModifiedDate() { return new Date(this.#changed); }
    get webkitRelativePath() { return ""; }
}
Object.defineProperty(File.prototype, Symbol.toStringTag, { value: "File", configurable: true });
const kinds = { jpg: "image/jpeg", jpeg: "image/jpeg", png: "image/png", gif: "image/gif",
    webp: "image/webp", avif: "image/avif", svg: "image/svg+xml", bmp: "image/bmp",
    mp4: "video/mp4", webm: "video/webm", mp3: "audio/mpeg", ogg: "audio/ogg", wav: "audio/wav",
    pdf: "application/pdf", zip: "application/zip", json: "application/json",
    txt: "text/plain", csv: "text/csv", html: "text/html", htm: "text/html", xml: "text/xml" };

class FileList {
    constructor(list) { for (const file of list) this[this.length++] = file; }
    item(at) { return this[at] ?? null; }
    *[Symbol.iterator]() { for (let n = 0; n < this.length; n++) yield this[n]; }
}
Object.defineProperty(FileList.prototype, "length", { value: 0, writable: true });
// The files of a field, from number, name and size of each one.
function chosen(flat) {
    const files = [];
    for (let n = 0; n < flat.length; n += 3) {
        const name = flat[n + 1], size = flat[n + 2];
        const type = kinds[name.split(".").pop().toLowerCase()] ?? "";
        const file = new File([], name, { type, lastModified: 0 });
        fill(file, size ? [{ number: flat[n], start: 0, size }] : [], size);
        files.push(file);
    }
    return new FileList(files);
}

const letters = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
function base64(bytes) {
    const out = [];
    for (let n = 0; n < bytes.length; n += 3) {
        const all = bytes[n] << 16 | bytes[n + 1] << 8 | bytes[n + 2];
        out.push(letters[all >> 18] + letters[all >> 12 & 63]
            + (n + 1 < bytes.length ? letters[all >> 6 & 63] : "=")
            + (n + 2 < bytes.length ? letters[all & 63] : "="));
    }
    return out.join("");
}
class FileReader extends EventTarget {
    static EMPTY = 0;
    static LOADING = 1;
    static DONE = 2;
    #state = 0; #result = null; #error = null; #turn = 0;
    get EMPTY() { return 0; }
    get LOADING() { return 1; }
    get DONE() { return 2; }
    get readyState() { return this.#state; }
    get result() { return this.#result; }
    get error() { return this.#error; }
    #tell(name, size = 0) {
        this.dispatchEvent(new ProgressEvent(name,
            { lengthComputable: true, loaded: size, total: size }));
    }
    #read(blob, make) {
        if (!(blob instanceof Blob)) throw new TypeError("parameter 1 is not a Blob");
        if (this.#state == 1) {
            throw new DOMException("The reader is already busy", "InvalidStateError");
        }
        this.#state = 1;
        this.#result = this.#error = null;
        const turn = ++this.#turn;
        const end = (name, result, error) => {
            if (turn != this.#turn) return;
            this.#state = 2;
            this.#result = result;
            this.#error = error;
            if (!error) this.#tell("progress", blob.size);
            this.#tell(name, blob.size);
            if (this.#state != 1) this.#tell("loadend", blob.size);
        };
        fang.soon(() => { if (turn == this.#turn) this.#tell("loadstart"); });
        read(blob).then(list => fang.soon(() => end("load", make(list), null)),
            () => fang.soon(() => end("error", null,
                new DOMException("The file cannot be read", "NotReadableError"))));
    }
    readAsArrayBuffer(blob) { this.#read(blob, fang.join); }
    readAsText(blob, label) {
        this.#read(blob, list => fang.text(list, label ? "charset=" + label : ""));
    }
    readAsBinaryString(blob) {
        this.#read(blob, list => fang.text(list, "bytes"));
    }
    readAsDataURL(blob) {
        this.#read(blob, list => "data:" + (blob.type || "application/octet-stream")
            + ";base64," + base64(new Uint8Array(fang.join(list))));
    }
    abort() {
        this.#turn++;
        if (this.#state != 1) return;
        this.#state = 2;
        this.#result = null;
        this.#error = new DOMException("The reader was stopped", "AbortError");
        this.#tell("abort");
        this.#tell("loadend");
    }
}
for (const name of ["loadstart", "progress", "load", "abort", "error", "loadend"]) {
    handler(FileReader, name);
}

let count = 0;
function createObjectURL(blob) {
    if (!(blob instanceof Blob)) throw new TypeError("parameter 1 is not a Blob");
    const url = "blob:" + location.origin + "/" + crypto.randomUUID();
    if (++count > 20000) throw new RangeError("too many addresses");
    if (parts(blob).every(part => part.length !== undefined)) {
        fang.share(url, parts(blob), blob.type);
    } else {
        read(blob).then(list => fang.share(url, list, blob.type));
    }
    return url;
}
function revokeObjectURL(url) { fang.share(String(url), null, ""); }

return { Blob, File, FileList, FileReader, parts, around, chosen, createObjectURL,
    revokeObjectURL };
})
