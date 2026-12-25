//! Uses the browser like a person would, but without a window. With `FANG_SHOTS` set to a folder,
//! pictures of what it looks like are saved there.

mod address_bar;
mod context;
mod downloads;
mod forms;
mod passwords;
mod private;
mod scripts;
mod shields;
mod sleep;

use super::*;
use crate::test::{TempDir, answer, serve, serve_pieces};
use fang_paint::Canvas;
use fang_store::Store;
use fang_ui::Look;
use std::path::Path;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, channel};
use winit::keyboard::{Key, NamedKey};

const CTRL: ModifiersState = ModifiersState::CONTROL;
const SHIFT: ModifiersState = ModifiersState::SHIFT;

/// The files and cookies that all tests share must not be cleared while others count on them.
static SHARED: Mutex<()> = Mutex::new(());

const LONG: Duration = Duration::from_secs(20);

struct Browser {
    app: App,
    events: Receiver<Event>,
}

impl Browser {
    fn start(dir: &Path, address: Option<&str>) -> Self {
        Self::with(Profile::open(dir).unwrap(), address)
    }

    fn start_private(dir: &Path) -> Self {
        Self::with(Profile::private(Some(dir)).unwrap(), None)
    }

    fn with(profile: Profile, address: Option<&str>) -> Self {
        let (sender, events) = channel();
        let sender = Mutex::new(sender);
        let send: SendEvent = Arc::new(move |event| {
            let _ = sender.lock().unwrap().send(event);
        });
        let url = address.map(|address| Url::parse(address).unwrap());
        let app = App::new(profile, url, send);
        let mut browser = Self { app, events };
        browser.settle();
        browser
    }

    fn next_event(&mut self) {
        let event = self.events.recv_timeout(LONG);
        self.app.event(event.expect("something never finished"));
    }

    /// Waits until everything is loaded, saved and shown.
    fn settle(&mut self) {
        loop {
            // The window would do this.
            self.app.show_page(LONG);
            let (done, is_done) = channel();
            self.app
                .worker
                .ask(|_| Ok(()), move |_, ()| done.send(()).unwrap());
            let mut events = 0;
            while is_done.try_recv().is_err() {
                self.next_event();
                events += 1;
            }
            let loading = self.app.tabs.list().iter().any(|tab| tab.request.is_some());
            let page = self.app.tabs.current().loaded.as_ref();
            let pictures = page.is_some_and(|page| page.waiting > 0);
            // A key does not wait long for a page, but tests do.
            let busy = page.is_some_and(|page| page.hung_at().is_some());
            if events == 1 && !loading && !pictures && !busy {
                return;
            }
        }
    }

    /// Waits until everything is saved, even while a page is loading.
    fn settle_store(&mut self) {
        let (done, is_done) = channel();
        self.app.worker.run(move |_| {
            done.send(()).unwrap();
            Ok(())
        });
        is_done.recv().unwrap();
    }

    fn press(&mut self, modifiers: ModifiersState, key: &str) {
        self.app.modifiers_changed(modifiers);
        let named = match key {
            "Enter" => Some(NamedKey::Enter),
            "Escape" => Some(NamedKey::Escape),
            "Tab" => Some(NamedKey::Tab),
            "Delete" => Some(NamedKey::Delete),
            "Backspace" => Some(NamedKey::Backspace),
            "Down" => Some(NamedKey::ArrowDown),
            "Up" => Some(NamedKey::ArrowUp),
            "Right" => Some(NamedKey::ArrowRight),
            "Space" => Some(NamedKey::Space),
            "End" => Some(NamedKey::End),
            "PageDown" => Some(NamedKey::PageDown),
            "F3" => Some(NamedKey::F3),
            "F5" => Some(NamedKey::F5),
            "F11" => Some(NamedKey::F11),
            _ => None,
        };
        match named {
            Some(named) => self.app.key(&Key::Named(named), None),
            None => self.app.key(&Key::Character(key.into()), Some(key)),
        }
        if key != "Tab" {
            self.app.modifiers_changed(ModifiersState::empty());
        }
        self.settle();
    }

    fn type_text(&mut self, text: &str) {
        for char in text.chars() {
            self.press(ModifiersState::empty(), &char.to_string());
        }
    }

    fn go(&mut self, address: &str) {
        self.press(CTRL, "l");
        self.app.address.set(address);
        self.press(ModifiersState::empty(), "Enter");
    }

    fn click(&mut self, (x, y): (f32, f32), button: Button) {
        self.app.mouse_moved(x, y);
        self.app.show_page(LONG);
        self.app.mouse_down(button);
        if button == Button::Left {
            self.app.mouse_up();
        }
        self.app.last_click = None;
        self.settle();
    }

    /// Where a text or button is, in menus, dialogs and our own pages.
    fn find(&self, wanted: &str) -> Option<(f32, f32)> {
        self.places(wanted).pop()
    }

    /// Every place with this text; what lies on top is last.
    fn places(&self, wanted: &str) -> Vec<(f32, f32)> {
        let is_it = |look: &Look| match look {
            Look::Text { text: label, .. }
            | Look::Button { label, .. }
            | Look::Check { label, .. }
            | Look::Choice { label, .. }
            | Look::Item { label, .. } => label == wanted,
            Look::Marked { text, .. } => *text == wanted,
            _ => false,
        };
        let middle =
            |area: fang_layout::Rect| (area.x + area.width / 2.0, area.y + area.height / 2.0);
        let mut places = Vec::new();
        for element in self.app.inner_elements() {
            if is_it(&element.look) {
                let (x, y) = middle(element.area);
                places.push((x, y + self.app.top()));
            }
        }
        for element in self.app.panels() {
            if is_it(&element.look) {
                places.push(middle(element.area));
            }
        }
        places
    }

    fn click_on(&mut self, wanted: &str) {
        let place = self.find(wanted);
        let place = place.unwrap_or_else(|| panic!("{wanted:?} is not there"));
        self.click(place, Button::Left);
    }

    fn click_button(&mut self, hit: Hit) {
        let area = self.app.chrome_area(hit).unwrap();
        self.click((area.x + 10.0, area.y + 10.0), Button::Left);
    }

    /// The middle of a tab.
    fn tab(&self, index: usize) -> (f32, f32) {
        let area = self.app.with_state(|state| state.slot(index));
        (area.x + 18.0, area.y + 10.0)
    }

    fn addresses(&self) -> Vec<&str> {
        let tabs = self.app.tabs.list().iter();
        tabs.map(|tab| tab.url().map_or("", Url::as_str)).collect()
    }

    fn address(&self) -> &str {
        self.app.tabs.current().url().map_or("", Url::as_str)
    }

    fn notices(&self) -> usize {
        self.app.notices.len()
    }

    /// Closes the browser like a click on its cross.
    fn close(mut self) {
        self.app.finish();
    }

    /// Ends the browser as if it had crashed after its last regular save.
    fn crash(mut self) {
        self.app.save();
        self.app.worker.finish();
    }

    fn picture(&mut self, name: &str) -> Vec<u32> {
        let (width, height) = (self.app.size.0 as usize, self.app.size.1 as usize);
        let mut pixels = vec![0; width * height];
        let mut canvas = Canvas {
            pixels: &mut pixels,
            width,
            height,
        };
        self.app.prepare(LONG);
        self.app.draw(&mut canvas, 1.0);
        if let Some(folder) = std::env::var_os("FANG_SHOTS") {
            let file = std::fs::File::create(Path::new(&folder).join(name)).unwrap();
            let bytes: Vec<u8> = pixels
                .iter()
                .flat_map(|pixel| [(pixel >> 16) as u8, (pixel >> 8) as u8, *pixel as u8])
                .collect();
            let mut encoder = png::Encoder::new(file, width as u32, height as u32);
            encoder.set_color(png::ColorType::Rgb);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&bytes).unwrap();
        }
        pixels
    }
}

fn store(dir: &TempDir) -> Store {
    Store::open(dir.path()).unwrap().store
}

/// A page with its own path as title, a heading, and many lines.
fn site() -> String {
    serve(|path| {
        let lines: String = (1..200).map(|n| format!("<p>Satır {n}")).collect();
        format!("<title>Sayfa {path}</title><h1>Işık {path}</h1><a href='/next'>next</a>{lines}")
    })
}

#[test]
fn remembers_typed_visits_and_titles() {
    let (dir, site) = (TempDir::new(), site());
    let mut browser = Browser::start(dir.path(), None);
    browser.go(&format!("{site}/a"));
    browser.press(ModifiersState::empty(), "F5");
    browser.click_link("next");
    browser.press(ModifiersState::ALT, "x");
    browser.app.travel(false);
    browser.settle();
    browser.close();
    let visits = store(&dir).history("", 0..i64::MAX, 0, 10).unwrap();
    let seen: Vec<_> = visits.iter().map(|visit| visit.title.as_str()).collect();
    // Neither a reload nor going back is a new visit.
    assert_eq!(seen, ["Sayfa /next", "Sayfa /a"]);
}

impl Browser {
    fn click_link(&mut self, part: &str) {
        let place = self.move_to_link(part);
        self.click(place, Button::Left);
    }

    /// Looks with the mouse for a link of the page.
    fn move_to_link(&mut self, part: &str) -> (f32, f32) {
        for y in (self.app.top() as u16..self.app.size.1 as u16).step_by(4) {
            self.app.mouse_moved(12.0, y.into());
            self.app.show_page(LONG);
            let link = self.app.link();
            if link.is_some_and(|link| link.as_str().contains(part)) {
                return (12.0, y.into());
            }
        }
        panic!("no link to {part}");
    }

    /// Clicks a line at the top of a page of plain text.
    fn click_line(&mut self, line: u8) {
        let y = self.app.top() + 17.0 + 18.4 * f32::from(line);
        self.click((12.0, y), Button::Left);
    }
}

#[test]
fn shows_searches_and_deletes_history() {
    let (dir, site) = (TempDir::new(), site());
    {
        let mut store = store(&dir);
        let now = now();
        for (hours, title) in [(26, "Dünkü <b>sayfa</b>"), (50, "Eski sayfa"), (60, "")] {
            let url = format!("https://ornek{hours}.test/yol?a=1&b=<i>");
            store
                .add_visit(&url, title, now - hours * 3_600_000, false)
                .unwrap();
        }
    }
    let mut browser = Browser::start(dir.path(), None);
    for path in ["/bir", "/iki", "/uc"] {
        browser.go(&format!("{site}{path}"));
    }
    browser.press(CTRL, "h");
    assert_eq!(browser.address(), "fang://history");
    // What looks like HTML in a title is only text.
    assert!(browser.find("Dünkü <b>sayfa</b>").is_some());
    browser.picture("history.png");
    browser.type_text("DUNKU");
    assert!(browser.find("Sayfa /bir").is_none());
    browser.picture("history-search.png");
    browser.press(CTRL, "a");
    browser.press(ModifiersState::empty(), "Delete");
    assert!(browser.find("Sayfa /bir").is_some());

    // The bin at the end of the row.
    let (_, y) = browser.find("Sayfa /iki").unwrap();
    let (x, width) = browser.app.column();
    browser.click((x + width - 20.0, y), Button::Left);
    assert!(browser.find("Sayfa /iki").is_none());

    let place = browser.find("Sayfa /bir").unwrap();
    browser.click(place, Button::Right);
    browser.picture("history-menu.png");
    browser.click_on(strings().more_from_site);
    assert!(browser.find("Eski sayfa").is_none());
    browser.click_on("Sayfa /bir");
    assert_eq!(browser.address(), format!("{site}/bir"));
    browser.close();
    assert!(
        store(&dir)
            .history("iki", 0..i64::MAX, 0, 9)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn reads_long_history_in_parts() {
    let dir = TempDir::new();
    {
        let mut store = store(&dir);
        let start = now();
        for index in 0..400 {
            let url = format!("https://a.test/{index}");
            store.add_visit(&url, &url, start - index, false).unwrap();
        }
    }
    let mut browser = Browser::start(dir.path(), None);
    browser.go("fang://history");
    let height = browser.app.page_height();
    browser.app.focus = Focus::Page;
    for _ in 0..5 {
        browser.press(ModifiersState::empty(), "End");
    }
    assert!(browser.app.page_height() > 2.0 * height);
    assert!(browser.find("https://a.test/399").is_some());
    // Only what is visible is put together.
    assert!(browser.app.inner_elements().len() < 200);
}

#[test]
fn bookmarks_a_page_and_edits_it() {
    let (dir, site) = (TempDir::new(), site());
    let text = strings();
    let mut browser = Browser::start(dir.path(), None);
    browser.picture("new-tab.png");
    browser.go(&format!("{site}/a"));
    assert_eq!(browser.app.current_mark(), None);
    browser.press(CTRL, "d");
    assert!(browser.app.current_mark().is_some());
    browser.type_text("Güzel <u>");
    browser.click_on(text.bar_folder);
    browser.picture("bookmark-bubble.png");
    browser.click_on(text.other_folder);
    browser.click_on(text.done);
    browser.close();
    let marks = store(&dir).bookmarks(fang_store::OTHER).unwrap();
    assert_eq!(marks[0].title, "Güzel <u>");

    let mut browser = Browser::start(dir.path(), Some(&format!("{site}/a")));
    assert!(browser.app.current_mark().is_some());
    browser.press(CTRL | SHIFT, "b");
    browser.picture("bookmarked.png");
    browser.click_button(Hit::BarOther);
    browser.picture("bar-folder.png");
    browser.click_on("Güzel <u>");
    assert_eq!(browser.address(), format!("{site}/a"));
    browser.click_button(Hit::Bookmark);
    browser.click_on(text.remove);
    assert_eq!(browser.app.current_mark(), None);
    browser.close();
    assert!(store(&dir).search_bookmarks("", 9).unwrap().is_empty());
}

#[test]
fn manages_bookmarks() {
    let dir = TempDir::new();
    let text = strings();
    {
        let mut store = store(&dir);
        for name in ["Bir", "İki", "Üç"] {
            let url = format!("https://{}.test/", fang_store::fold(name));
            store
                .add_bookmark(fang_store::TOOLBAR, name, Some(&url), 1)
                .unwrap();
        }
    }
    let mut browser = Browser::start(dir.path(), None);
    browser.press(CTRL | SHIFT, "o");
    browser.click_on(text.bar_folder);
    browser.click_on(text.new_folder);
    browser.type_text("Haberler");
    browser.picture("bookmark-folder.png");
    browser.press(ModifiersState::empty(), "Enter");
    browser.picture("bookmarks.png");
    let place = browser.find("Haberler").unwrap();
    browser.click(place, Button::Right);
    browser.click_on(text.move_up);
    let place = browser.find("Bir").unwrap();
    browser.click(place, Button::Right);
    browser.click_on(text.edit);
    browser.press(ModifiersState::empty(), "Tab");
    browser
        .app
        .editor_field()
        .unwrap()
        .set("javascript:alert(1)");
    browser.click_on(text.bar_folder);
    browser.picture("bookmark-edit.png");
    browser.click_on("Haberler");
    browser.press(ModifiersState::empty(), "Enter");
    let titles = |marks: &[Bookmark]| {
        let titles = marks.iter().map(|mark| mark.title.clone());
        titles.collect::<Vec<_>>().join(",")
    };
    assert_eq!(titles(&browser.app.bar), "İki,Haberler,Üç");
    browser.click_on("Haberler");
    assert!(browser.find("Bir").is_some());
    let folder = browser.app.bar[1].id;
    browser.app.act(Action::DeleteMark(folder));
    browser.settle();
    browser.picture("delete-folder.png");
    browser.click_on(text.cancel);
    assert_eq!(browser.app.bar.len(), 3);
    // The search looks into all folders.
    browser.press(CTRL, "f");
    browser.type_text("test");
    assert!(browser.find("Bir").is_some() && browser.find("İki").is_some());
    assert_eq!(
        store(&dir).find_bookmark("https://bir.test/").unwrap(),
        Some(3),
        "an address that is not a web page was taken"
    );
    browser.app.act(Action::DeleteMark(folder));
    browser.settle();
    browser.press(ModifiersState::empty(), "Enter");
    assert_eq!(titles(&browser.app.bar), "İki,Üç");
}

#[test]
fn imports_and_exports_bookmarks() {
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), None);
    let file = dir.path().join("in.html");
    let html = "<DL><p><DT><H3>Dış</H3><DL><p><DT><A HREF=\"https://a.test/\">Işık &amp; ses</A>
        <DT><A HREF=\"javascript:alert(1)\">kötü</A></DL><p></DL>";
    std::fs::write(&file, html).unwrap();
    browser.app.import_from(file);
    browser.settle();
    browser.app.import_from(dir.path().join("missing.html"));
    browser.settle();
    assert_eq!(browser.notices(), 2);
    let out = dir.path().join("out.html");
    browser.app.export_to(out.clone());
    browser.settle();
    let html = std::fs::read_to_string(out).unwrap();
    assert!(html.contains("Işık &amp; ses") && html.contains("https://a.test/"));

    // An imported script is a bookmark that opens nothing.
    browser.press(CTRL | SHIFT, "o");
    browser.type_text("kötü");
    let before = browser.address().to_owned();
    browser.click_on("kötü");
    assert_eq!(browser.address(), before);
}

#[test]
fn restores_tabs_without_loading_them() {
    let dir = TempDir::new();
    let loads = Arc::new(Mutex::new(Vec::new()));
    let seen = loads.clone();
    let site = serve(move |path| {
        seen.lock().unwrap().push(path.to_owned());
        format!("<title>T {path}</title>{}", "<p>x".repeat(300))
    });
    let mut browser = Browser::start(dir.path(), Some(&format!("{site}/a")));
    browser.app.scroll_to(700.0);
    for path in ["/b", "/c"] {
        browser.press(CTRL, "t");
        browser.go(&format!("{site}{path}"));
    }
    browser.app.act(Action::Pin(1));
    browser.close();

    loads.lock().unwrap().clear();
    let mut browser = Browser::start(dir.path(), None);
    let want = ["/b", "/a", "/c"].map(|path| format!("{site}{path}"));
    assert_eq!(browser.addresses(), want);
    assert!(browser.app.tabs.list()[0].pinned);
    assert_eq!(*loads.lock().unwrap(), ["/c"], "only the visible tab loads");
    assert_eq!(browser.app.tabs.list()[1].title(), Some("T /a"));
    assert!(browser.app.tabs.list()[1].loaded.is_none());
    browser.click(browser.tab(1), Button::Left);
    assert_eq!(browser.app.tabs.current().scroll, 700.0);
    assert_eq!(*loads.lock().unwrap(), ["/c", "/a"]);
    let visits = |browser: Browser| {
        browser.close();
        store(&dir).history("", 0..i64::MAX, 0, 9).unwrap().len()
    };
    // Coming back is not a visit.
    assert_eq!(visits(browser), 3);
}

#[test]
fn restores_tabs_after_a_crash_but_not_twice() {
    let (dir, site) = (TempDir::new(), site());
    let address = format!("{site}/a");
    let mut browser = Browser::start(dir.path(), Some(&address));
    browser.crash();
    browser = Browser::start(dir.path(), None);
    assert_eq!((browser.address(), browser.notices()), (&*address, 0));
    // It crashes again before anything was saved, so the page may be the reason.
    browser.app.worker.finish();
    browser = Browser::start(dir.path(), None);
    assert_eq!((browser.address(), browser.notices()), ("", 1));
    browser.picture("restore.png");
    // Even a third crash does not lose the tabs.
    browser.crash();
    browser = Browser::start(dir.path(), None);
    assert_eq!(browser.notices(), 1);
    browser.click_on(strings().restore);
    assert!(browser.addresses().contains(&&*address));
    assert_eq!(browser.notices(), 0);
    browser.close();
}

#[test]
fn keeps_no_tabs_if_not_wanted() {
    let (dir, site) = (TempDir::new(), site());
    let mut browser = Browser::start(dir.path(), Some(&format!("{site}/a")));
    browser.app.act(Action::Set(Settings {
        restore: false,
        ..browser.app.settings
    }));
    browser.close();
    let last = store(&dir).begin_session().unwrap();
    assert!(last.windows[0].tabs.is_empty());
}

#[test]
fn saves_only_after_changes() {
    let (dir, site) = (TempDir::new(), site());
    let mut browser = Browser::start(dir.path(), Some(&format!("{site}/a")));
    assert!(browser.app.next_tick().is_some());
    browser.app.save();
    assert_eq!(
        browser.app.next_tick(),
        None,
        "an idle browser has no timer"
    );
    browser.app.mouse_moved(300.0, 300.0);
    // Until the page answers, there is one to find out if it hangs.
    browser.app.show_page(LONG);
    browser.app.scroll_by(0.0);
    assert_eq!(browser.app.next_tick(), None);
    browser.app.scroll_by(50.0);
    let first = browser.app.next_tick();
    browser.app.scroll_by(50.0);
    // Constant scrolling must not put the save off for ever.
    assert!(first.is_some() && browser.app.next_tick() == first);
}

#[test]
fn finds_text_in_the_page() {
    let (dir, site) = (TempDir::new(), site());
    let mut browser = Browser::start(dir.path(), Some(&format!("{site}/a")));
    browser.press(CTRL, "f");
    browser.type_text("SATIR 1");
    let count = |browser: &Browser| {
        let bar = browser.app.panels();
        let mut texts = bar.iter().filter_map(|element| match &element.look {
            Look::Text { text, .. } => Some(text.to_string()),
            _ => None,
        });
        texts.next().unwrap()
    };
    // 1, 10 to 19 and 100 to 199.
    assert_eq!(count(&browser), "1/111");
    let pixels = browser.picture("find.png");
    assert!(pixels.contains(&0xffeb3b) && pixels.contains(&0xff9632));
    browser.press(ModifiersState::empty(), "Enter");
    browser.press(ModifiersState::empty(), "F3");
    assert_eq!(count(&browser), "3/111");
    for _ in 0..3 {
        browser.press(SHIFT, "Enter");
    }
    assert_eq!(count(&browser), "111/111");
    assert!(browser.app.tabs.current().scroll > 3000.0);
    browser.picture("find-last.png");
    browser.click_on("Aa");
    assert_eq!(count(&browser), "0/0");
    // Another width changes the layout, but not what is found.
    browser.click_on("Aa");
    browser.app.resized((500.0, 400.0));
    assert!(count(&browser).ends_with("/111"));
    browser.press(ModifiersState::empty(), "Escape");
    assert!(browser.app.find.is_none());
}

#[test]
fn keeps_zoom_per_site() {
    let (dir, site) = (TempDir::new(), site());
    let mut browser = Browser::start(dir.path(), Some(&format!("{site}/a")));
    let width = browser.app.viewport().width;
    browser.press(CTRL, "+");
    browser.press(CTRL, "+");
    assert_eq!(browser.app.zoom_percent(), 125);
    assert!(browser.app.viewport().width < width);
    browser.click_link("next");
    assert_eq!(browser.app.zoom_percent(), 125);
    let other = site.replace("127.0.0.1", "localhost");
    browser.go(&other);
    assert_eq!(browser.app.zoom_percent(), 100);
    browser.close();
    let mut browser = Browser::start(dir.path(), Some(&site));
    assert_eq!(browser.app.zoom_percent(), 125);
    browser.press(CTRL, "0");
    browser.close();
    assert!(store(&dir).sites().unwrap().is_empty());
}

#[test]
fn clears_browsing_data() {
    let _guard = SHARED.lock();
    let (dir, site) = (TempDir::new(), site());
    {
        let mut store = store(&dir);
        let old = now() - 48 * 3_600_000;
        store
            .add_visit("https://eski.test/", "Eski", old, false)
            .unwrap();
    }
    let mut browser = Browser::start(dir.path(), Some(&format!("{site}/gizli-sayfa")));
    browser.press(CTRL, "+");
    browser.press(CTRL, "t");
    browser.go(&format!("{site}/gizli-iki"));
    browser.press(CTRL, "w");
    let client = &Loader::shared();
    client.add_cookie("gizli");
    browser.app.save();
    browser.settle();
    assert_eq!(client.cookies().len(), 1);
    browser.press(CTRL | SHIFT, "Delete");
    browser.picture("clear.png");
    browser.click_on(strings().clear_sites);
    browser.click_on(strings().delete);
    assert_eq!(browser.notices(), 0);
    assert!(client.cookies().is_empty());
    assert_eq!(browser.app.zoom_percent(), 100);
    assert!(!browser.app.tabs.can_reopen());
    browser.press(CTRL, "h");
    assert!(browser.find("Eski").is_some());
    assert!(browser.find("Sayfa /gizli-sayfa").is_none());
    // The open tab is saved again, and is all that is left on the disk.
    browser.app.act(Action::CloseTab(0));
    browser.settle();
    browser.app.tabs.forget_history();
    browser.app.save();
    browser.settle();
    browser.press(CTRL | SHIFT, "Delete");
    browser.press(ModifiersState::empty(), "Enter");
    browser.close();
    let bytes = std::fs::read(dir.path().join("fang.db")).unwrap();
    let left = String::from_utf8_lossy(&bytes);
    assert!(
        !left.contains("gizli"),
        "traces of the pages are still there"
    );
    assert!(left.contains("eski.test"));
}

#[test]
fn clears_on_exit() {
    let _guard = SHARED.lock();
    let (dir, site) = (TempDir::new(), site());
    let mut browser = Browser::start(dir.path(), Some(&format!("{site}/gizli")));
    browser.press(CTRL, "+");
    browser.app.act(Action::Set(Settings {
        clear_on_exit: true,
        ..browser.app.settings
    }));
    browser.close();
    let bytes = std::fs::read(dir.path().join("fang.db")).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("gizli"));
    let mut browser = Browser::start(dir.path(), Some(&format!("{site}/gizli")));
    assert_eq!(browser.app.zoom_percent(), 100);
    browser.settle();
    browser.crash();
    drop(Browser::start(dir.path(), None));
    assert!(
        store(&dir)
            .history("", 0..i64::MAX, 0, 9)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn moves_tabs_with_the_mouse() {
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), None);
    let own = ["fang://history", "fang://bookmarks", "fang://settings"];
    browser.go(own[0]);
    for address in &own[1..] {
        browser.press(CTRL, "t");
        browser.go(address);
    }
    let from = browser.tab(0);
    browser.app.mouse_moved(from.0, from.1);
    browser.app.mouse_down(Button::Left);
    browser.app.mouse_moved(from.0 + 3.0, from.1);
    assert_eq!(browser.addresses(), own, "a shaky click moves nothing");
    browser.app.mouse_moved(from.0 + 200.0, from.1);
    browser.picture("drag-tab.png");
    browser.app.mouse_moved(from.0 + 500.0, from.1);
    browser.app.mouse_up();
    assert_eq!(browser.addresses(), [own[1], own[2], own[0]]);
    assert_eq!(browser.address(), own[0]);

    browser.press(CTRL, "1");
    assert_eq!(browser.address(), own[1]);
    browser.press(CTRL, "9");
    assert_eq!(browser.address(), own[0]);
    browser.press(CTRL, "Tab");
    assert_eq!(browser.address(), own[1]);
    browser.app.modifiers_changed(ModifiersState::empty());
    browser.press(CTRL, "Tab");
    assert_eq!(browser.address(), own[0]);
    browser.app.modifiers_changed(ModifiersState::empty());
    browser.click(browser.tab(1), Button::Middle);
    assert_eq!(browser.addresses(), [own[1], own[0]]);
}

#[test]
fn asks_before_closing_several_tabs() {
    let dir = TempDir::new();
    let text = strings();
    let mut browser = Browser::start(dir.path(), None);
    for _ in 0..3 {
        browser.press(CTRL, "t");
    }
    browser.click(browser.tab(1), Button::Right);
    browser.picture("tab-menu.png");
    browser.click_on(text.close_right);
    assert_eq!(browser.addresses().len(), 4);
    browser.picture("close-question.png");
    browser.press(ModifiersState::empty(), "Escape");
    assert_eq!(browser.addresses().len(), 4);
    browser.click(browser.tab(1), Button::Right);
    browser.click_on(text.close_right);
    browser.click_on(text.always_ask);
    browser.click_on(text.close);
    assert_eq!(browser.addresses().len(), 2);
    browser.app.ask_to_quit();
    assert!(browser.app.wants_to_quit(), "the answer is remembered");
    browser.close();
    let browser = Browser::start(dir.path(), None);
    assert!(!browser.app.settings.warn_close);
}

#[test]
fn closing_the_last_tab_follows_the_setting() {
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), None);
    browser.go("fang://settings");
    browser.picture("settings.png");
    browser.click_on(strings().last_tab_new);
    browser.press(CTRL, "w");
    assert!(!browser.app.wants_to_quit());
    assert_eq!(browser.addresses(), [""]);
    browser.go("fang://settings");
    browser.click_on(strings().last_tab_window);
    browser.press(CTRL, "w");
    assert!(browser.app.wants_to_quit());
}

#[test]
fn full_screen_hides_everything_but_the_page() {
    let (dir, site) = (TempDir::new(), site());
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.press(ModifiersState::empty(), "F11");
    assert_eq!(browser.app.viewport().height, browser.app.size.1);
    browser.app.mouse_moved(500.0, 300.0);
    assert!(!browser.app.chrome_shown());
    browser.picture("full-screen.png");
    browser.app.mouse_moved(500.0, 0.0);
    assert!(browser.app.chrome_shown());
    browser.app.mouse_moved(500.0, 60.0);
    assert!(browser.app.chrome_shown());
    browser.app.mouse_moved(500.0, 300.0);
    assert!(!browser.app.chrome_shown());
    browser.press(ModifiersState::empty(), "F11");
    assert!(browser.app.chrome_shown());
}

#[test]
fn a_web_page_cannot_reach_our_own_pages() {
    let dir = TempDir::new();
    let site = serve(|path| match path {
        "/redirect" => ">fang://settings".into(),
        "/base" => "<base href='fang://history/'><a href='fang://settings'>base x</a>".into(),
        _ => "<title>fang://history</title><meta http-equiv=refresh content='0;fang://history'>
              <a href='fang://settings'>settings</a><br>
              <a href='FANG://History'>history</a><br><a href='/redirect'>redirect</a>"
            .into(),
    });
    let mut browser = Browser::start(dir.path(), Some(&site));
    for line in 0..2 {
        browser.click_line(line);
        assert_eq!(browser.address(), format!("{site}/"), "{line}");
    }
    browser.click_line(2);
    assert!(browser.app.inner.is_none());
    assert_eq!(browser.address(), format!("{site}/redirect"));
    assert!(!browser.app.tabs.current().has_page());
    browser.go(&format!("{site}/base"));
    browser.click_line(0);
    assert_eq!(browser.address(), format!("{site}/base"));
    assert!(browser.app.inner.is_none());
    assert_eq!(browser.addresses().len(), 1);
    // Another program gets no further than a page does.
    assert_eq!(crate::instance::web_address("fang://settings"), None);
    // The address alone only shows a page and changes nothing.
    let settings = browser.app.settings;
    browser.go("fang://settings");
    assert_eq!(browser.app.settings, settings);
}

#[test]
fn tells_about_a_profile_it_cannot_use() {
    let dir = TempDir::new();
    drop(store(&dir));
    let file = dir.path().join("fang.db");
    // The version of the format is at byte 60 of the file.
    let mut bytes = std::fs::read(&file).unwrap();
    bytes[60..64].copy_from_slice(&99_u32.to_be_bytes());
    std::fs::write(&file, &bytes).unwrap();
    let mut browser = Browser::start(dir.path(), None);
    assert!(browser.find(strings().newer_profile).is_some());
    browser.press(CTRL | SHIFT, "b");
    browser.picture("newer-profile.png");
    browser.close();
    assert_eq!(std::fs::read(&file).unwrap(), bytes, "the file was changed");

    std::fs::write(
        &file,
        "not a database, but long enough to look at".repeat(99),
    )
    .unwrap();
    let browser = Browser::start(dir.path(), None);
    assert!(browser.find(strings().moved_aside).is_some());
    browser.close();
    assert_eq!(Browser::start(dir.path(), None).notices(), 0);
}

#[test]
fn everything_in_the_menu_works() {
    let (dir, site) = (TempDir::new(), site());
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.click_button(Hit::Menu);
    browser.picture("menu.png");
    for _ in 0..3 {
        browser.press(ModifiersState::empty(), "Down");
    }
    browser.press(ModifiersState::empty(), "Enter");
    assert_eq!(browser.address(), "fang://history");
    // A click next to the menu closes it and does nothing else.
    browser.click_button(Hit::Menu);
    browser.click((300.0, 500.0), Button::Left);
    assert!(matches!(browser.app.overlay, Overlay::None));
    // In a small window the last lines are reached with the wheel.
    browser.app.resized((400.0, 200.0));
    browser.click_button(Hit::Menu);
    assert!(browser.find(strings().exit).is_none());
    for _ in 0..5 {
        browser.app.wheel(-1.0);
    }
    browser.click_on(strings().exit);
}

#[test]
fn reloads_as_much_as_asked() {
    let _guard = SHARED.lock();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    let site = serve(move |path| {
        seen.lock().unwrap().push(path.to_owned());
        "!<img src=/picture>".into()
    });
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), Some(&format!("{site}/")));
    let asked = |browser: &mut Browser| {
        browser.settle();
        std::mem::take(&mut *asked.lock().unwrap())
    };
    assert_eq!(asked(&mut browser), ["/", "/picture"]);
    browser.go(&format!("{site}/"));
    assert!(asked(&mut browser).is_empty());
    browser.press(ModifiersState::empty(), "F5");
    assert_eq!(asked(&mut browser), ["/"]);
    browser.press(SHIFT, "F5");
    assert_eq!(asked(&mut browser), ["/", "/picture"]);
    browser.press(CTRL | SHIFT, "r");
    assert_eq!(asked(&mut browser), ["/", "/picture"]);
}

#[test]
fn keeps_the_place_while_a_page_arrives() {
    let (go, next) = channel();
    let long = format!("<title>Uzun</title>{}", "<p>x".repeat(300));
    let short = "<p>Kısa</p>";
    let length = short.len() + long.len();
    let whole = || answer("text/html", long.len(), long.as_bytes());
    let pieces = vec![
        answer("text/html", 16 + length, b"<title>x</title>"),
        short.into(),
        long.clone().into(),
    ];
    let parts = vec![
        answer("text/html", length, short.as_bytes()),
        long.clone().into(),
    ];
    let url = serve_pieces(vec![vec![whole()], pieces, parts], next);
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), Some(url.as_str()));
    let visits = |browser: &mut Browser| {
        browser.settle_store();
        store(&dir).history("", 0..i64::MAX, 0, 9).unwrap().len()
    };
    let wait_for_part = |browser: &mut Browser| {
        while browser.app.tabs.current().loaded.as_ref().unwrap().complete {
            browser.next_event();
        }
    };
    browser.app.scroll_to(1500.0);
    browser.app.load(0, Some(false), Reload::Page);
    assert_eq!(browser.app.tabs.current().scroll, 1500.0, "nothing to see");
    assert_eq!(browser.app.tabs.current().title(), Some("Uzun"));
    go.send(()).unwrap();
    wait_for_part(&mut browser);
    assert_eq!(browser.app.tabs.current().scroll, 0.0);
    assert_eq!(browser.app.tabs.current().place(), 1500.0);
    assert_eq!(visits(&mut browser), 1, "the page is not complete");
    go.send(()).unwrap();
    browser.settle();
    assert_eq!(browser.app.tabs.current().scroll, 1500.0);
    assert_eq!(visits(&mut browser), 2);

    // Scrolling wins over the earlier place.
    browser.app.load(0, None, Reload::Page);
    wait_for_part(&mut browser);
    browser.app.scroll_by(-10.0);
    go.send(()).unwrap();
    browser.settle();
    assert_eq!(browser.app.tabs.current().scroll, 0.0);
}

#[test]
fn an_empty_tab_shows_the_sites_that_are_used_most() {
    let dir = TempDir::new();
    let sites = [("news", 9), ("wiki", 5), ("shop", 3), ("mail", 2)];
    let mut saved = store(&dir);
    for (name, visits) in sites {
        for _ in 0..visits {
            let url = format!("https://www.{name}.test/a");
            saved
                .add_visit(&url, &format!("{name} sayfası"), now(), false)
                .unwrap();
        }
    }
    drop(saved);
    let mut browser = Browser::start(dir.path(), None);
    let tiles = |browser: &Browser| -> Vec<String> {
        let elements = browser.app.inner_elements();
        let labels = elements.iter().filter_map(|element| match &element.look {
            Look::Tile { label, .. } => Some(label.to_string()),
            _ => None,
        });
        labels.collect()
    };
    assert_eq!(tiles(&browser)[0], "news sayfası");
    assert_eq!(tiles(&browser).len(), 4);
    for number in 0..crate::backdrop::COUNT {
        let backdrop = crate::profile::Backdrop::One(number);
        browser.app.act(Action::Set(Settings {
            backdrop,
            ..browser.app.settings
        }));
        browser.settle();
        browser.picture(&format!("start-{number}.png"));
    }
    // Removing a site, with the cross that shows up under the mouse.
    let place = |browser: &Browser, wanted: Action| {
        let elements = browser.app.inner_elements();
        let found = elements
            .iter()
            .find(|element| element.action == Some(wanted));
        found.map(|element| {
            (
                element.area.x + 5.0,
                element.area.y + 12.0 + browser.app.top(),
            )
        })
    };
    assert_eq!(place(&browser, Action::HideSite(1)), None);
    let (x, y) = place(&browser, Action::OpenSite(1)).unwrap();
    browser.app.mouse_moved(x, y);
    browser.picture("start-hover.png");
    let cross = place(&browser, Action::HideSite(1)).unwrap();
    browser.click(cross, Button::Left);
    assert_eq!(
        tiles(&browser),
        ["news sayfası", "shop sayfası", "mail sayfası"]
    );
    browser.close();
    let browser = Browser::start(dir.path(), None);
    assert_eq!(tiles(&browser).len(), 3, "a removed site stays away");
}

#[test]
fn searches_from_the_new_tab_page() {
    let (dir, site) = (TempDir::new(), site());
    let mut browser = Browser::start(dir.path(), None);
    let field = browser.app.inner_elements().iter().find_map(|element| {
        let field = element.action == Some(Action::Focus(Focus::Search));
        field.then_some((element.area.x + 50.0, element.area.y + 20.0))
    });
    let (x, y) = field.unwrap();
    browser.click((x, y + browser.app.top()), Button::Left);
    browser.type_text(&format!("{site}/x"));
    browser.picture("start-search.png");
    browser.press(ModifiersState::empty(), "Enter");
    assert_eq!(browser.address(), format!("{site}/x"));
    assert!(browser.app.inner.is_none());
    assert!(
        browser.app.drawing.borrow().flat_size() == (0, 0),
        "no memory for the drawing"
    );
}

#[test]
fn small_windows_show_what_fits() {
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), None);
    for size in [(400.0, 200.0), (500.0, 700.0), (1900.0, 1000.0)] {
        browser.app.resized(size);
        browser.go("fang://settings");
        for chapter in ["Look", "Start", "About"] {
            browser.app.act(Action::Chapter(match chapter {
                "Look" => Chapter::Look,
                "Start" => Chapter::Start,
                _ => Chapter::About,
            }));
            browser.picture(&format!("settings-{}-{chapter}.png", size.0));
        }
        browser.press(CTRL, "t");
        browser.picture(&format!("start-{}.png", size.0));
        let view = browser.app.viewport();
        for element in browser.app.inner_elements() {
            let area = element.area;
            assert!(
                area.x >= 0.0 && area.x + area.width <= view.width + 1.0,
                "{size:?}"
            );
        }
    }
}

#[test]
fn settings_have_chapters_and_a_search() {
    let (text, dir) = (strings(), TempDir::new());
    let mut browser = Browser::start(dir.path(), None);
    browser.go("fang://settings");
    assert!(browser.find(text.restore_tabs).is_some());
    assert!(browser.find(text.show_clock).is_none());
    browser.app.act(Action::Chapter(Chapter::Shields));
    browser.picture("settings-shields.png");
    browser.app.act(Action::Chapter(Chapter::Privacy));
    browser.picture("settings-privacy.png");
    browser.app.act(Action::Focus(Focus::Search));
    browser.type_text("SAAT");
    let turkish = text.show_clock == "Saati göster";
    assert_eq!(browser.find(text.show_clock).is_some(), turkish);
    browser.app.act(Action::Chapter(Chapter::Start));
    assert!(browser.find(text.show_clock).is_some());
    browser.click_on(text.show_clock);
    assert!(!browser.app.settings.clock);
    browser.close();
    let browser = Browser::start(dir.path(), None);
    assert!(!browser.app.settings.clock, "the change is saved");
}

#[test]
fn a_stopped_page_is_not_remembered() {
    let (_go, next) = channel();
    let part = answer("text/html", 100, b"<title>x</title><p>one</p>");
    let url = serve_pieces(vec![vec![part, Vec::new()]], next);
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), None);
    browser.app.go(url, None, true);
    while browser.app.tabs.current().loaded.is_none() {
        browser.next_event();
    }
    browser.press(ModifiersState::empty(), "Escape");
    while !browser.app.tabs.current().loaded.as_ref().unwrap().complete {
        browser.next_event();
    }
    assert!(browser.app.tabs.current().has_page());
    browser.close();
    let visits = store(&dir).history("", 0..i64::MAX, 0, 9).unwrap();
    assert!(visits.is_empty());
}

#[test]
fn a_page_that_stopped_can_be_loaded_again() {
    let (dir, site) = (TempDir::new(), site());
    let mut browser = Browser::start(dir.path(), Some(&format!("{site}/a")));
    browser.app.scroll_to(1500.0);
    let loaded = browser.app.tabs.current_mut().loaded.as_mut();
    loaded.unwrap().stop();
    browser.settle();
    assert!(!browser.app.tabs.current().has_page());
    browser.picture("crashed.png");
    // The other parts of the window go on.
    browser.press(CTRL, "t");
    browser.press(CTRL, "w");
    let top = browser.app.top();
    let mut places = (0..500).map(|y| (230.0, top + y as f32));
    let button = places.find(|(x, y)| {
        browser.app.mouse_moved(*x, *y);
        browser.app.over_notice_button().is_some()
    });
    browser.click(button.unwrap(), Button::Left);
    assert!(browser.app.tabs.current().has_page());
    assert_eq!(browser.app.tabs.current().scroll, 1500.0);
}

/// Lets things move, and the time pass without waiting for it.
struct Clock(Instant);

impl Clock {
    fn start(browser: &mut Browser) -> Self {
        browser.app.motion.on = true;
        browser.app.animate(Instant::now());
        Self(Instant::now())
    }

    /// Goes on by some milliseconds. Returns what is still moving.
    fn pass(&mut self, app: &mut App, milliseconds: u64) -> Option<Part> {
        self.0 = self.0.max(Instant::now()) + Duration::from_millis(milliseconds);
        app.animate(self.0)
    }
}

fn places(app: &App, clock: &Clock) -> Vec<(f32, f32)> {
    app.motion.places(app.tabs.list(), clock.0, 1.0)
}

#[test]
fn tabs_open_and_close_softly() {
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), None);
    let mut clock = Clock::start(&mut browser);
    let app = &mut browser.app;
    let slot = |app: &App, index| app.with_state(|state| state.slot(index));

    app.act(Action::NewTab);
    assert_eq!(clock.pass(app, 0), Some(Part::Top));
    clock.pass(app, 60);
    let opening = places(app, &clock);
    let full = slot(app, 1);
    assert_eq!(opening[1].0, full.x);
    assert!(
        opening[1].1 > 0.0 && opening[1].1 < full.width,
        "{opening:?}"
    );
    assert_eq!(clock.pass(app, 400), None);
    assert!(places(app, &clock).is_empty(), "everything is in its place");

    app.act(Action::NewTab);
    clock.pass(app, 0);
    clock.pass(app, 400);
    app.act(Action::CloseTab(0));
    assert!(
        places(app, &clock).is_empty(),
        "old places do not fit new tabs"
    );
    clock.pass(app, 0);
    clock.pass(app, 60);
    let closing: Vec<_> = app.motion.closing(clock.0).collect();
    assert_eq!(closing.len(), 1);
    assert!(closing[0].width > 0.0 && closing[0].width < full.width);
    drop(closing);
    let left = places(app, &clock)[0].0;
    assert!(left > slot(app, 0).x && left < slot(app, 1).x);
    assert_eq!(clock.pass(app, 400), None);
    assert_eq!(app.motion.closing(clock.0).count(), 0);
}

#[test]
fn a_dropped_tab_slides_into_its_place() {
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), None);
    browser.press(CTRL, "t");
    let (x, y) = browser.tab(0);
    let mut clock = Clock::start(&mut browser);
    let app = &mut browser.app;
    app.mouse_moved(x, y);
    app.mouse_down(Button::Left);
    app.mouse_moved(x + 60.0, y);
    clock.pass(app, 400);
    app.mouse_up();
    clock.pass(app, 0);
    let place = places(app, &clock)[0].0;
    let slot = app.with_state(|state| state.slot(0).x);
    assert!((place - slot - 60.0).abs() < 10.0, "{place} {slot}");
    clock.pass(app, 400);
    assert!(places(app, &clock).is_empty());
}

#[test]
fn the_next_cross_comes_under_the_mouse() {
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), None);
    let mut clock = Clock::start(&mut browser);
    let app = &mut browser.app;
    (0..7).for_each(|_| app.act(Action::NewTab));
    clock.pass(app, 0);
    clock.pass(app, 400);
    let width = |app: &App| app.with_state(|state| state.tab_width());
    let cross = |app: &App| {
        let slot = app.with_state(|state| state.slot(2));
        (slot.x + slot.width - 16.0, slot.y + 16.0)
    };
    let (before, (x, y)) = (width(app), cross(app));
    for left in [7, 6, 5] {
        app.mouse_moved(x, y);
        app.mouse_down(Button::Left);
        app.mouse_up();
        assert_eq!(app.tabs.list().len(), left);
        clock.pass(app, 0);
        clock.pass(app, 400);
        assert_eq!(width(app), before);
        assert_eq!(cross(app), (x, y));
    }
    app.mouse_moved(x, 300.0);
    clock.pass(app, 0);
    assert!(width(app) > before, "the tabs use the free room now");
}

#[test]
fn light_follows_the_mouse_softly() {
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), None);
    let mut clock = Clock::start(&mut browser);
    let app = &mut browser.app;
    let glow = |app: &App, clock: &Clock| {
        let glow = app.motion.glow(None, clock.0);
        let found = glow.into_iter().find(|(hit, _)| *hit == Hit::Menu);
        found.map_or(0.0, |(_, glow)| glow)
    };
    let menu = app.chrome_area(Hit::Menu).unwrap();
    app.mouse_moved(menu.x + 10.0, menu.y + 10.0);
    clock.pass(app, 0);
    clock.pass(app, 80);
    assert!((0.1..0.9).contains(&glow(app, &clock)));
    clock.pass(app, 400);
    assert_eq!(glow(app, &clock), 1.0);
    app.mouse_moved(300.0, 400.0);
    clock.pass(app, 0);
    clock.pass(app, 80);
    assert!((0.1..0.99).contains(&glow(app, &clock)));
    assert_eq!(clock.pass(app, 400), None);
    assert_eq!(glow(app, &clock), 0.0);
}

#[test]
fn the_wheel_scrolls_softly() {
    let (dir, site) = (TempDir::new(), site());
    let mut browser = Browser::start(dir.path(), None);
    browser.go(&format!("{site}/a"));
    let mut clock = Clock::start(&mut browser);
    let app = &mut browser.app;
    app.wheel(-1.0);
    app.wheel(-1.0);
    assert_eq!(app.tabs.current().scroll, 0.0);
    assert_eq!(clock.pass(app, 80), Some(Part::Page));
    let part = app.tabs.current().scroll;
    assert!(part > 0.0 && part < 200.0, "{part}");
    // More of the page arrives; that must not stop the movement.
    app.relayout();
    clock.pass(app, 400);
    assert_eq!(app.tabs.current().scroll, 200.0);
    // Touchpads send small parts, which are shown at once.
    app.wheel(-0.25);
    assert_eq!(app.tabs.current().scroll, 225.0);

    app.key(&Key::Named(NamedKey::End), None);
    clock.pass(app, 400);
    let end = app.page_height() - app.viewport().height;
    assert_eq!(app.tabs.current().scroll, end);
    app.wheel(-1.0);
    clock.pass(app, 400);
    assert_eq!(app.tabs.current().scroll, end, "not over the end");

    // Another page starts at its own place.
    app.wheel(3.0);
    app.act(Action::NewTab);
    clock.pass(app, 50);
    assert_eq!(app.tabs.current().scroll, 0.0);
}

#[test]
fn menus_and_new_pages_appear_softly() {
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), None);
    let mut clock = Clock::start(&mut browser);
    let app = &mut browser.app;
    assert!(
        !app.wants_old_page(),
        "the first picture has nothing before it"
    );
    app.open_main_menu();
    assert_eq!(clock.pass(app, 0), Some(Part::All));
    clock.pass(app, 40);
    let part = app.motion.overlay(clock.0).unwrap();
    assert!((0.1..0.99).contains(&part));
    assert_eq!(clock.pass(app, 400), None);
    app.act(Action::Cancel);

    app.act(Action::NewTab);
    assert!(app.wants_old_page());
    app.keep_page(vec![0; 10], clock.0);
    assert_eq!(clock.pass(app, 40), Some(Part::All));
    clock.pass(app, 400);
    assert!(app.motion.old_page(clock.0).is_none());
    app.select_tab(0);
    app.act(Action::Show(Place::Settings));
    app.wants_old_page();
    app.select_tab(1);
    app.act(Action::Show(Place::Settings));
    assert!(!app.wants_old_page(), "changing to an open tab is instant");
}

#[test]
fn the_new_tab_page_stays_until_the_site_arrives() {
    let (dir, site) = (TempDir::new(), site());
    let mut browser = Browser::start(dir.path(), None);
    let url = Url::parse(&format!("{site}/a")).unwrap();
    browser.app.go(url, None, true);
    assert!(matches!(browser.app.inner, Some(Inner::Start(_))));
    browser.settle();
    assert!(browser.app.inner.is_none());
}

#[test]
fn a_card_shows_the_whole_title_of_a_tab() {
    let (dir, site) = (TempDir::new(), site());
    let mut browser = Browser::start(dir.path(), Some(&format!("{site}/a")));
    browser.press(CTRL, "t");
    let ((x, y), (next, _)) = (browser.tab(0), browser.tab(1));
    let mut clock = Clock::start(&mut browser);
    let app = &mut browser.app;
    app.mouse_moved(x, y);
    clock.pass(app, 0);
    assert!(app.motion.card_due().is_some());
    clock.pass(app, 200);
    assert!(!app.motion.has_card(), "only when the mouse stays");
    clock.pass(app, 700);
    assert!(app.motion.has_card() && app.is_covered());
    assert!(
        app.motion.card_due().is_none(),
        "nothing wakes the browser up"
    );
    clock.pass(app, 400);
    assert_eq!(clock.pass(app, 0), None);
    browser.picture("card.png");

    // The next tab gets the card without waiting.
    let app = &mut browser.app;
    app.mouse_moved(next, y);
    assert_eq!(clock.pass(app, 0), Some(Part::All));
    assert!(app.motion.has_card() && app.motion.card_due().is_none());
    clock.pass(app, 400);
    app.mouse_down(Button::Left);
    app.mouse_up();
    assert!(!app.motion.has_card(), "a click hides it");
    clock.pass(app, 2000);
    assert!(!app.motion.has_card() && app.motion.card_due().is_none());

    app.mouse_moved(x, y);
    clock.pass(app, 0);
    clock.pass(app, 900);
    assert!(app.motion.has_card());
    app.mouse_moved(x, 400.0);
    clock.pass(app, 0);
    clock.pass(app, 400);
    assert!(!app.motion.has_card());
}

#[test]
fn switches_slide_and_menus_go_softly() {
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), None);
    browser.app.act(Action::ShowSettings(Chapter::Start));
    browser.settle();
    let label = strings().show_clock;
    let place = browser.find(label).expect("the switch of the clock");
    let mut clock = Clock::start(&mut browser);
    let before = browser.app.settings.clock;
    browser.app.mouse_moved(place.0, place.1);
    clock.pass(&mut browser.app, 0);
    clock.pass(&mut browser.app, 400);
    let glow = |app: &App| app.motion.inner_glow(app.over, &app.inner_elements());
    assert_eq!(glow(&browser.app).len(), 1);
    browser.app.mouse_down(Button::Left);
    browser.app.mouse_up();
    assert_ne!(browser.app.settings.clock, before);
    assert_eq!(clock.pass(&mut browser.app, 20), Some(Part::All));
    let mut elements = browser.app.inner_elements();
    browser.app.motion.place_switch(&mut elements);
    let sliding = elements
        .iter()
        .filter(|element| matches!(element.look, Look::Switch(on) if on > 0.0 && on < 1.0));
    assert_eq!(sliding.count(), 1);
    assert_eq!(glow(&browser.app)[0].1, 1.0, "the light stays on");
    drop(elements);
    assert_eq!(clock.pass(&mut browser.app, 400), None);

    let app = &mut browser.app;
    app.open_main_menu();
    clock.pass(app, 400);
    assert!(!app.wants_old_window());
    app.act(Action::Cancel);
    clock.pass(app, 0);
    assert!(app.wants_old_window() && !app.wants_old_window());
    app.keep_window(vec![0; 4], clock.0);
    assert_eq!(clock.pass(app, 40), Some(Part::All));
    clock.pass(app, 400);
    assert!(app.motion.old_window(clock.0).is_none());
}
