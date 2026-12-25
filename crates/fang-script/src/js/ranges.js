(function (fang) {
"use strict";
const length = node => node instanceof CharacterData ? node.length : node.childNodes.length;
const place = node => {
    let at = 0;
    while (node = node.previousSibling) at++;
    return at;
};
// -1, 0 or 1: where the first point is, seen from the second.
function order(a, x, b, y) {
    if (a === b) return Math.sign(x - y);
    const where = fang.compare(a, b);
    if (where & 1) throw new DOMException("The nodes are in different trees", "WrongDocumentError");
    if (where & 16) {
        while (b.parentNode !== a) b = b.parentNode;
        return place(b) < x ? 1 : -1;
    }
    if (where & 8) return -order(b, y, a, x);
    return where & 4 ? -1 : 1;
}
class Range {
    #a; #x = 0; #b; #y = 0;
    constructor() { this.#a = this.#b = document; }
    static make(node) { const range = new Range(); range.#a = range.#b = node; return range; }
    get startContainer() { return this.#a; }
    get startOffset() { return Math.min(this.#x, length(this.#a)); }
    get endContainer() { return this.#b; }
    get endOffset() { return Math.min(this.#y, length(this.#b)); }
    get collapsed() { return this.#a === this.#b && this.#x == this.#y; }
    get commonAncestorContainer() {
        let node = this.#a;
        while (!node.contains(this.#b)) node = node.parentNode;
        return node;
    }
    #check(node, at) {
        if (!(node instanceof Node)) throw new TypeError("parameter 1 is not of type 'Node'");
        if (node instanceof DocumentType) {
            throw new DOMException("A doctype cannot hold a range", "InvalidNodeTypeError");
        }
        at >>>= 0;
        if (at > length(node)) throw new DOMException("The offset is too large", "IndexSizeError");
        return at;
    }
    #parent(node) {
        if (!node.parentNode) throw new DOMException("There is no parent", "InvalidNodeTypeError");
        return node.parentNode;
    }
    setStart(node, at) {
        at = this.#check(node, at);
        const other = node.getRootNode() !== this.#b.getRootNode();
        if (other || order(node, at, this.#b, this.#y) > 0) { this.#b = node; this.#y = at; }
        this.#a = node; this.#x = at;
    }
    setEnd(node, at) {
        at = this.#check(node, at);
        const other = node.getRootNode() !== this.#a.getRootNode();
        if (other || order(node, at, this.#a, this.#x) < 0) { this.#a = node; this.#x = at; }
        this.#b = node; this.#y = at;
    }
    setStartBefore(node) { this.setStart(this.#parent(node), place(node)); }
    setStartAfter(node) { this.setStart(this.#parent(node), place(node) + 1); }
    setEndBefore(node) { this.setEnd(this.#parent(node), place(node)); }
    setEndAfter(node) { this.setEnd(this.#parent(node), place(node) + 1); }
    collapse(start = false) {
        if (start) { this.#b = this.#a; this.#y = this.#x; }
        else { this.#a = this.#b; this.#x = this.#y; }
    }
    selectNode(node) {
        this.#a = this.#b = this.#parent(node);
        this.#x = place(node); this.#y = this.#x + 1;
    }
    selectNodeContents(node) {
        this.#check(node, 0);
        this.#a = this.#b = node;
        this.#x = 0; this.#y = length(node);
    }
    compareBoundaryPoints(how, other) {
        const [a, x] = how == 0 || how == 3 ? [this.#a, this.#x] : [this.#b, this.#y];
        const [b, y] = how == 0 || how == 1 ? [other.#a, other.#x] : [other.#b, other.#y];
        if (how > 3) throw new DOMException("There are four ways", "NotSupportedError");
        return order(a, x, b, y);
    }
    comparePoint(node, at) {
        at = this.#check(node, at);
        return order(node, at, this.#a, this.#x) < 0 ? -1
            : order(node, at, this.#b, this.#y) > 0 ? 1 : 0;
    }
    isPointInRange(node, at) {
        return node.getRootNode() === this.#a.getRootNode() && this.comparePoint(node, at) == 0;
    }
    intersectsNode(node) {
        const parent = node.parentNode;
        if (node.getRootNode() !== this.#a.getRootNode()) return false;
        if (!parent) return true;
        const at = place(node);
        return order(parent, at, this.#b, this.#y) < 0 && order(parent, at + 1, this.#a, this.#x) > 0;
    }
    cloneRange() {
        const made = Range.make(this.#a);
        made.#x = this.#x; made.#b = this.#b; made.#y = this.#y;
        return made;
    }
    // Copies what is inside, and takes it out of the document if asked to.
    #take(copy, cut) {
        const into = document.createDocumentFragment();
        const [a, x, b, y] = [this.#a, this.startOffset, this.#b, this.endOffset];
        const text = (node, from, to) => {
            if (copy) {
                const made = node.cloneNode();
                made.data = node.substringData(from, to - from);
                into.append(made);
            }
            if (cut) node.deleteData(from, to - from);
        };
        if (a === b && a instanceof CharacterData) {
            text(a, x, y);
        } else {
            const walk = (node, to) => {
                for (const child of [...node.childNodes]) {
                    const at = place(child);
                    if (order(node, at + 1, a, x) <= 0 || order(node, at, b, y) >= 0) continue;
                    const whole = order(node, at, a, x) >= 0 && order(node, at + 1, b, y) <= 0;
                    if (whole) {
                        if (cut && copy) to.append(child);
                        else if (cut) child.remove();
                        else to.append(child.cloneNode(true));
                    } else if (child instanceof CharacterData) {
                        const from = child === a ? x : 0, end = child === b ? y : child.length;
                        if (copy) {
                            const made = child.cloneNode();
                            made.data = child.substringData(from, end - from);
                            to.append(made);
                        }
                        if (cut) child.deleteData(from, end - from);
                    } else {
                        const made = child.cloneNode();
                        if (copy) to.append(made);
                        walk(child, made);
                    }
                }
            };
            walk(this.commonAncestorContainer, into);
        }
        if (cut) this.collapse(true);
        return into;
    }
    cloneContents() { return this.#take(true, false); }
    extractContents() { return this.#take(true, true); }
    deleteContents() { this.#take(false, true); }
    insertNode(node) {
        let [parent, before] = [this.#a, null];
        if (parent instanceof Text) {
            before = this.#x < parent.length || this.#x == 0 ? parent.splitText(this.#x)
                : parent.nextSibling;
            parent = parent.parentNode;
        } else {
            before = parent.childNodes[this.#x] ?? null;
        }
        const count = node instanceof DocumentFragment ? node.childNodes.length : 1;
        const alone = this.collapsed;
        parent.insertBefore(node, before);
        if (alone) {
            this.#b = parent;
            this.#y = before ? place(before) : length(parent);
            if (this.#a === parent) this.#x = this.#y - count;
        }
    }
    surroundContents(node) {
        const content = this.extractContents();
        node.replaceChildren();
        this.insertNode(node);
        node.append(content);
        this.selectNode(node);
    }
    createContextualFragment(html) {
        let node = this.#a;
        if (!(node instanceof Element)) node = node.parentElement ?? document.body;
        return fang.fragment(node, String(html));
    }
    getClientRects() {
        const found = [];
        const add = node => {
            const own = node instanceof Element ? node : node.parentElement;
            if (own) found.push(...own.getClientRects());
        };
        if (this.#a === this.#b && this.#a instanceof Element) {
            for (let n = this.#x; n < this.#y; n++) {
                if (this.#a.childNodes[n]) add(this.#a.childNodes[n]);
            }
        } else {
            add(this.#a);
        }
        return found;
    }
    getBoundingClientRect() {
        const all = this.getClientRects();
        if (!all.length) return new DOMRect();
        const x = Math.min(...all.map(r => r.left)), y = Math.min(...all.map(r => r.top));
        return new DOMRect(x, y, Math.max(...all.map(r => r.right)) - x,
            Math.max(...all.map(r => r.bottom)) - y);
    }
    detach() {}
    toString() {
        const [a, b] = [this.#a, this.#b];
        if (a === b && a instanceof Text) return a.data.slice(this.#x, this.#y);
        let out = "";
        const walker = createTreeWalker(document, this.commonAncestorContainer, 4);
        for (let node = walker.root instanceof Text ? walker.root : walker.nextNode(); node;
            node = walker.nextNode()) {
            if (node === a) out += node.data.slice(this.#x);
            else if (node === b) out += node.data.slice(0, this.#y);
            else if (order(node, 0, a, this.#x) >= 0 && order(node, node.length, b, this.#y) <= 0) {
                out += node.data;
            }
        }
        return out;
    }
}
const make = Range.make;
delete Range.make;
["START_TO_START", "START_TO_END", "END_TO_END", "END_TO_START"].forEach((name, value) => {
    Object.defineProperty(Range, name, { value, enumerable: true });
    Object.defineProperty(Range.prototype, name, { value, enumerable: true });
});

class Selection {
    #range = null;
    get rangeCount() { return this.#range ? 1 : 0; }
    get isCollapsed() { return this.#range?.collapsed ?? true; }
    get anchorNode() { return this.#range?.startContainer ?? null; }
    get anchorOffset() { return this.#range?.startOffset ?? 0; }
    get focusNode() { return this.#range?.endContainer ?? null; }
    get focusOffset() { return this.#range?.endOffset ?? 0; }
    get type() { return !this.#range ? "None" : this.isCollapsed ? "Caret" : "Range"; }
    getRangeAt(at) {
        if (at != 0 || !this.#range) throw new DOMException("There is none", "IndexSizeError");
        return this.#range;
    }
    addRange(range) { this.#range ??= range; }
    removeRange(range) { if (this.#range === range) this.#range = null; }
    removeAllRanges() { this.#range = null; }
    empty() { this.#range = null; }
    collapse(node, at = 0) {
        if (node === null) { this.#range = null; return; }
        const range = new Range();
        range.setStart(node, at);
        range.collapse(true);
        this.#range = range;
    }
    setPosition(node, at) { this.collapse(node, at); }
    collapseToStart() { this.#range?.collapse(true); }
    collapseToEnd() { this.#range?.collapse(false); }
    selectAllChildren(node) {
        const range = new Range();
        range.selectNodeContents(node);
        this.#range = range;
    }
    setBaseAndExtent(a, x, b, y) {
        const range = new Range();
        range.setStart(a, x);
        range.setEnd(b, y);
        this.#range = range;
    }
    extend(node, at = 0) { this.#range?.setEnd(node, at); }
    containsNode(node) { return this.#range?.intersectsNode(node) ?? false; }
    deleteFromDocument() { this.#range?.deleteContents(); }
    modify() {}
    toString() { return this.#range?.toString() ?? ""; }
}
const selection = new Selection();

const NodeFilter = Object.assign(() => { throw new TypeError("Illegal constructor"); }, {
    FILTER_ACCEPT: 1, FILTER_REJECT: 2, FILTER_SKIP: 3, SHOW_ALL: 0xFFFFFFFF, SHOW_ELEMENT: 1,
    SHOW_ATTRIBUTE: 2, SHOW_TEXT: 4, SHOW_CDATA_SECTION: 8, SHOW_PROCESSING_INSTRUCTION: 64,
    SHOW_COMMENT: 128, SHOW_DOCUMENT: 256, SHOW_DOCUMENT_TYPE: 512, SHOW_DOCUMENT_FRAGMENT: 1024,
});
class Walker {
    #active = false;
    constructor(root, show, filter) {
        if (!(root instanceof Node)) throw new TypeError("parameter 1 is not of type 'Node'");
        const fixed = { root, whatToShow: show, filter };
        for (const name in fixed) {
            Object.defineProperty(this, name, { value: fixed[name], enumerable: true });
        }
    }
    static test(own, node) {
        if (own.#active) throw new DOMException("The filter runs already", "InvalidStateError");
        if (!(own.whatToShow >>> node.nodeType - 1 & 1)) return 3;
        if (!own.filter) return 1;
        own.#active = true;
        try {
            return typeof own.filter == "function" ? own.filter(node) : own.filter.acceptNode(node);
        } finally {
            own.#active = false;
        }
    }
}
const test = Walker.test;
delete Walker.test;
const following = (node, root) => {
    for (; node && node !== root; node = node.parentNode) {
        if (node.nextSibling) return node.nextSibling;
    }
    return null;
};
class TreeWalker extends Walker {
    constructor(root, show, filter) {
        super(root, show, filter);
        this.currentNode = root;
    }
    parentNode() {
        let node = this.currentNode;
        while (node && node !== this.root) {
            node = node.parentNode;
            if (node && test(this, node) == 1) return this.currentNode = node;
        }
        return null;
    }
    #child(first, next) {
        let node = this.currentNode[first];
        while (node) {
            const result = test(this, node);
            if (result == 1) return this.currentNode = node;
            if (result == 3 && node[first]) { node = node[first]; continue; }
            while (node && !node[next]) {
                node = node.parentNode;
                if (!node || node === this.root || node === this.currentNode) return null;
            }
            node = node[next];
        }
        return null;
    }
    firstChild() { return this.#child("firstChild", "nextSibling"); }
    lastChild() { return this.#child("lastChild", "previousSibling"); }
    #sibling(next, first) {
        let node = this.currentNode;
        if (node === this.root) return null;
        while (true) {
            let near = node[next];
            while (near) {
                node = near;
                const result = test(this, node);
                if (result == 1) return this.currentNode = node;
                near = node[first];
                if (result == 2 || !near) near = node[next];
            }
            node = node.parentNode;
            if (!node || node === this.root || test(this, node) == 1) return null;
        }
    }
    nextSibling() { return this.#sibling("nextSibling", "firstChild"); }
    previousSibling() { return this.#sibling("previousSibling", "lastChild"); }
    nextNode() {
        let node = this.currentNode, result = 1;
        while (true) {
            while (result != 2 && node.firstChild) {
                node = node.firstChild;
                result = test(this, node);
                if (result == 1) return this.currentNode = node;
            }
            node = following(node, this.root);
            if (!node) return null;
            result = test(this, node);
            if (result == 1) return this.currentNode = node;
        }
    }
    previousNode() {
        let node = this.currentNode;
        while (node !== this.root) {
            let near = node.previousSibling;
            while (near) {
                node = near;
                let result = test(this, node);
                while (result != 2 && node.lastChild) {
                    node = node.lastChild;
                    result = test(this, node);
                }
                if (result == 1) return this.currentNode = node;
                near = node.previousSibling;
            }
            node = node.parentNode;
            if (!node) return null;
            if (test(this, node) == 1) return this.currentNode = node;
        }
        return null;
    }
}
class NodeIterator extends Walker {
    #at; #before = true;
    constructor(root, show, filter) { super(root, show, filter); this.#at = root; }
    get referenceNode() { return this.#at; }
    get pointerBeforeReferenceNode() { return this.#before; }
    #go(forward) {
        let node = this.#at, before = this.#before;
        while (true) {
            if (forward) {
                if (before) before = false;
                else {
                    node = node.firstChild ?? following(node, this.root);
                    if (!node) return null;
                }
            } else if (!before) {
                before = true;
            } else {
                if (node === this.root) return null;
                if (node.previousSibling) {
                    node = node.previousSibling;
                    while (node.lastChild) node = node.lastChild;
                } else {
                    node = node.parentNode;
                    if (!node) return null;
                }
            }
            if (test(this, node) == 1) { this.#at = node; this.#before = before; return node; }
        }
    }
    nextNode() { return this.#go(true); }
    previousNode() { return this.#go(false); }
    detach() {}
}
const options = (show, filter) => [show === undefined ? 0xFFFFFFFF : show >>> 0, filter ?? null];
function createTreeWalker(document, root, show, filter) {
    return new TreeWalker(root, ...options(show, filter));
}
function createNodeIterator(document, root, show, filter) {
    return new NodeIterator(root, ...options(show, filter));
}
function createRange(document) { return make(document); }
function getSelection() { return selection; }

class DOMParser {
    parseFromString(text, type) {
        if (type === undefined) throw new TypeError("2 arguments are needed");
        const types = ["text/html", "text/xml", "application/xml", "application/xhtml+xml",
            "image/svg+xml"];
        if (!types.includes(type)) throw new TypeError("The type '" + type + "' is not known");
        return fang.parse(String(text));
    }
}
class XMLSerializer {
    serializeToString(node) { return fang.serialize(node); }
}
return { Range, Selection, TreeWalker, NodeIterator, NodeFilter, getSelection, DOMParser,
    XMLSerializer, createRange, createTreeWalker, createNodeIterator };
})
