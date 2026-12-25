use crate::loading::Wish;
use crate::world::{doc, world};
use crate::{Look, Page, Press, Rect, Rules, Scripts, Stroke, Touch};
use fang_css::{State, States};
use fang_dom::{Document, NodeId};
use fang_forms::Controls;
use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};
use url::Url;

/// What happened outside of the scripts.
#[derive(Default)]
struct Seen {
    log: Vec<String>,
    loads: Vec<(u32, Wish, String)>,
    visits: Vec<String>,
    activated: Vec<NodeId>,
    sent: Vec<NodeId>,
    cookies: Vec<String>,
    touched: Vec<Touch>,
    arrived: Vec<(NodeId, bool)>,
    waits_for_styles: bool,
}

struct TestPage {
    url: Url,
    doc: Document,
    controls: Controls,
    rules: Rules,
    focus: Option<NodeId>,
    look: Look,
    seen: Rc<RefCell<Seen>>,
}

impl States for TestPage {
    fn is(&self, doc: &Document, id: NodeId, state: State) -> bool {
        match state {
            State::Checked => self.controls.is_checked(doc, id),
            State::Focus => self.focus == Some(id),
            _ => fang_css::Untouched.is(doc, id, state),
        }
    }
}

impl Page for TestPage {
    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
    fn doc(&self) -> &Document {
        &self.doc
    }
    fn doc_mut(&mut self) -> &mut Document {
        &mut self.doc
    }
    fn changed(&mut self, touch: Touch) {
        self.seen.borrow_mut().touched.push(touch);
    }
    fn holds(&self) -> Vec<NodeId> {
        self.focus.into_iter().collect()
    }
    fn pruned(&mut self) {
        self.controls.prune(&self.doc);
    }
    fn url(&self) -> &Url {
        &self.url
    }
    fn base(&self) -> Url {
        self.url.clone()
    }
    fn referrer(&self) -> &str {
        ""
    }
    fn charset(&self) -> &'static str {
        "UTF-8"
    }
    fn agent(&self) -> (String, String) {
        ("Fang/1".into(), "de-DE".into())
    }
    fn states(&self) -> &dyn States {
        self
    }
    fn controls(&self) -> &Controls {
        &self.controls
    }
    fn forms(&mut self) -> (&Document, &mut Controls) {
        (&self.doc, &mut self.controls)
    }
    fn rules(&mut self) -> &mut Rules {
        &mut self.rules
    }
    fn look(&self) -> Look {
        self.look
    }
    fn areas(&mut self, id: NodeId) -> Vec<Rect> {
        // Every element is 10 high and below the one before it.
        let y = self
            .doc
            .subtree(self.doc.root())
            .position(|other| other == id);
        let area = y.map(|y| Rect {
            x: 0.0,
            y: y as f32 * 10.0,
            width: 100.0,
            height: 10.0,
        });
        area.into_iter().collect()
    }
    fn height(&mut self) -> f32 {
        2000.0
    }
    fn style(&mut self, _: NodeId, property: &str) -> Option<String> {
        (property == "display").then(|| "block".into())
    }
    fn hit(&mut self, _: f32, y: f32) -> Option<NodeId> {
        self.doc.subtree(self.doc.root()).nth((y / 10.0) as usize)
    }
    fn scroll_to(&mut self, y: f32) {
        self.look.scroll = y;
    }
    fn picture(&self, _: NodeId) -> Option<(f32, f32, bool)> {
        None
    }
    fn focus(&self) -> Option<NodeId> {
        self.focus
    }
    fn can_focus(&self, id: NodeId) -> bool {
        let element = self.doc.element(id);
        element.is_some_and(|e| matches!(&*e.name, "input" | "a" | "button"))
    }
    fn set_focus(&mut self, id: Option<NodeId>) {
        self.focus = id;
    }
    fn activate(&mut self, id: NodeId, _: bool) {
        self.seen.borrow_mut().activated.push(id);
    }
    fn check_form(&mut self, _: NodeId, _: Option<NodeId>) -> bool {
        true
    }
    fn send_form(&mut self, form: NodeId, _: Option<NodeId>, _: (i32, i32), _: bool) {
        self.seen.borrow_mut().sent.push(form);
    }
    fn navigate(&mut self, url: Url, _: bool, _: bool) {
        self.seen.borrow_mut().visits.push(url.into());
    }
    fn cookies(&mut self) -> String {
        self.seen.borrow().cookies.join("; ")
    }
    fn set_cookie(&mut self, text: &str) {
        self.seen.borrow_mut().cookies.push(text.into());
    }
    fn load(&mut self, number: u32, wish: Wish, url: Url) {
        self.seen
            .borrow_mut()
            .loads
            .push((number, wish, url.into()));
    }
    fn waits_for_styles(&self) -> bool {
        self.seen.borrow().waits_for_styles
    }
    fn is_loading(&self) -> bool {
        false
    }
    fn arrived(&mut self) -> Vec<(NodeId, bool)> {
        std::mem::take(&mut self.seen.borrow_mut().arrived)
    }
    fn log(&mut self, text: &str) {
        self.seen.borrow_mut().log.push(text.into());
    }
}

struct Browser {
    scripts: Scripts,
    page: Option<Box<dyn Page>>,
    seen: Rc<RefCell<Seen>>,
}

impl Browser {
    fn new(on: bool) -> Self {
        let seen = Rc::new(RefCell::new(Seen::default()));
        let page = TestPage {
            url: Url::parse("https://example.com/dir/page.html?q#part").unwrap(),
            doc: Document::new(),
            controls: Controls::default(),
            rules: Rules::new(),
            focus: None,
            look: Look {
                width: 800.0,
                height: 600.0,
                scale: 1.0,
                scroll: 0.0,
                hidden: false,
                active: true,
            },
            seen: seen.clone(),
        };
        Self {
            scripts: Scripts::new(on, |_| 0),
            page: Some(Box::new(page)),
            seen,
        }
    }

    fn open(html: &str) -> Self {
        let mut browser = Self::new(true);
        browser.scripts.push(html);
        browser.scripts.end();
        browser.work();
        browser
    }

    /// Works until nothing is due for some time.
    fn work(&mut self) {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let (page, wake) = self.scripts.work(self.page.take().unwrap());
            self.page = Some(page);
            let now = Instant::now();
            match wake {
                Some(at) if at < now + Duration::from_millis(500) && now < end => {
                    std::thread::sleep(at.saturating_duration_since(now));
                }
                _ => break,
            }
        }
    }

    fn with(&mut self, f: impl FnOnce(&mut Scripts, Box<dyn Page>) -> Box<dyn Page>) {
        let page = self.page.take().unwrap();
        self.page = Some(f(&mut self.scripts, page));
    }

    fn eval(&mut self, text: &str) -> String {
        self.scripts.give(self.page.take().unwrap());
        let result = self.scripts.task(|vm| {
            let result = vm.run_text("test", text);
            match result {
                Ok(v) => vm.to_text(v),
                Err(fang_js::Abrupt::Throw) => {
                    let error = vm.take_exception();
                    Ok(format!("throws {}", vm.error_info(error)))
                }
                Err(stop) => Err(stop),
            }
        });
        self.page = Some(self.scripts.take());
        result
    }

    /// Answers a request for a file whose address ends like this.
    fn answer(&mut self, end: &str, text: Option<&str>) {
        let mut seen = self.seen.borrow_mut();
        let found = seen.loads.iter().position(|(_, _, url)| url.ends_with(end));
        let at = found.unwrap_or_else(|| panic!("{end} was not asked for: {:?}", seen.loads));
        let (number, ..) = seen.loads.remove(at);
        drop(seen);
        self.scripts.file(number, text.map(Into::into));
        self.work();
    }

    fn log(&self) -> String {
        let log = std::mem::take(&mut self.seen.borrow_mut().log);
        let texts = log
            .iter()
            .map(|text| text.strip_prefix("log: ").unwrap_or(text));
        texts.collect::<Vec<_>>().join("|")
    }

    fn node(&self, name: &str) -> NodeId {
        self.page.as_ref().unwrap().doc().find(name).unwrap()
    }

    fn click(&mut self, name: &str) {
        let id = self.node(name);
        self.with(|scripts, page| scripts.click(page, id, Press::default()));
        self.work();
    }
}

#[track_caller]
fn check(html: &str, pairs: &[(&str, &str)]) {
    let mut browser = Browser::open(html);
    assert_eq!(browser.log(), "");
    for (text, expected) in pairs {
        assert_eq!(browser.eval(text), *expected, "{text}");
    }
}

#[test]
fn runs_nothing_without_scripts() {
    let mut browser = Browser::open("<p>Just text</p><style>p { color: red }</style>");
    assert!(browser.scripts.is_complete());
    assert!(!browser.scripts.is_running());
    let page = browser.page.take().unwrap();
    let press = Press::default();
    let (page, allowed) = browser.scripts.press(page, press);
    assert!(allowed);
    let page = browser.scripts.point(page, Some(press), true);
    browser.page = Some(browser.scripts.frame(page));
    browser.with(|scripts, page| scripts.tell(page, "resize"));
}

#[test]
fn can_be_switched_off() {
    let mut browser = Browser::new(false);
    let html = "<noscript><p>no</p></noscript><script>console.log(1)</script><div onclick='x()'>";
    browser.scripts.push(html);
    browser.scripts.end();
    browser.work();
    browser.click("div");
    assert!(!browser.scripts.is_running());
    assert!(browser.page.as_ref().unwrap().doc().find("p").is_some());
    assert_eq!(browser.log(), "");
    assert!(browser.scripts.is_complete());
}

#[test]
fn scripts_run_in_the_right_order() {
    let mut browser = Browser::new(true);
    browser.scripts.push(
        "<script>console.log('one', document.currentScript.tagName, document.readyState)</script>
        <script src=defer.js defer></script><script src=async.js async></script>
        <script src=block.js></script><p id=after></p>
        <script>console.log('last', !!document.getElementById('after'))
        document.addEventListener('DOMContentLoaded', e => console.log(e.type, document.readyState))
        window.onload = e => console.log(e.type, document.readyState, e.target === document)</script>",
    );
    browser.scripts.end();
    browser.work();
    assert_eq!(browser.log(), "one SCRIPT loading");
    assert!(browser.scripts.is_waiting() && browser.scripts.is_parsing());
    assert_eq!(browser.eval("document.getElementById('after')"), "null");
    let loads: Vec<_> = browser
        .seen
        .borrow()
        .loads
        .iter()
        .map(|l| l.2.clone())
        .collect();
    assert_eq!(loads[0], "https://example.com/dir/defer.js");
    browser.answer(
        "defer.js",
        Some("console.log('defer', document.currentScript.defer)"),
    );
    assert_eq!(browser.log(), "");
    browser.answer("block.js", Some("console.log('block')"));
    assert_eq!(
        browser.log(),
        "block|last true|defer true|DOMContentLoaded interactive"
    );
    browser.answer("async.js", Some("console.log('async')"));
    assert_eq!(browser.log(), "async|load complete true");
    assert!(browser.scripts.is_complete());
}

#[test]
fn scripts_wait_for_styles() {
    let mut browser = Browser::new(true);
    browser.seen.borrow_mut().waits_for_styles = true;
    browser.scripts.push("<script>console.log('run')</script>");
    browser.scripts.end();
    browser.work();
    assert_eq!(browser.log(), "");
    browser.seen.borrow_mut().waits_for_styles = false;
    browser.work();
    assert_eq!(browser.log(), "run");
}

#[test]
fn missing_scripts_do_not_stop_the_page() {
    let mut browser = Browser::open(
        "<script src=a.js onerror=\"console.log('error', event.type, this.tagName)\"></script>
        <script>console.log('next')</script>",
    );
    browser.answer("a.js", None);
    assert_eq!(browser.log(), "error error SCRIPT|next");
}

#[test]
fn errors_are_reported_and_the_rest_runs() {
    let browser = Browser::open(
        "<script>onerror = (text, file, line) => { console.log(text, line); return true }</script>
        <script>\n\nnothing.here</script><script>throw new Error('second')</script>
        <script>Promise.reject(new TypeError('late'));
        onunhandledrejection = e => { console.log(e.reason.message); e.preventDefault() }</script>",
    );
    let log = browser.log();
    let parts: Vec<_> = log.split('|').collect();
    assert!(
        parts[0].contains("ReferenceError") && parts[0].ends_with(" 3"),
        "{log}"
    );
    assert!(parts[1].contains("Error: second"), "{log}");
    assert_eq!(parts[2], "late");
}

#[test]
fn an_endless_script_ends() {
    let mut browser = Browser::open("<p>text</p>");
    browser.eval("1");
    let interrupter = browser.scripts.interrupter().unwrap();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        interrupter.interrupt();
    });
    let start = Instant::now();
    browser.eval("for (;;) {}");
    assert!(start.elapsed() < Duration::from_secs(5));
    let log = browser.log();
    assert!(log.contains("Uncaught"), "{log}");
    assert_eq!(
        browser.eval("document.querySelector('p').textContent"),
        "text"
    );
}

#[test]
fn modules_load_what_they_need() {
    let mut browser = Browser::open(
        "<script type=importmap>{\"imports\": {\"lib\": \"/lib.js\"}}</script>
        <script type=module>import { a } from './a.js'; import b from 'lib';
        console.log(a + b, import.meta.url, document.currentScript);
        import('./late.js').then(m => console.log(m.x))</script>
        <script>console.log('classic')</script><script nomodule>console.log('old')</script>",
    );
    assert_eq!(browser.log(), "classic");
    assert!(
        browser
            .seen
            .borrow()
            .loads
            .iter()
            .all(|l| l.1 == Wish::Module)
    );
    browser.answer("/dir/a.js", Some("import './deep.js'; export let a = 1"));
    browser.answer("/lib.js", Some("export default 2"));
    assert_eq!(browser.log(), "");
    browser.answer("/dir/deep.js", Some("console.log('deep')"));
    assert_eq!(
        browser.log(),
        "deep|3 https://example.com/dir/page.html?q#part null"
    );
    browser.answer("/late.js", Some("export let x = 'later'"));
    assert_eq!(browser.log(), "later");
}

#[test]
fn scripts_can_write_into_the_page() {
    let mut browser = Browser::open(
        "<body><p>a</p><script>document.write('<b>x</b><script>document.write(\"<i>y</i>\")<\\/script><u>z')
        </script><p>b</p>",
    );
    assert_eq!(browser.log(), "");
    let text = browser
        .eval("[...document.body.querySelectorAll('p, b, i, u')].map(e => e.localName).join()");
    assert_eq!(text, "p,b,i,u,p");
    browser.eval("document.write('late')");
    assert!(browser.log().contains("ignored"));
}

#[test]
fn inserted_scripts_run_once() {
    let mut browser = Browser::open(
        "<div></div><script>
        let s = document.createElement('script'); s.textContent = 'console.log(1)';
        document.body.append(s); document.body.append(s); document.body.append(s.cloneNode(true));
        document.querySelector('div').innerHTML = '<script>console.log(2)<\\/script>';
        let f = document.createElement('script'); f.src = '/file.js';
        f.onload = () => console.log('loaded'); document.head.appendChild(f);
        console.log('end')</script>",
    );
    assert_eq!(browser.log(), "1|end");
    browser.answer("/file.js", Some("console.log('file')"));
    assert_eq!(browser.log(), "file|loaded");
}

#[test]
fn nodes_can_be_changed() {
    check(
        "<div id=a class='x y'><p>one</p>two<!--three--></div>",
        &[
            (
                "let d = document.getElementById('a'); d.childNodes.length",
                "3",
            ),
            (
                "d.children.length + d.firstChild.nodeName + d.lastChild.data",
                "1Pthree",
            ),
            ("d.textContent", "onetwo"),
            ("d.innerHTML", "<p>one</p>two<!--three-->"),
            (
                "d === document.getElementById('a') && d === document.querySelector('.x.y')",
                "true",
            ),
            (
                "let n = document.createElement('SPAN'); n.append('t', d.firstChild); n.outerHTML",
                "<span>t<p>one</p></span>",
            ),
            (
                "d.insertBefore(n, d.firstChild) === n && d.innerHTML",
                "<span>t<p>one</p></span>two<!--three-->",
            ),
            (
                "d.replaceChildren(); d.outerHTML",
                "<div id=\"a\" class=\"x y\"></div>",
            ),
            (
                "d.classList.add('z'); d.classList.toggle('x'); d.className + d.classList.contains('z')",
                "y ztrue",
            ),
            (
                "d.dataset.fooBar = 1; d.getAttribute('data-foo-bar') + 'fooBar' in d.dataset",
                "false",
            ),
            (
                "d.title = 'T'; d.getAttribute('title') + d.hasAttribute('id')",
                "Ttrue",
            ),
            (
                "d.style.color = 'red'; d.style.setProperty('--x', '1'); d.getAttribute('style')",
                "color: red; --x: 1;",
            ),
            ("d.style.backgroundColor === '' && d.style.color", "red"),
            (
                "d.insertAdjacentHTML('beforeend', '<i>1</i><i>2</i>'); d.querySelectorAll('i').length",
                "2",
            ),
            (
                "d.querySelector('i').closest('div') === d && d.lastChild.matches('i + i')",
                "true",
            ),
            (
                "d.innerHTML = '<ul><li>a<li>b</ul>'; document.getElementsByTagName('li').length",
                "2",
            ),
            (
                "let live = d.getElementsByTagName('li'); d.firstChild.append(document.createElement('li')); live.length",
                "3",
            ),
            (
                "d.removeAttribute('class'); d.className === '' && !d.hasAttribute('class')",
                "true",
            ),
            (
                "d instanceof HTMLDivElement && d instanceof Node && Object.prototype.toString.call(d)",
                "[object HTMLDivElement]",
            ),
            (
                "try { d.appendChild(document.documentElement) } catch (e) { e.name + e.code + (e instanceof DOMException) }",
                "HierarchyRequestError3true",
            ),
            (
                "try { document.querySelector('a[') } catch (e) { e.name }",
                "SyntaxError",
            ),
            (
                "d.appendChild({})",
                "throws TypeError: parameter 1 is not of type 'Node' (test:1:3)",
            ),
            (
                "d.isConnected + ',' + n.isConnected + ',' + document.contains(d)",
                "true,false,true",
            ),
            ("d.compareDocumentPosition(d.firstChild)", "20"),
            ("d.remove(); document.getElementById('a')", "null"),
        ],
    );
}

#[test]
fn documents_tell_about_themselves() {
    check(
        "<!doctype html><title> A  title </title><body><a href='../x?y#z'>l</a><img src=i.png><form name=f><input name=q></form>",
        &[
            ("document.title", "A title"),
            (
                "document.title = 'New'; document.querySelector('title').text",
                "New",
            ),
            (
                "document.doctype.name + document.compatMode + document.nodeType",
                "htmlCSS1Compat9",
            ),
            (
                "document.URL === location.href && location.pathname + location.search + location.hash",
                "/dir/page.html?q#part",
            ),
            (
                "document.links[0].href + document.links[0].hash",
                "https://example.com/x?y#z#z",
            ),
            (
                "document.images.length + document.forms.f.elements.q.name",
                "1q",
            ),
            (
                "document.defaultView === window && window === self && globalThis === window",
                "true",
            ),
            (
                "document.characterSet + document.contentType",
                "UTF-8text/html",
            ),
            (
                "navigator.userAgent + navigator.language + navigator.webdriver",
                "Fang/1de-DEfalse",
            ),
            (
                "innerWidth + 'x' + innerHeight + devicePixelRatio",
                "800x6001",
            ),
            ("new URL('a?b=c', location).searchParams.get('b')", "c"),
            (
                "typeof fetch + typeof XMLHttpRequest + typeof localStorage",
                "undefinedundefinedundefined",
            ),
        ],
    );
}

#[test]
fn cookies_go_through_the_page() {
    let mut browser = Browser::open("<script>document.cookie = 'a=1; Path=/'</script>");
    assert_eq!(browser.seen.borrow().cookies, ["a=1; Path=/"]);
    assert_eq!(browser.eval("document.cookie"), "a=1; Path=/");
}

#[test]
fn events_go_through_the_tree() {
    let mut browser = Browser::open(
        "<div onclick=\"console.log('attribute', this.tagName, event.target.tagName)\"><button>b</button></div>
        <script>let b = document.querySelector('button'), d = b.parentNode;
        let log = e => console.log(e.type, e.eventPhase, e.currentTarget === window ? 'window' : e.currentTarget.nodeName, e.isTrusted);
        addEventListener('click', log, true); d.addEventListener('click', log, { capture: true, once: true });
        b.addEventListener('click', log); b.addEventListener('click', log); document.addEventListener('click', log);
        </script>",
    );
    browser.click("button");
    assert_eq!(
        browser.log(),
        "click 1 window true|click 1 DIV true|click 2 BUTTON true|attribute DIV BUTTON|click 3 #document true"
    );
    browser.eval("b.addEventListener('click', e => { e.stopPropagation(); e.preventDefault(); console.log(e.defaultPrevented) }); b.click()");
    assert_eq!(
        browser.log(),
        "click 1 window false|click 2 BUTTON false|true"
    );
    let text = "let c = new CustomEvent('own', { detail: 5, bubbles: true, cancelable: true });
        document.addEventListener('own', e => { console.log(e.detail); e.preventDefault() }); b.dispatchEvent(c)";
    assert_eq!(browser.eval(text), "false");
    assert_eq!(browser.log(), "5");
}

#[test]
fn a_click_does_what_the_element_means() {
    let mut browser = Browser::open(
        "<a href=/x>l</a><form><input type=checkbox><button>go</button></form>
        <script>let box = document.querySelector('input'), a = document.querySelector('a');
        box.onchange = () => console.log('change', box.checked)</script>",
    );
    browser.click("a");
    assert_eq!(browser.seen.borrow().activated.len(), 1);
    browser.eval("a.onclick = () => false");
    browser.click("a");
    assert_eq!(browser.seen.borrow().activated.len(), 1);
    browser.click("input");
    assert_eq!(browser.log(), "change true");
    browser.eval("box.onclick = e => e.preventDefault()");
    browser.click("input");
    assert_eq!(browser.log(), "");
    assert_eq!(browser.eval("box.checked"), "true");
    browser.click("button");
    assert_eq!(browser.seen.borrow().sent.len(), 1);
    browser.eval("document.querySelector('form').onsubmit = e => { console.log(e.submitter.type); return false }");
    browser.click("button");
    assert_eq!(browser.seen.borrow().sent.len(), 1);
    assert_eq!(browser.log(), "submit");
}

#[test]
fn the_mouse_and_keys_are_heard() {
    let mut browser = Browser::open(
        "<input><p>text</p><script>let i = document.querySelector('input');
        for (let n of ['mousedown', 'mouseup', 'click', 'mouseover', 'mousemove'])
            document.querySelector('p').addEventListener(n, e => console.log(n, e.clientY));
        i.onkeydown = e => { console.log(e.key, e.code, e.keyCode, e.ctrlKey); return e.key != 'x' };
        i.onfocus = () => console.log('focus'); i.onblur = () => console.log('blur')</script>",
    );
    let y: f32 = browser
        .eval("document.querySelector('p').getBoundingClientRect().top")
        .parse()
        .unwrap();
    let press = Press {
        y,
        clicks: 1,
        ..Press::default()
    };
    let (page, _) = browser.scripts.press(browser.page.take().unwrap(), press);
    let (page, _) = browser.scripts.release(page, press);
    browser.page = Some(browser.scripts.point(page, Some(press), true));
    let expected = ["mousedown", "mouseup", "click", "mouseover", "mousemove"];
    let expected: Vec<_> = expected.iter().map(|n| format!("{n} {y}")).collect();
    assert_eq!(browser.log(), expected.join("|"));
    browser.eval("i.focus()");
    let mut key = |key, number| {
        let stroke = Stroke {
            key,
            code: "KeyX",
            number,
            ..Stroke::default()
        };
        let (page, allowed) = browser.scripts.key(browser.page.take().unwrap(), stroke);
        browser.page = Some(page);
        allowed
    };
    assert!(key("a", 65));
    assert!(!key("x", 88));
    assert_eq!(browser.log(), "focus|a KeyX 65 false|x KeyX 88 false");
    assert_eq!(browser.eval("document.activeElement === i"), "true");
    browser.eval("i.blur()");
    assert_eq!(browser.log(), "blur");
    assert_eq!(
        browser.eval("document.activeElement === document.body"),
        "true"
    );
}

#[test]
fn tasks_and_jobs_have_an_order() {
    let browser = Browser::open(
        "<script>setTimeout(() => console.log('timer'), 0);
        Promise.resolve().then(() => console.log('job')); queueMicrotask(() => console.log('micro'));
        let n = 0, id = setInterval(() => { console.log('i'); if (++n == 3) clearInterval(id) }, 5);
        clearTimeout(setTimeout(() => console.log('never'), 1));
        setTimeout((a, b) => console.log(a + b), 40, 1, 2); setTimeout('console.log(\"text\")', 60);
        console.log('now')</script>",
    );
    assert_eq!(browser.log(), "now|job|micro|timer|i|i|i|3|text");
}

#[test]
fn frames_run_when_there_is_a_picture() {
    let mut browser = Browser::open(
        "<script>requestAnimationFrame(t => { console.log(typeof t); requestAnimationFrame(() => console.log('second')) });
        cancelAnimationFrame(requestAnimationFrame(() => console.log('never')))</script>",
    );
    assert_eq!(browser.log(), "");
    assert!(browser.scripts.wants_frame());
    browser.with(Scripts::frame);
    assert_eq!(browser.log(), "number");
    browser.with(Scripts::frame);
    assert_eq!(browser.log(), "second");
    assert!(!browser.scripts.wants_frame());
}

#[test]
fn links_tell_when_their_sheet_is_there() {
    let mut browser = Browser::open(
        "<link rel=preload as=style href=a.css onload=\"this.onload=null; this.rel='stylesheet'; console.log('loaded')\">",
    );
    let link = browser.node("link");
    browser.seen.borrow_mut().touched.clear();
    browser.seen.borrow_mut().arrived.push((link, true));
    browser.work();
    assert_eq!(browser.log(), "loaded");
    let touched = Touch::Attribute(link, "rel".into());
    assert!(browser.seen.borrow().touched.contains(&touched));
    browser.seen.borrow_mut().arrived.push((link, true));
    browser.work();
    assert_eq!(browser.log(), "");
}

#[test]
fn changes_are_observed() {
    let mut browser = Browser::open(
        "<div></div><script>let d = document.querySelector('div');
        let o = new MutationObserver(list => console.log(list.map(r => r.type + (r.attributeName || r.addedNodes.length)).join()));
        o.observe(d, { childList: true, attributes: true, subtree: true, characterData: true });
        d.append('a', 'b'); d.id = 'x'; d.firstChild.data = 'c'; console.log('end')</script>",
    );
    assert_eq!(browser.log(), "end|childList2,attributesid,characterData0");
    browser.eval("o.disconnect(); d.id = 'y'");
    assert_eq!(browser.log(), "");
}

#[test]
fn elements_can_be_custom() {
    let browser = Browser::open(
        "<my-box a=1></my-box><script>
        class Box extends HTMLElement {
            static observedAttributes = ['a'];
            constructor() { super(); this.n = 1 }
            connectedCallback() { console.log('in', this.n) }
            disconnectedCallback() { console.log('out') }
            attributeChangedCallback(name, old, now) { console.log(name, old, now) }
        }
        customElements.define('my-box', Box);
        let b = document.querySelector('my-box'); b.setAttribute('a', 2); b.remove();
        console.log(new Box() instanceof HTMLElement, document.createElement('my-box').n)</script>",
    );
    assert_eq!(browser.log(), "a null 1|in 1|a 1 2|out|true 1");
}

#[test]
fn controls_can_be_read_and_changed() {
    check(
        "<form><input name=t value=a required><textarea name=u>b</textarea>
        <select name=s><option>1<option value=two selected>2</select><input type=checkbox name=c checked></form>",
        &[
            ("let f = document.forms[0], e = f.elements; e.length", "4"),
            ("e.t.value + e.u.value + e.s.value + e.s.selectedIndex + e.c.checked", "abtwo1true"),
            ("e.t.value = 'new'; e.t.value + e.t.getAttribute('value') + e.t.defaultValue", "newaa"),
            ("e.s.selectedIndex = 0; e.s.value + e.s.options[1].selected", "1false"),
            ("[...new FormData(f)].join('|')", "t,new|u,b|s,1|c,on"),
            ("e.t.value = ''; f.checkValidity() + ',' + e.t.validity.valueMissing", "false,true"),
            ("e.u.setCustomValidity('bad'); e.u.validity.customError + e.u.validationMessage", "truebad"),
            ("f.reset(); e.t.value + e.s.value", "atwo"),
            ("e.t.form === f && e.t.type + e.s.type + e.u.type", "textselect-onetextarea"),
        ],
    );
}

#[test]
fn trees_can_be_read_and_walked() {
    check(
        "<template><b>t</b></template><p>a<i>b</i>c</p>",
        &[
            (
                "let t = document.querySelector('template'); t.content.firstChild.outerHTML + t.childNodes.length",
                "<b>t</b>0",
            ),
            ("document.importNode(t.content, true).textContent", "t"),
            (
                "let p = document.querySelector('p'); let w = document.createTreeWalker(p, NodeFilter.SHOW_TEXT); let s = ''; while (w.nextNode()) s += w.currentNode.data; s",
                "abc",
            ),
            (
                "let r = document.createRange(); r.selectNodeContents(p); r.toString() + r.startOffset + r.endOffset",
                "abc03",
            ),
            (
                "new DOMParser().parseFromString('<title>x</title><p>y', 'text/html').title",
                "x",
            ),
            (
                "r.createContextualFragment('<u>1</u>').firstChild.localName",
                "u",
            ),
            ("p.normalize(); p.cloneNode(true).isEqualNode(p)", "true"),
        ],
    );
}

#[test]
fn boxes_are_measured() {
    check(
        "<div>x</div>",
        &[
            (
                "let d = document.querySelector('div'); let r = d.getBoundingClientRect(); r.width + ',' + r.height + ',' + r.right",
                "100,10,100",
            ),
            (
                "d.offsetWidth + d.offsetHeight + d.getClientRects().length",
                "111",
            ),
            (
                "getComputedStyle(d).display + getComputedStyle(d).getPropertyValue('display')",
                "blockblock",
            ),
            (
                "scrollTo(0, 50); scrollY + document.documentElement.scrollTop",
                "100",
            ),
            ("document.documentElement.scrollHeight", "2000"),
        ],
    );
}

#[test]
fn addresses_can_be_changed() {
    let mut browser = Browser::open("<p>");
    browser.eval("location.href = '/next'; location.assign('https://other.example/')");
    browser.eval("location.href = 'javascript:console.log(1)'");
    let seen = browser.seen.borrow();
    assert_eq!(
        seen.visits,
        ["https://example.com/next", "https://other.example/"]
    );
}

#[test]
fn removed_nodes_are_freed() {
    let mut browser = Browser::open("<div id=host></div><script>var kept</script>");
    let room = Document::new().room();
    let count = |browser: &mut Browser| {
        browser.with(Scripts::rest);
        browser.scripts.give(browser.page.take().unwrap());
        let count = browser.scripts.task(|vm| {
            let nodes = room - doc(vm).room();
            Ok((nodes, world(vm).counts()))
        });
        browser.page = Some(browser.scripts.take());
        count
    };
    let (nodes, _) = count(&mut browser);
    let text = "for (let i = 0; i < 2000; i++) {
        let d = document.createElement('div'); d.innerHTML = '<p><b>x</b></p>';
        d.self = d; d.firstChild.back = d; d.onclick = () => d; d.classList.add('a'); d.style.color = 'red';
        d.firstChild.addEventListener('click', () => d);
        document.getElementById('host').append(d); d.getBoundingClientRect(); d.remove();
        if (i == 5) kept = d.firstChild.firstChild }";
    assert_eq!(browser.eval(text), "undefined");
    let (after, (objects, things)) = count(&mut browser);
    // The tree of `kept` has four nodes.
    assert_eq!(after, nodes + 4);
    assert!(
        objects < 20 && things < 20,
        "{objects} objects, {things} things"
    );
    // A node keeps the whole tree and what scripts have written there.
    assert_eq!(
        browser.eval("kept.parentNode.back.self === kept.parentNode.parentNode"),
        "true"
    );
    browser.eval("kept = null");
    let (last, _) = count(&mut browser);
    assert_eq!(last, nodes);
}

#[test]
fn hostile_pages_have_limits() {
    let mut browser = Browser::open("<p>");
    let text = "try { for (;;) setTimeout(() => {}, 1e9) } catch (e) { e.name }";
    assert_eq!(browser.eval(text), "RangeError");
    let text = "let d = document.createElement('div'), n = 0;
        try { for (;;) { let c = document.createElement('div'); c.append(d); d = c; n++; if (n > 1e5) break } } catch (e) {}
        document.body.append(d); d.outerHTML.length > 0 && d.textContent.length";
    assert_eq!(browser.eval(text), "0");
}
