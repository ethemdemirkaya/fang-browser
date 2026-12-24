use super::{check, run};

#[test]
fn values_remembered_for_a_place() {
    // An object in the middle of the prototype chain gets its own property.
    check(
        "let a = { x: 1 }, b = { __proto__: a }, c = { __proto__: b }, s = '';
        for (let o of [{ __proto__: a }, { __proto__: a }, b, { __proto__: a }]) { s += c.x; o.x = 2 }
        s + c.x",
        "11122",
    );
}

#[test]
fn returns_that_get_lost() {
    check(
        "(function () { try { return 1 } finally { do try { return 2 } finally { break } while (0) } })()",
        "1",
    );
}

#[test]
fn fields() {
    check(
        "class A { #x = 'f'; constructor(o = this.#x) { this.v = o } } new A().v",
        "f",
    );
    check("class A { ['a' + 1] = () => 1 } new A().a1.name", "a1");
    check(
        "class B { constructor(o) { return o } } class A extends B { #n = 1; static up(o) { return ++o.#n } }
        let o = {}; new A(o); Object.freeze(o); A.up(o)",
        "2",
    );
}

#[test]
fn static_blocks() {
    check(
        "var n = 0; class A { static #x = 2; static { for (let i = 0; i < 3; i++) n += this.#x } } n",
        "6",
    );
}

#[test]
fn values_that_callbacks_drop() {
    // The functions take away what the native code still works with.
    check(
        "let a = ['a1', 'a2', 'a3'].map(x => x + x); a.sort((x, y) => { a.length = 0; for (let i = 0; i < 3; i++) ({}); return x < y ? 1 : -1 }).join()",
        "a3a3,a2a2,a1a1",
    );
    check(
        "let a = [{ valueOf() { a.length = 0; for (;;) { ({}); return 1 } } }, { valueOf: () => 2 }]; new Uint8Array(a).join()",
        "1,2",
    );
    check(
        "let m = new Map([[{ a: 1 }, 'x' + 1], [{ a: 2 }, 'x' + 2]]), s = ''; m.forEach((v, k) => { m.clear(); for (let i = 0; i < 2; i++) ({}); s += v + k.a }); s",
        "x11",
    );
}

#[test]
fn expressions() {
    check("1 + 2 * 3", "7");
    check("'a' + 1 + 2", "a12");
    check("2 ** 10 % 1000", "24");
    check("[1, 2, 3].map(x => x * 2).join('-')", "2-4-6");
    check("null ?? 'x'", "x");
    check("({a: {b: 5}}).a?.b", "5");
    check("undefined?.b.c", "undefined");
    check("typeof nothing", "undefined");
    check("`a${1 + 1}b`", "a2b");
    check("10n ** 20n", "100000000000000000000");
}

#[test]
fn functions_and_closures() {
    check(
        "function f(a, b = a + 1, ...c) { return a + b + c.length } f(1) + f(1, 1, 1, 1)",
        "7",
    );
    check(
        "let fs = []; for (let i = 0; i < 3; i++) fs.push(() => i); fs.map(f => f()).join()",
        "0,1,2",
    );
    check(
        "function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2) } fib(15)",
        "610",
    );
    check(
        "var o = { x: 4, get y() { return this.x * 2 }, set y(v) { this.x = v } }; o.y = 7; o.y",
        "14",
    );
    check(
        "(function () { arguments[0] = 9; return arguments[0] + arguments.length })(1, 2)",
        "11",
    );
}

#[test]
fn classes() {
    check(
        "class A { #x = 1; static s = 5; constructor(y) { this.y = y } get x() { return this.#x } inc() { this.#x++; return this } }
         class B extends A { constructor() { super(3); this.z = 4 } inc() { return super.inc() } }
         let b = new B(); b.inc().inc(); [b.x, b.y, b.z, B.s, b instanceof A].join()",
        "3,3,4,5,true",
    );
    check(
        "class A { static #p() { return 7 } static q() { return A.#p() } } A.q()",
        "7",
    );
    check(
        "class A extends Array {} let a = new A(); a.push(1, 2); a.length + ':' + (a instanceof A)",
        "2:true",
    );
}

#[test]
fn destructuring_and_loops() {
    check(
        "let {a, b: [c, ...d], ...e} = {a: 1, b: [2, 3, 4], f: 5, g: 6}; [a, c, d, Object.keys(e)].join('|')",
        "1|2|3,4|f,g",
    );
    check(
        "let s = 0; for (const [k, v] of new Map([[1, 2], [3, 4]])) s += k * v; s",
        "14",
    );
    check(
        "let s = ''; for (let k in {b: 1, a: 2, 1: 3}) s += k; s",
        "1ba",
    );
    check(
        "let n = 0; outer: for (let i = 0; i < 5; i++) for (let j = 0; j < 5; j++) { if (j == 3) continue outer; if (i == 3) break outer; n++ } n",
        "9",
    );
    check(
        "let r = ''; switch (3) { case 1: r += 1; case 3: r += 3; case 4: r += 4; break; default: r += 'd' } r",
        "34",
    );
}

#[test]
fn errors() {
    check(
        "try { null.x } catch (e) { e.name + ': ' + e.message }",
        "TypeError: cannot read property 'x' of null",
    );
    check(
        "function f() { try { return 1 } finally { return 2 } } f()",
        "2",
    );
    check(
        "function f() { for (let i of [1, 2]) { try { continue } finally { if (i == 2) return i } } } f()",
        "2",
    );
    assert!(run("function f() {\n  throw new Error('x')\n}\nf()").contains("(test.js:2:9)"));
    assert!(run("let a = 1;\nlet a = 2").starts_with("SyntaxError"));
}

#[test]
fn generators_and_promises() {
    check(
        "function* g() { let x = yield 1; yield x * 2; return 3 } let i = g(); [i.next().value, i.next(5).value, i.next().value].join()",
        "1,10,3",
    );
    check(
        "function* a() { yield* [1, 2]; yield 3 } [...a()].join()",
        "1,2,3",
    );
    check(
        "var out = ''; (async () => { out += 'a'; await null; out += 'c' })(); out += 'b'",
        "abc",
    );
    check(
        "var out; (async () => { try { await Promise.reject(new Error('no')) } catch (e) { out = e.message } })()",
        "no",
    );
    check(
        "var out; Promise.all([1, Promise.resolve(2)]).then(v => out = v.join())",
        "1,2",
    );
    check(
        "var out = []; async function* g() { yield 1; yield 2 } (async () => { for await (let x of g()) out.push(x) })()",
        "1,2",
    );
}

#[test]
fn builtins() {
    check(
        "[3, 1, 2].sort().join() + [1, 10, 2].sort().join()",
        "1,2,31,10,2",
    );
    check(
        "JSON.stringify({a: [1, 'x', null], b: undefined, c: {d: 1.5}})",
        r#"{"a":[1,"x",null],"c":{"d":1.5}}"#,
    );
    check(
        "JSON.parse('{\"a\": [1, 2, {\"b\": \"\\\\u0041\"}]}').a[2].b",
        "A",
    );
    check("'aXbXc'.replace(/x/gi, m => '-')", "a-b-c");
    check(
        "'2024-05-06'.replace(/(?<y>\\d+)-(?<m>\\d+)-(\\d+)/, '$<m>/$3/$1')",
        "05/06/2024",
    );
    check("'a1b22'.match(/\\d+/g).join()", "1,22");
    check("new Date(0).toISOString()", "1970-01-01T00:00:00.000Z");
    check("new Set([1, 2, 2, 3]).size", "3");
    check("Object.prototype.toString.call([])", "[object Array]");
    check("new Proxy({}, { get: (t, k) => k + '!' }).hello", "hello!");
    check("new Uint8Array([1, 2, 300]).join()", "1,2,44");
    check("Math.max(...[1, 5, 3])", "5");
    check("eval('var q = 5; q + 1')", "6");
    check("new Function('a', 'b', 'return a * b')(6, 7)", "42");
}
