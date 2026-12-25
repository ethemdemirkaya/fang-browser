(function (fang) {
"use strict";
const known = new WeakMap();
class CSSRule {
    constructor(text, sheet) {
        const at = text.indexOf("{");
        Object.defineProperties(this, {
            cssText: { value: text, enumerable: true },
            parentStyleSheet: { value: sheet },
            parentRule: { value: null },
        });
        const kind = /^@(-webkit-)?([-\w]+)/.exec(text)?.[2];
        this.type = { media: 4, "font-face": 5, import: 3, keyframes: 7, supports: 12 }[kind]
            ?? (kind ? 0 : 1);
        if (this.type == 1) this.selectorText = text.slice(0, at).trim();
    }
}
class CSSStyleRule extends CSSRule {
    get style() {
        const holder = document.createElement("i");
        const text = this.cssText;
        holder.setAttribute("style", text.slice(text.indexOf("{") + 1, text.lastIndexOf("}")));
        return holder.style;
    }
}
class CSSStyleSheet {
    #owner; #rules = [];
    constructor() {
        this.media = [];
        this.type = "text/css";
    }
    static made(owner) {
        const sheet = new CSSStyleSheet();
        sheet.#owner = owner;
        return sheet;
    }
    #texts() {
        if (!this.#owner) return this.#rules;
        if (this.#owner.localName == "link" && fang.isOther(this.#owner)) {
            throw new DOMException("The rules of other sites cannot be read", "SecurityError");
        }
        return fang.rules(this.#owner);
    }
    #put(rules) { if (this.#owner) fang.setRules(this.#owner, rules); else this.#rules = rules; }
    get ownerNode() { return this.#owner ?? null; }
    get href() { return this.#owner?.localName == "link" ? this.#owner.href : null; }
    get parentStyleSheet() { return null; }
    get title() { return this.#owner?.title || null; }
    get disabled() { return Boolean(this.#owner?.disabled); }
    set disabled(on) { if (this.#owner) this.#owner.disabled = on; }
    get cssRules() {
        const made = this.#texts().map(text =>
            new (text[0] == "@" ? CSSRule : CSSStyleRule)(text, this));
        made.item = n => made[n] ?? null;
        return made;
    }
    get rules() { return this.cssRules; }
    insertRule(text, at = 0) {
        const rules = this.#texts();
        if (at > rules.length) throw new DOMException("There are not so many", "IndexSizeError");
        rules.splice(at, 0, String(text));
        this.#put(rules);
        return at;
    }
    deleteRule(at) {
        const rules = this.#texts();
        if (at >= rules.length) throw new DOMException("There are not so many", "IndexSizeError");
        rules.splice(at, 1);
        this.#put(rules);
    }
    addRule(selector, style, at) {
        this.insertRule(selector + "{" + style + "}", at ?? this.#texts().length);
        return -1;
    }
    removeRule(at = 0) { this.deleteRule(at); }
    replaceSync(text) { this.#put([String(text)]); }
    replace(text) { this.replaceSync(text); return Promise.resolve(this); }
}
const made = CSSStyleSheet.made;
delete CSSStyleSheet.made;
function sheet(owner) {
    let found = known.get(owner);
    if (!found) known.set(owner, found = made(owner));
    return found;
}
return { CSSStyleSheet, CSSRule, CSSStyleRule, sheet };
})
