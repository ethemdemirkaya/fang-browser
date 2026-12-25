(function (fang) {
"use strict";
// Streams as far as pages need them: chunks go from one side to the other, in order.
const failed = (promise, f) => { promise.then(undefined, f); return promise; };
const quiet = promise => failed(promise, () => {});
class ReadableStream {
    #from; #chunks = []; #waiting = []; #state = "readable"; #error; #reader = null;
    #pulling = false; #started = false; #limit;
    constructor(from = {}, options = {}) {
        this.#from = from ?? {};
        this.#limit = options?.highWaterMark ?? 1;
        const me = this;
        const controller = {
            enqueue(chunk) {
                if (me.#state != "readable" || me.#closing) {
                    throw new TypeError("The stream is closed");
                }
                const next = me.#waiting.shift();
                if (next) next.yes({ value: chunk, done: false }); else me.#chunks.push(chunk);
            },
            close() {
                if (me.#state != "readable") throw new TypeError("The stream is closed");
                me.#closing = true;
                if (!me.#chunks.length) me.#close();
            },
            error(error) { me.#fail(error); },
            get desiredSize() {
                return me.#state == "readable" ? me.#limit - me.#chunks.length : 0;
            },
        };
        this.#controller = controller;
        const started = this.#from.start?.(controller);
        Promise.resolve(started).then(() => { this.#started = true; this.#pull(); },
            error => this.#fail(error));
    }
    #controller; #closing = false;
    #close() {
        this.#state = "closed";
        for (const { yes } of this.#waiting.splice(0)) yes({ value: undefined, done: true });
        this.#reader?.end.yes();
    }
    #fail(error) {
        if (this.#state != "readable") return;
        this.#state = "errored";
        this.#error = error;
        this.#chunks = [];
        for (const { no } of this.#waiting.splice(0)) no(error);
        this.#reader?.end.no(error);
    }
    #pull() {
        if (!this.#started || this.#pulling || this.#closing || this.#state != "readable"
            || typeof this.#from.pull != "function"
            || !this.#waiting.length && this.#chunks.length >= this.#limit) return;
        this.#pulling = true;
        new Promise(yes => yes(this.#from.pull(this.#controller))).then(() => {
            this.#pulling = false;
            if (this.#waiting.length || this.#chunks.length < this.#limit) {
                // Not at once, because a source without anything new would never let go.
                if (this.#waiting.length) this.#pull();
            }
        }, error => this.#fail(error));
    }
    #read() {
        if (this.#chunks.length) {
            const value = this.#chunks.shift();
            if (this.#closing && !this.#chunks.length) this.#close(); else this.#pull();
            return Promise.resolve({ value, done: false });
        }
        if (this.#state == "closed") return Promise.resolve({ value: undefined, done: true });
        if (this.#state == "errored") return Promise.reject(this.#error);
        const result = new Promise((yes, no) => this.#waiting.push({ yes, no }));
        this.#pull();
        return result;
    }
    #stop(reason) {
        if (this.#state == "errored") return Promise.reject(this.#error);
        if (this.#state == "closed") return Promise.resolve();
        this.#chunks = [];
        this.#close();
        return new Promise(yes => yes(this.#from.cancel?.(reason))).then(() => {});
    }
    get locked() { return this.#reader !== null; }
    getReader() {
        if (this.#reader) throw new TypeError("The stream already has a reader");
        const end = {};
        const closed = quiet(new Promise((yes, no) => { end.yes = yes; end.no = no; }));
        if (this.#state == "closed") end.yes();
        if (this.#state == "errored") end.no(this.#error);
        const own = this.#reader = { end };
        const check = f => this.#reader === own ? f()
            : Promise.reject(new TypeError("The reader was released"));
        return {
            closed,
            read: () => check(() => this.#read()),
            cancel: reason => check(() => this.#stop(reason)),
            releaseLock: () => {
                if (this.#reader !== own) return;
                this.#reader = null;
                const error = new TypeError("The reader was released");
                for (const { no } of this.#waiting.splice(0)) no(error);
            },
        };
    }
    cancel(reason) {
        if (this.locked) return Promise.reject(new TypeError("The stream has a reader"));
        return this.#stop(reason);
    }
    tee() {
        const reader = this.getReader();
        let sides, busy = false, gone = 0;
        const pull = async () => {
            if (busy) return;
            busy = true;
            try {
                const { value, done } = await reader.read();
                for (const side of sides) {
                    if (side.off) continue;
                    if (done) side.to.close(); else side.to.enqueue(value);
                }
            } catch (error) {
                for (const side of sides) side.to.error(error);
            }
            busy = false;
        };
        sides = [{}, {}];
        return sides.map(side => new ReadableStream({
            start(to) { side.to = to; },
            pull,
            cancel(reason) { side.off = true; if (++gone == 2) return reader.cancel(reason); },
        }));
    }
    async pipeTo(to, { preventClose, preventAbort, preventCancel, signal } = {}) {
        const reader = this.getReader(), writer = to.getWriter();
        try {
            for (;;) {
                signal?.throwIfAborted();
                const { value, done } = await reader.read().catch(async error => {
                    if (!preventAbort) await quiet(writer.abort(error));
                    throw error;
                });
                if (done) break;
                try {
                    await writer.write(value);
                } catch (error) {
                    if (!preventCancel) await quiet(reader.cancel(error));
                    throw error;
                }
            }
            if (!preventClose) await writer.close();
        } finally {
            reader.releaseLock();
            writer.releaseLock();
        }
    }
    pipeThrough({ writable, readable }, options) {
        quiet(this.pipeTo(writable, options));
        return readable;
    }
    async *values({ preventCancel } = {}) {
        const reader = this.getReader();
        let done = false;
        try {
            for (;;) {
                const next = await reader.read();
                if (next.done) { done = true; return; }
                yield next.value;
            }
        } finally {
            if (!done && !preventCancel) await quiet(reader.cancel());
            reader.releaseLock();
        }
    }
    static from(list) {
        const steps = (list[Symbol.asyncIterator] ?? list[Symbol.iterator]).call(list);
        return new ReadableStream({
            async pull(to) {
                const { value, done } = await steps.next();
                if (done) to.close(); else to.enqueue(value);
            },
            cancel(reason) { return steps.return?.(reason); },
        });
    }
}
Object.defineProperty(ReadableStream.prototype, Symbol.asyncIterator,
    { value: ReadableStream.prototype.values, writable: true, configurable: true });

class WritableStream {
    #to; #last; #writer = null; #error; #broken = false; #closed = false; #controller;
    constructor(to = {}) {
        this.#to = to ?? {};
        this.#controller = { error: error => { this.#broken = true; this.#error = error; } };
        this.#last = quiet(new Promise(yes => yes(this.#to.start?.(this.#controller))));
    }
    #next(f) {
        const step = this.#last.then(() => {
            if (this.#broken) throw this.#error;
            return f();
        });
        failed(step, error => { if (!this.#broken) this.#controller.error(error); });
        this.#last = quiet(step);
        return step.then(() => {});
    }
    get locked() { return this.#writer !== null; }
    getWriter() {
        if (this.#writer) throw new TypeError("The stream already has a writer");
        const end = {};
        const closed = quiet(new Promise((yes, no) => { end.yes = yes; end.no = no; }));
        const own = this.#writer = {
            closed,
            get ready() { return Promise.resolve(); },
            desiredSize: 1,
            write: chunk => this.#closed ? Promise.reject(new TypeError("The stream is closed"))
                : this.#next(() => this.#to.write?.(chunk, this.#controller)),
            close: () => {
                const done = this.close(true);
                done.then(end.yes, end.no);
                return done;
            },
            abort: reason => this.#abort(reason),
            releaseLock: () => { if (this.#writer === own) this.#writer = null; },
        };
        return own;
    }
    close(own) {
        if (this.#closed || this.locked && own !== true) {
            return Promise.reject(new TypeError("The stream cannot be closed"));
        }
        this.#closed = true;
        return this.#next(() => this.#to.close?.(this.#controller));
    }
    #abort(reason) {
        this.#closed = true;
        this.#controller.error(reason);
        return new Promise(yes => yes(this.#to.abort?.(reason))).then(() => {});
    }
    abort(reason) {
        return this.locked ? Promise.reject(new TypeError("The stream has a writer"))
            : this.#abort(reason);
    }
}

class TransformStream {
    constructor(change = {}) {
        let to;
        this.readable = new ReadableStream({ start(own) { to = own; } });
        const controller = {
            enqueue: chunk => to.enqueue(chunk),
            error: error => to.error(error),
            terminate: () => to.close(),
            get desiredSize() { return to.desiredSize; },
        };
        this.writable = new WritableStream({
            start: () => change.start?.(controller),
            write: chunk => change.transform ? change.transform(chunk, controller)
                : to.enqueue(chunk),
            async close() { await change.flush?.(controller); to.close(); },
            abort(reason) { to.error(reason); },
        });
    }
}
class TextDecoderStream extends TransformStream {
    constructor(label, options) {
        const { TextDecoder } = fang.use("fang:misc");
        const decoder = new TextDecoder(label, options);
        super({
            transform(chunk, to) {
                const text = decoder.decode(chunk, { stream: true });
                if (text) to.enqueue(text);
            },
            flush(to) { const text = decoder.decode(); if (text) to.enqueue(text); },
        });
    }
}
class TextEncoderStream extends TransformStream {
    constructor() {
        super({ transform(text, to) { to.enqueue(new Uint8Array(fang.encode(String(text)))); } });
    }
}
return { ReadableStream, WritableStream, TransformStream, TextDecoderStream, TextEncoderStream };
})
