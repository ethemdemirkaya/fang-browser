(function (fang) {
"use strict";
const active = new Set();
fang.hook(() => { for (const observer of [...active]) observer.look(); });
const run = (f, self, entries) => {
    try { f.call(self, entries, self); } catch (error) { reportError(error); }
};
// The parts that scripts do not see.
class Watcher {
    constructor(self, f, measure) {
        if (typeof f != "function") throw new TypeError("parameter 1 is not a function");
        Object.assign(this, { self, f, measure, targets: new Map(), entries: [] });
    }
    observe(target) {
        if (!(target instanceof Element)) throw new TypeError("parameter 1 is not an Element");
        if (!this.targets.has(target)) this.targets.set(target, null);
        active.add(this);
        fang.askFrame();
    }
    unobserve(target) {
        this.targets.delete(target);
        if (!this.targets.size) active.delete(this);
    }
    disconnect() { this.targets.clear(); this.entries = []; active.delete(this); }
    take() { return this.entries.splice(0); }
    look() {
        for (const [target, before] of this.targets) {
            const [state, entry] = this.measure(target, before);
            if (state === before) continue;
            this.targets.set(target, state);
            this.entries.push(entry());
        }
        if (this.entries.length) run(this.f, this.self, this.take());
    }
}
const watchers = new WeakMap();
const add = (type, names) => {
    for (const name of names) {
        Object.defineProperty(type.prototype, name, {
            value(target) {
                const own = watchers.get(this);
                return name == "takeRecords" ? own.take() : own[name](target);
            }, writable: true, configurable: true, enumerable: true });
    }
};
class IntersectionObserverEntry {
    constructor(fields) { Object.assign(this, fields); }
}
function margins(text) {
    const parts = String(text || "0px").trim().split(/\s+/).map(part => {
        const number = parseFloat(part) || 0;
        return whole => part.endsWith("%") ? whole * number / 100 : number;
    });
    return [parts[0], parts[1] ?? parts[0], parts[2] ?? parts[0], parts[3] ?? parts[1] ?? parts[0]];
}
class IntersectionObserver {
    constructor(f, options = {}) {
        const wanted = [].concat(options?.threshold ?? 0).map(Number).sort((a, b) => a - b);
        if (wanted.some(n => !(n >= 0 && n <= 1))) throw new RangeError("wrong threshold");
        const root = options?.root instanceof Element ? options.root : null;
        const edges = margins(options?.rootMargin);
        this.root = options?.root ?? null;
        this.rootMargin = options?.rootMargin || "0px 0px 0px 0px";
        this.thresholds = wanted;
        watchers.set(this, new Watcher(this, f, (target, before) => {
            const area = target.getBoundingClientRect();
            const own = root ? root.getBoundingClientRect() : new DOMRect(0, 0, innerWidth, innerHeight);
            const [top, right, bottom, left] = [edges[0](own.height), edges[1](own.width),
                edges[2](own.height), edges[3](own.width)];
            const x = Math.max(area.left, own.left - left), y = Math.max(area.top, own.top - top);
            const width = Math.min(area.right, own.right + right) - x;
            const height = Math.min(area.bottom, own.bottom + bottom) - y;
            const shown = target.isConnected && target.getClientRects().length > 0;
            const isIntersecting = shown && width >= 0 && height >= 0;
            const size = area.width * area.height;
            const ratio = !isIntersecting ? 0 : size ? Math.min(1, width * height / size) : 1;
            const passed = isIntersecting ? 1 + wanted.filter(n => ratio >= n).length : 0;
            return [passed, () => new IntersectionObserverEntry({
                target, isIntersecting: passed > 1, intersectionRatio: ratio, time: fang.now(),
                boundingClientRect: area, rootBounds: own,
                intersectionRect: isIntersecting ? new DOMRect(x, y, width, height)
                    : new DOMRect(),
            })];
        }));
    }
}
add(IntersectionObserver, ["observe", "unobserve", "disconnect", "takeRecords"]);

class ResizeObserverEntry {
    constructor(fields) { Object.assign(this, fields); }
}
class ResizeObserver {
    constructor(f) {
        watchers.set(this, new Watcher(this, f, target => {
            const style = getComputedStyle(target);
            const area = target.getBoundingClientRect();
            const of = name => parseFloat(style.getPropertyValue(name)) || 0;
            const left = of("padding-left"), top = of("padding-top");
            const width = Math.max(0, area.width - left - of("padding-right")
                - of("border-left-width") - of("border-right-width"));
            const height = Math.max(0, area.height - top - of("padding-bottom")
                - of("border-top-width") - of("border-bottom-width"));
            return [width + "x" + height, () => new ResizeObserverEntry({
                target, contentRect: new DOMRect(left, top, width, height),
                contentBoxSize: [{ inlineSize: width, blockSize: height }],
                borderBoxSize: [{ inlineSize: area.width, blockSize: area.height }],
                devicePixelContentBoxSize: [{ inlineSize: Math.round(width * devicePixelRatio),
                    blockSize: Math.round(height * devicePixelRatio) }],
            })];
        }));
    }
}
add(ResizeObserver, ["observe", "unobserve", "disconnect"]);
return { IntersectionObserver, IntersectionObserverEntry, ResizeObserver, ResizeObserverEntry };
})
