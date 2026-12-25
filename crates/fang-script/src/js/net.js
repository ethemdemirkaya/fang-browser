(function (fang) {
"use strict";
const { handler, DOMException, AbortSignal } = fang.use("fang:misc");
const { URLSearchParams, FormData, list: pairsOf } = fang.use("fang:url");
const { Blob, File, parts, around } = fang.use("fang:blob");
const { ReadableStream } = fang.use("fang:stream");

// Requests that wait for news, by number.
const running = new Map();
fang.hear((id, kind, ...news) => {
    const own = running.get(id);
    if (!own) return;
    if (kind == 2) running.delete(id);
    [own.head, own.piece, own.end][kind]?.(...news);
});
function send(ask, own) {
    const id = fang.send(ask.method, ask.url, ask.headers, ask.body, ask.mode, ask.credentials,
        ask.redirect, ask.cache);
    running.set(id, own);
    return () => { if (running.delete(id)) fang.abort(id); };
}
// A file that the person chose, or a part of it, as a list of byte arrays.
function readFile({ number, start, size }) {
    return new Promise((yes, no) => {
        const list = [];
        const id = fang.readFile(number, start, size);
        running.set(id, {
            piece(buffer) { list.push(new Uint8Array(buffer)); },
            end(error) { if (error === undefined) yes(list); else no(new Error(error)); },
        });
    });
}

const token = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;
const checkName = name => {
    name = String(name);
    if (!token.test(name)) throw new TypeError("'" + name + "' is not a name for a header");
    return name.toLowerCase();
};
const checkValue = value => {
    value = String(value).replace(/^[\t\n\r ]+|[\t\n\r ]+$/g, "");
    if (/[\0\r\n]|[^\0-\xff]/.test(value)) throw new TypeError("This cannot be in a header");
    return value;
};
class Headers {
    #list = [];
    #fixed = false;
    constructor(from) {
        if (from === undefined || from === null) return;
        if (typeof from != "object") throw new TypeError("These are not headers");
        if (from instanceof Headers) {
            this.#list = from.#list.map(pair => [...pair]);
        } else if (from[Symbol.iterator]) {
            for (const pair of from) {
                const [name, value, ...rest] = pair;
                if (value === undefined || rest.length) {
                    throw new TypeError("A header has a name and a value");
                }
                this.append(name, value);
            }
        } else {
            for (const name of Reflect.ownKeys(from)) this.append(name, from[name]);
        }
    }
    static flat(headers) { return headers.#list.flat(); }
    static of(flat) {
        const headers = new Headers();
        for (let n = 0; n < flat.length; n += 2) {
            headers.#list.push([flat[n].toLowerCase(), flat[n + 1]]);
        }
        headers.#fixed = true;
        return headers;
    }
    #change() { if (this.#fixed) throw new TypeError("These headers cannot be changed"); }
    append(name, value) {
        name = checkName(name);
        value = checkValue(value);
        this.#change();
        this.#list.push([name, value]);
    }
    delete(name) {
        name = checkName(name);
        this.#change();
        this.#list = this.#list.filter(([own]) => own != name);
    }
    get(name) {
        name = checkName(name);
        const all = this.#list.filter(([own]) => own == name);
        return all.length ? all.map(([, value]) => value).join(", ") : null;
    }
    getSetCookie() { return this.#list.filter(([n]) => n == "set-cookie").map(([, v]) => v); }
    has(name) { name = checkName(name); return this.#list.some(([own]) => own == name); }
    set(name, value) {
        name = checkName(name);
        value = checkValue(value);
        this.#change();
        const at = this.#list.findIndex(([own]) => own == name);
        this.#list = this.#list.filter(([own], n) => own != name || n == at);
        if (at < 0) this.#list.push([name, value]); else this.#list[at] = [name, value];
    }
    #sorted() {
        const names = [...new Set(this.#list.map(([name]) => name))].sort();
        return names.map(name => [name, this.get(name)]);
    }
    forEach(f, self) { for (const [name, value] of this.#sorted()) f.call(self, value, name, this); }
    *entries() { yield* this.#sorted(); }
    *keys() { for (const [name] of this.#sorted()) yield name; }
    *values() { for (const [, value] of this.#sorted()) yield value; }
}
const { flat, of: headersOf } = Headers;
delete Headers.flat;
delete Headers.of;
Object.defineProperty(Headers.prototype, Symbol.iterator,
    { value: Headers.prototype.entries, writable: true, configurable: true });

// The bytes of a body while they arrive. Whoever takes them, takes them away.
class Source {
    chunks = []; size = 0; done = false; error = undefined; next = null; twins = [];
    add(chunk) {
        if (this.done) return;
        this.chunks.push(chunk);
        this.size += chunk.byteLength;
        for (const twin of this.twins) twin.add(chunk);
        this.wake();
        // Nobody reads this, and there is no end.
        if (this.size > 256 << 20) { this.stop?.(); this.end(new TypeError("too much")); }
    }
    end(error) {
        if (this.done) return;
        this.done = true;
        this.error = error;
        for (const twin of this.twins) twin.end(error);
        this.wake();
    }
    wake() { const next = this.next; this.next = null; next?.(); }
    take() { const chunks = this.chunks; this.chunks = []; this.size = 0; return chunks; }
    wait() { return new Promise(yes => { this.next = yes; }); }
    async all() {
        while (!this.done) await this.wait();
        if (this.error !== undefined) throw this.error;
        return this.take();
    }
    copy() {
        const twin = new Source();
        for (const chunk of this.chunks) twin.add(chunk);
        if (this.done) twin.end(this.error); else this.twins.push(twin);
        return twin;
    }
    stream() {
        return new ReadableStream({
            pull: async to => {
                while (!this.chunks.length && !this.done) await this.wait();
                for (const chunk of this.take()) to.enqueue(new Uint8Array(chunk));
                if (!this.done) return;
                if (this.error !== undefined) to.error(this.error); else to.close();
            },
            cancel: () => { this.take(); this.stop?.(); this.end(); },
        }, { highWaterMark: 0 });
    }
}

// What a script gives as a body: a list for `fang.send`, and the type that goes with it.
function pack(body) {
    if (body instanceof Blob) return { list: parts(body), type: body.type };
    if (body instanceof ArrayBuffer) return { list: [new Uint8Array(body.slice(0))], type: "" };
    if (ArrayBuffer.isView(body)) {
        const { buffer, byteOffset, byteLength } = body;
        return { list: [new Uint8Array(buffer.slice(byteOffset, byteOffset + byteLength))], type: "" };
    }
    if (body instanceof URLSearchParams) {
        return { list: [body.toString()], type: "application/x-www-form-urlencoded;charset=UTF-8" };
    }
    if (body instanceof FormData) {
        const mark = "----FangFormBoundary" + crypto.randomUUID().replaceAll("-", "");
        const quote = text => text.replace(/\r\n|\r|\n/g, "%0D%0A").replaceAll('"', "%22");
        const list = [];
        for (const [name, value] of pairsOf(body)) {
            const start = "--" + mark + '\r\nContent-Disposition: form-data; name="' + quote(name) + '"';
            if (typeof value == "string") {
                list.push(start + "\r\n\r\n" + value.replace(/\r\n|\r|\n/g, "\r\n") + "\r\n");
            } else {
                list.push(start + '; filename="' + quote(value.name) + '"\r\nContent-Type: '
                    + (value.type || "application/octet-stream") + "\r\n\r\n", ...parts(value), "\r\n");
            }
        }
        list.push("--" + mark + "--\r\n");
        return { list, type: "multipart/form-data; boundary=" + mark };
    }
    return { list: [String(body)], type: "text/plain;charset=UTF-8" };
}

class Body {
    #source = null; #list = null; #stream = null; #used = false;
    // Exactly one of them: bytes that arrive, or a list that is there.
    static set(body, source, list) { body.#source = source; body.#list = list; }
    static give(body, value) {
        if (value instanceof ReadableStream) {
            if (value.locked) throw new TypeError("The stream has a reader");
            body.#stream = value;
            return "";
        }
        const { list, type } = pack(value);
        body.#list = list;
        return type;
    }
    static move(from, to) {
        if (!from.#list && !from.#source && !from.#stream) return;
        if (from.#used || from.#stream?.locked) throw new TypeError("The body was already used");
        [to.#list, to.#source, to.#stream] = [from.#list, from.#source, from.#stream];
        from.#used = true;
    }
    // Everything for `fang.send`, or a promise for it if it is not all there.
    static raw(body) {
        if (!body.#source && !body.#stream) return body.#list;
        return body.#take();
    }
    static copy(from, to) {
        if (from.bodyUsed || from.#stream?.locked) throw new TypeError("The body was already used");
        to.#list = from.#list;
        if (from.#stream) [from.#stream, to.#stream] = from.#stream.tee();
        else if (from.#source) to.#source = from.#source.copy();
    }
    get body() {
        if (!this.#stream && (this.#source || this.#list)) {
            this.#stream = this.#source ? this.#source.stream() : around(this.#list, 0, "").stream();
        }
        return this.#stream;
    }
    get bodyUsed() { return this.#used; }
    async #take() {
        if (this.#used || this.#stream?.locked) throw new TypeError("The body was already used");
        if (!this.#source && !this.#list && !this.#stream) return [];
        this.#used = true;
        if (this.#stream) {
            const list = [];
            for await (const chunk of this.#stream) list.push(chunk);
            return list;
        }
        if (this.#source) return this.#source.all();
        const list = [];
        for (const part of this.#list) {
            if (typeof part == "string" || part.length !== undefined) list.push(part);
            else list.push(...await readFile(part));
        }
        return list;
    }
    async arrayBuffer() { return fang.join(await this.#take()); }
    async bytes() { return new Uint8Array(await this.arrayBuffer()); }
    async text() { return fang.text(await this.#take(), "charset=utf-8"); }
    async json() { return JSON.parse(await this.text()); }
    async blob() {
        const bytes = new Uint8Array(await this.arrayBuffer());
        return around([bytes], bytes.length, (this.headers.get("content-type") ?? "").toLowerCase());
    }
    async formData() {
        const kind = this.headers.get("content-type") ?? "";
        const form = new FormData();
        if (/^application\/x-www-form-urlencoded/i.test(kind)) {
            for (const [name, value] of new URLSearchParams(await this.text())) form.append(name, value);
            return form;
        }
        const mark = /^multipart\/form-data.*boundary="?([^";]+)/i.exec(kind)?.[1];
        if (!mark) throw new TypeError("This is not a form");
        // One letter for each byte.
        const text = fang.text(await this.#take(), "bytes");
        const bytes = part => Uint8Array.from(part, c => c.charCodeAt(0));
        for (const part of text.split("--" + mark).slice(1, -1)) {
            const at = part.indexOf("\r\n\r\n");
            const head = fang.text([bytes(part.slice(0, at))], "charset=utf-8");
            const value = bytes(part.slice(at + 4, -2));
            const name = /[ ;]name="([^"]*)"/i.exec(head)?.[1] ?? "";
            const file = /filename="([^"]*)"/i.exec(head)?.[1];
            const type = /content-type: *([^\r\n]+)/i.exec(head)?.[1] ?? "";
            form.append(name, file === undefined ? fang.text([value], "charset=utf-8")
                : new File([value], file, { type }));
        }
        return form;
    }
}
const { set: setBody, give: giveBody, move: moveBody, raw: rawBody, copy: copyBody } = Body;
for (const name of ["set", "give", "move", "raw", "copy"]) delete Body[name];

const usual = /^(delete|get|head|options|post|put)$/i;
const oneOf = (value, normal, all) => {
    if (value === undefined) return normal;
    if (!all.includes(String(value))) throw new TypeError("'" + value + "' is not possible here");
    return String(value);
};
class Request extends Body {
    #own;
    constructor(from, init) {
        super();
        if (!arguments.length) throw new TypeError("1 argument is needed");
        init ??= {};
        const old = from instanceof Request ? from.#own : null;
        const own = this.#own = old ? { ...old } : { method: "GET", mode: "cors",
            credentials: "same-origin", cache: "default", redirect: "follow", referrer: "about:client",
            referrerPolicy: "", integrity: "", keepalive: false, signal: null };
        if (!old) {
            const url = fang.url(String(from), document.baseURI);
            if (url === null) throw new TypeError("'" + from + "' is not an address");
            if (fang.urlPart(url, "username") || fang.urlPart(url, "password")) {
                throw new TypeError("The address must not have a name and a password");
            }
            own.url = url;
        }
        const method = init.method === undefined ? own.method : String(init.method);
        if (!token.test(method) || /^(connect|trace|track)$/i.test(method)) {
            throw new TypeError("The method '" + method + "' is not possible");
        }
        own.method = usual.test(method) ? method.toUpperCase() : method;
        if (init.mode == "navigate") throw new TypeError("The mode 'navigate' is not possible");
        own.mode = oneOf(init.mode, own.mode, ["cors", "no-cors", "same-origin"]);
        own.credentials = oneOf(init.credentials, own.credentials, ["omit", "same-origin", "include"]);
        own.cache = oneOf(init.cache, own.cache,
            ["default", "no-store", "reload", "no-cache", "force-cache", "only-if-cached"]);
        own.redirect = oneOf(init.redirect, own.redirect, ["follow", "error", "manual"]);
        if (init.referrer !== undefined) own.referrer = String(init.referrer);
        if (init.referrerPolicy !== undefined) own.referrerPolicy = String(init.referrerPolicy);
        if (init.integrity !== undefined) own.integrity = String(init.integrity);
        if (init.keepalive !== undefined) own.keepalive = Boolean(init.keepalive);
        const signal = init.signal === undefined ? own.signal : init.signal;
        if (signal && !(signal instanceof AbortSignal)) throw new TypeError("This is not a signal");
        own.signal = signal;
        own.headers = new Headers(init.headers ?? old?.headers);
        const bodiless = own.method == "GET" || own.method == "HEAD";
        if (init.body !== undefined && init.body !== null) {
            if (bodiless) throw new TypeError("A request with GET or HEAD has no body");
            const type = giveBody(this, init.body);
            if (type && !own.headers.has("content-type")) own.headers.append("content-type", type);
        } else if (old && !bodiless) {
            moveBody(from, this);
        }
    }
    get method() { return this.#own.method; }
    get url() { return this.#own.url; }
    get headers() { return this.#own.headers; }
    get mode() { return this.#own.mode; }
    get credentials() { return this.#own.credentials; }
    get cache() { return this.#own.cache; }
    get redirect() { return this.#own.redirect; }
    get referrer() { return this.#own.referrer; }
    get referrerPolicy() { return this.#own.referrerPolicy; }
    get integrity() { return this.#own.integrity; }
    get keepalive() { return this.#own.keepalive; }
    get destination() { return ""; }
    get duplex() { return "half"; }
    get signal() { return this.#own.signal ??= new (fang.use("fang:misc").AbortController)().signal; }
    clone() {
        const made = new Request(this.url, { ...this.#own, body: undefined });
        copyBody(this, made);
        return made;
    }
}

const shapes = ["basic", "cors", "opaque", "opaqueredirect"];
class Response extends Body {
    #own;
    constructor(body = null, init = {}) {
        super();
        const status = init?.status ?? 200;
        if (!(status >= 200 && status <= 599)) throw new RangeError("The status is not possible");
        this.#own = { status: Math.trunc(status), statusText: String(init?.statusText ?? ""),
            headers: new Headers(init?.headers), url: "", type: "default", redirected: false };
        if (body !== null && body !== undefined) {
            if ([204, 205, 304].includes(this.#own.status)) {
                throw new TypeError("An answer with this status has no body");
            }
            const type = giveBody(this, body);
            const { headers } = this.#own;
            if (type && !headers.has("content-type")) headers.append("content-type", type);
        }
    }
    static of(asked, source, status, url, shape, headers) {
        const response = new Response();
        const plain = url.split("#")[0];
        response.#own = { status, statusText: "", headers: headersOf(headers),
            url: shape > 1 ? "" : plain, type: shapes[shape],
            redirected: shape < 2 && plain != asked.split("#")[0] };
        if (shape < 2 && ![204, 205, 304].includes(status)) setBody(response, source, null);
        return response;
    }
    static error() {
        const response = new Response();
        response.#own.type = "error";
        response.#own.status = 0;
        return response;
    }
    static redirect(url, status = 302) {
        const full = fang.url(String(url), document.baseURI);
        if (full === null) throw new TypeError("This is not an address");
        if (![301, 302, 303, 307, 308].includes(status)) throw new RangeError("This is no redirect");
        return new Response(null, { status, headers: { location: full } });
    }
    static json(value, init = {}) {
        const headers = new Headers(init?.headers);
        if (!headers.has("content-type")) headers.append("content-type", "application/json");
        return new Response(JSON.stringify(value), { ...init, headers });
    }
    get status() { return this.#own.status; }
    get ok() { return this.status >= 200 && this.status < 300; }
    get statusText() { return this.#own.statusText; }
    get headers() { return this.#own.headers; }
    get url() { return this.#own.url; }
    get type() { return this.#own.type; }
    get redirected() { return this.#own.redirected; }
    clone() {
        const made = new Response();
        made.#own = { ...this.#own, headers: new Headers(this.headers) };
        copyBody(this, made);
        return made;
    }
}
const answerOf = Response.of;
delete Response.of;
for (const type of [Headers, Request, Response]) {
    Object.defineProperty(type.prototype, Symbol.toStringTag, { value: type.name, configurable: true });
}
for (const type of [Request, Response]) {
    // Pages look for these on the classes themselves.
    for (const name of ["body", "bodyUsed", "arrayBuffer", "bytes", "text", "json", "blob", "formData"]) {
        Object.defineProperty(type.prototype, name,
            { ...Object.getOwnPropertyDescriptor(Body.prototype, name), enumerable: true });
    }
}

const caches = { "no-store": "nothing", reload: "reload", "no-cache": "reload" };
// Addresses that hold their own content.
function inside(url) {
    const found = fang.inside(url);
    if (!found) return null;
    const [bytes, type] = found;
    const source = new Source();
    source.add(bytes);
    source.end();
    return { source, size: bytes.byteLength, type };
}
function fetch(input, init) {
    return new Promise((yes, no) => {
        const request = new Request(input, init);
        const { url, method } = request, signal = init?.signal ?? (input instanceof Request ? input.signal : null);
        if (signal?.aborted) return no(signal.reason);
        const wrong = why => {
            fang.log("fetch " + method + " " + url + " failed" + (why ? ": " + why : ""));
            return new TypeError("Failed to fetch");
        };
        if (/^(data|blob):/.test(url)) {
            const own = inside(url);
            if (!own) return no(wrong("there is nothing"));
            const headers = ["content-type", own.type, "content-length", String(own.size)];
            return yes(answerOf(url, own.source, 200, url, 0, headers));
        }
        const go = body => {
            const source = new Source();
            let there = false;
            const stop = send({ method, url, headers: flat(request.headers), body,
                mode: request.mode, credentials: request.credentials, redirect: request.redirect,
                cache: caches[request.cache] ?? "default" }, {
                head(...head) { there = true; yes(answerOf(url, source, ...head)); },
                piece(buffer) { source.add(buffer); },
                end(error) {
                    signal?.removeEventListener("abort", abort);
                    const failure = error === undefined ? undefined : wrong(error);
                    source.end(failure);
                    if (!there) no(failure ?? wrong(""));
                },
            });
            const abort = () => { stop(); no(signal.reason); source.end(signal.reason); };
            source.stop = stop;
            signal?.addEventListener("abort", abort, { once: true });
        };
        const body = rawBody(request);
        if (body instanceof Promise) body.then(go, no); else go(body);
    });
}

class XMLHttpRequestEventTarget extends EventTarget {}
const steps = ["loadstart", "progress", "abort", "error", "load", "timeout", "loadend"];
for (const name of steps) handler(XMLHttpRequestEventTarget, name);
class XMLHttpRequestUpload extends XMLHttpRequestEventTarget {}
const states = { UNSENT: 0, OPENED: 1, HEADERS_RECEIVED: 2, LOADING: 3, DONE: 4 };
const wrongState = () => new DOMException("The state of the request is not right", "InvalidStateError");
class XMLHttpRequest extends XMLHttpRequestEventTarget {
    #state = 0; #ask = null; #sent = false; #stop = null; #upload = new XMLHttpRequestUpload();
    #head = null; #chunks = []; #size = 0; #text = null; #result = undefined; #kind = "";
    #time = 0; #timer = 0; #with = false; #mime = null; #failed = false;
    get readyState() { return this.#state; }
    get upload() { return this.#upload; }
    get timeout() { return this.#time; }
    set timeout(time) { this.#time = Math.max(0, Number(time) || 0); this.#watch(); }
    get withCredentials() { return this.#with; }
    set withCredentials(on) {
        if (this.#state > 1 || this.#sent) throw wrongState();
        this.#with = Boolean(on);
    }
    get responseType() { return this.#kind; }
    set responseType(kind) {
        if (this.#state > 2) throw wrongState();
        kind = String(kind);
        if (["", "text", "json", "arraybuffer", "blob", "document"].includes(kind)) this.#kind = kind;
    }
    open(method, url, later = true) {
        if (arguments.length < 2) throw new TypeError("2 arguments are needed");
        method = String(method);
        if (!token.test(method)) throw new DOMException("The method is not valid", "SyntaxError");
        if (/^(connect|trace|track)$/i.test(method)) {
            throw new DOMException("The method is not allowed", "SecurityError");
        }
        const full = fang.url(String(url), document.baseURI);
        if (full === null) throw new DOMException("The address is not valid", "SyntaxError");
        this.#end();
        this.#ask = { method: usual.test(method) ? method.toUpperCase() : method, url: full,
            headers: new Headers(), later: arguments.length < 3 || Boolean(later) };
        this.#sent = false;
        if (this.#state != 1) this.#go(1);
    }
    setRequestHeader(name, value) {
        if (this.#state != 1 || this.#sent) throw wrongState();
        const { headers } = this.#ask;
        try {
            const old = headers.get(name);
            headers.set(name, old === null ? value : old + ", " + checkValue(value));
        } catch (error) {
            throw new DOMException(error.message, "SyntaxError");
        }
    }
    send(body = null) {
        if (this.#state != 1 || this.#sent) throw wrongState();
        const { method, url, headers, later } = this.#ask;
        let list = null;
        if (body !== null && body !== undefined && method != "GET" && method != "HEAD") {
            if (body instanceof Document) {
                body = new Blob([fang.serialize(body)], { type: "text/html;charset=utf-8" });
            }
            const packed = pack(body);
            list = packed.list;
            if (packed.type && !headers.has("content-type")) headers.set("content-type", packed.type);
        }
        if (!headers.has("accept")) headers.set("accept", "*/*");
        this.#sent = true;
        this.#failed = false;
        const own = /^(data|blob):/.test(url) ? inside(url) ?? { type: null } : null;
        const ask = { method, url, headers: flat(headers), body: list, mode: "cors",
            credentials: this.#with ? "include" : "same-origin", redirect: "follow", cache: "default" };
        if (!later) {
            const found = own?.source ? [200, url, 0, ["content-type", own.type], fang.join(own.source.take())]
                : own ? null : fang.sendNow(ask.method, ask.url, ask.headers, ask.body, ask.mode,
                    ask.credentials, ask.redirect, ask.cache);
            if (!found) {
                this.#lose();
                this.#state = 4;
                throw new DOMException("The request to " + url + " failed", "NetworkError");
            }
            this.#head = { status: found[0], url: found[1], headers: headersOf(found[3]) };
            this.#add(found[4]);
            this.#sent = false;
            this.#go(4);
            this.#tell("load");
            this.#tell("loadend");
            return;
        }
        this.#tell("loadstart");
        if (list) this.#tell("loadstart", this.#upload);
        // One of them can have stopped the request.
        if (this.#state != 1 || !this.#sent) return;
        let stopped = false;
        const news = {
            head: (status, url, shape, flat) => {
                if (list) {
                    for (const name of ["progress", "load", "loadend"]) this.#tell(name, this.#upload);
                }
                if (stopped) return;
                this.#head = { status, url: url.split("#")[0], headers: headersOf(flat) };
                this.#go(2);
            },
            piece: buffer => {
                this.#add(buffer);
                this.#state = 3;
                this.dispatchEvent(new Event("readystatechange"));
                if (!stopped) this.#tell("progress");
            },
            end: error => {
                this.#clear();
                if (error !== undefined) {
                    fang.log("XMLHttpRequest " + method + " " + url + " failed: " + error);
                    return this.#fail("error");
                }
                this.#stop = null;
                this.#sent = false;
                this.#go(4);
                if (stopped) return;
                this.#tell("load");
                if (!stopped) this.#tell("loadend");
            },
        };
        const stop = own ? () => {} : send(ask, news);
        this.#stop = () => { stopped = true; stop(); };
        if (own) {
            fang.soon(() => {
                if (stopped) return;
                if (!own.source) return news.end("there is nothing");
                news.head(200, url, 0, ["content-type", own.type]);
                if (!stopped && own.size) news.piece(fang.join(own.source.take()));
                if (!stopped) news.end();
            });
        }
        this.#start = Date.now();
        this.#watch();
    }
    #start = 0;
    #watch() {
        this.#clear();
        if (!this.#time || !this.#stop) return;
        this.#timer = setTimeout(() => { this.#stop?.(); this.#fail("timeout"); },
            Math.max(0, this.#start + this.#time - Date.now()));
    }
    #clear() { if (this.#timer) clearTimeout(this.#timer); this.#timer = 0; }
    #add(buffer) {
        this.#chunks.push(buffer);
        this.#size += buffer.byteLength;
        this.#text = null;
    }
    #lose() {
        this.#head = null;
        this.#chunks = [];
        this.#size = 0;
        this.#text = null;
        this.#result = undefined;
    }
    #end() {
        this.#clear();
        this.#stop?.();
        this.#stop = null;
        this.#lose();
    }
    #go(state) { this.#state = state; this.dispatchEvent(new Event("readystatechange")); }
    #tell(name, to = this) {
        const total = Number(this.#head?.headers.get("content-length")) || 0;
        const known = to === this && total > 0 && !this.#head.headers.has("content-encoding");
        const loaded = to === this ? this.#size : 0;
        to.dispatchEvent(new ProgressEvent(name,
            { lengthComputable: known, loaded, total: known ? total : 0 }));
    }
    #fail(name) {
        this.#end();
        this.#sent = false;
        this.#failed = true;
        this.#go(4);
        this.#tell(name);
        this.#tell("loadend");
    }
    abort() {
        const runs = this.#stop !== null || this.#state == 1 && this.#sent;
        this.#end();
        if (runs) { this.#sent = false; this.#go(4); this.#tell("abort"); this.#tell("loadend"); }
        if (this.#state == 4) this.#state = 0;
    }
    get status() { return this.#head?.status ?? 0; }
    get statusText() { return this.#head?.status == 200 ? "OK" : ""; }
    get responseURL() { return this.#head?.url ?? ""; }
    getResponseHeader(name) {
        try { return this.#head?.headers.get(name) ?? null; } catch { return null; }
    }
    getAllResponseHeaders() {
        const all = this.#head ? [...this.#head.headers] : [];
        return all.map(([name, value]) => name + ": " + value + "\r\n").join("");
    }
    overrideMimeType(mime) {
        if (this.#state > 2) throw wrongState();
        this.#mime = String(mime);
    }
    #type() { return this.#mime ?? this.#head?.headers.get("content-type") ?? ""; }
    get responseText() {
        if (this.#kind != "" && this.#kind != "text") throw wrongState();
        if (this.#state < 3) return "";
        return this.#text ??= fang.text(this.#chunks, this.#type());
    }
    get response() {
        if (this.#kind == "" || this.#kind == "text") return this.responseText;
        if (this.#state != 4 || this.#failed || !this.#head) return null;
        if (this.#result !== undefined) return this.#result;
        // From now on only the result is needed.
        const list = this.#chunks.splice(0);
        switch (this.#kind) {
            case "arraybuffer": return this.#result = fang.join(list);
            case "blob": {
                const bytes = new Uint8Array(fang.join(list));
                return this.#result = around([bytes], bytes.length, this.#type().toLowerCase());
            }
            case "json":
                try { return this.#result = JSON.parse(fang.text(list, "charset=utf-8")); }
                catch { return this.#result = null; }
            default: return this.#result = list.length ? fang.parse(fang.text(list, this.#type())) : null;
        }
    }
    get responseXML() {
        if (this.#kind == "document") return this.response;
        if (this.#kind != "") throw wrongState();
        if (this.#state != 4 || !/xml/i.test(this.#type())) return null;
        return this.#result ??= fang.parse(this.responseText);
    }
}
handler(XMLHttpRequest, "readystatechange");
for (const name in states) {
    for (const to of [XMLHttpRequest, XMLHttpRequest.prototype]) {
        Object.defineProperty(to, name, { value: states[name], enumerable: true });
    }
}
Object.defineProperty(XMLHttpRequest.prototype, Symbol.toStringTag,
    { value: "XMLHttpRequest", configurable: true });

// Lines of a server that arrive one after the other.
class EventSource extends EventTarget {
    static CONNECTING = 0;
    static OPEN = 1;
    static CLOSED = 2;
    #state = 0; #url; #with; #stop = null; #last = ""; #pause = 3000; #timer = 0;
    constructor(url, options) {
        super();
        this.#url = fang.url(String(url), document.baseURI);
        if (this.#url === null) throw new DOMException("The address is not valid", "SyntaxError");
        this.#with = Boolean(options?.withCredentials);
        this.#connect();
    }
    get url() { return this.#url; }
    get readyState() { return this.#state; }
    get withCredentials() { return this.#with; }
    #connect() {
        const { TextDecoder } = fang.use("fang:misc");
        const decoder = new TextDecoder();
        const headers = ["accept", "text/event-stream"];
        if (this.#last) headers.push("last-event-id", this.#last);
        let text = "", data = [], name = "";
        const line = line => {
            if (line == "") {
                if (data.length) {
                    this.dispatchEvent(new MessageEvent(name || "message", { data: data.join("\n"),
                        origin: fang.urlPart(this.#url, "origin"), lastEventId: this.#last }));
                }
                data = [];
                name = "";
                return;
            }
            const [, field, value] = /^([^:]*):? ?(.*)$/s.exec(line);
            if (field == "data") data.push(value);
            else if (field == "event") name = value;
            else if (field == "id") this.#last = value;
            else if (field == "retry" && /^\d+$/.test(value)) this.#pause = Math.max(1000, Number(value));
        };
        this.#stop = send({ method: "GET", url: this.#url, headers, body: null, mode: "cors",
            credentials: this.#with ? "include" : "same-origin", redirect: "follow", cache: "nothing" }, {
            head: (status, url, shape, headers) => {
                const type = headersOf(headers).get("content-type") ?? "";
                if (status != 200 || !/^text\/event-stream/i.test(type)) {
                    this.close();
                    return this.dispatchEvent(new Event("error"));
                }
                this.#state = 1;
                this.dispatchEvent(new Event("open"));
            },
            piece: buffer => {
                text += decoder.decode(buffer, { stream: true });
                const lines = text.split(/\r\n|\n|\r(?!$)/);
                text = lines.pop();
                for (const next of lines) if (this.#state == 1) line(next);
            },
            end: () => {
                if (this.#state == 2) return;
                this.#state = 0;
                this.#timer = setTimeout(() => this.#connect(), this.#pause);
                this.dispatchEvent(new Event("error"));
            },
        });
    }
    close() {
        this.#state = 2;
        clearTimeout(this.#timer);
        this.#stop?.();
    }
}
for (const name of ["open", "message", "error"]) handler(EventSource, name);

function sendBeacon(url, data) {
    const full = fang.url(String(url), document.baseURI);
    if (full === null) throw new TypeError("This is not an address");
    const packed = data === undefined || data === null ? { list: null, type: "" } : pack(data);
    send({ method: "POST", url: full, headers: packed.type ? ["content-type", packed.type] : [],
        body: packed.list, mode: "no-cors", credentials: "include", redirect: "follow",
        cache: "default" }, {});
    return true;
}
return { Headers, Request, Response, fetch, XMLHttpRequest, XMLHttpRequestEventTarget,
    XMLHttpRequestUpload, EventSource, sendBeacon, readFile };
})
