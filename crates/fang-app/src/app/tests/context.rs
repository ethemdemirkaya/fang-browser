//! Selected text and the menus of the right mouse button.

use super::*;
use crate::app::clipboard::COPIED;
use crate::downloads::Stage;
use crate::test::serve_all;
use fang_sandbox::forms::{Input, Key as PageKey, Private};
use fang_sandbox::target::Target;

const PAGE: &str = "<title>Sayfa</title><style>body{margin:8px;font-size:16px}p{margin:0}\
    img{display:block;width:40px;height:40px}</style>\
    <p>Birinci satır<p>ikinci <b>satır</b><p><a href=/next>link</a>\
    <p><a href=/file.txt download=\"ad.txt\">save</a>\
    <p><a href=http://localhost:1/x.txt download>other</a>\
    <p><img src=/a.svg><p><input value=yazı>";

fn site() -> (String, Arc<Mutex<Vec<String>>>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    let site = serve_all(move |asked| {
        seen.lock().unwrap().push(asked.path.clone());
        let (kind, body) = match &*asked.path {
            "/a.svg" => (
                "image/svg+xml",
                "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'/>",
            ),
            "/file.txt" => ("text/plain", "text"),
            "/favicon.ico" => return ("404 Not Found".into(), String::new()),
            _ => ("text/html; charset=utf-8", PAGE),
        };
        (format!("200 OK\r\nContent-Type: {kind}"), body.into())
    });
    (site, asked)
}

fn copied() -> String {
    COPIED.with_borrow(|(text, _)| text.clone())
}

/// The start and the middle of the lines of the page, from its top.
const LINES: [f32; 7] = [17.0, 35.0, 54.0, 72.0, 91.0, 120.0, 153.0];

impl Browser {
    fn on_line(&self, x: f32, line: usize) -> (f32, f32) {
        (x, self.app.top() + LINES[line])
    }

    fn drag(&mut self, from: (f32, f32), to: (f32, f32)) {
        self.app.mouse_moved(from.0, from.1);
        self.app.show_page(LONG);
        self.app.mouse_down(Button::Left);
        self.app.mouse_moved(to.0, to.1);
        self.app.show_page(LONG);
        self.app.mouse_up();
        self.app.last_click = None;
        self.settle();
    }

    fn right_click(&mut self, x: f32, line: usize) {
        self.app.close_overlay();
        self.click(self.on_line(x, line), Button::Right);
    }

    fn offers(&self, labels: &[&str]) -> bool {
        labels.iter().all(|label| self.find(label).is_some())
    }

    fn is_open(&self) -> bool {
        matches!(self.app.overlay, Overlay::Popup(_))
    }
}

fn start(dir: &TempDir) -> (Browser, String, Arc<Mutex<Vec<String>>>) {
    let (site, asked) = site();
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.app.set_download_folder(&dir.path().join("files"));
    browser.settle();
    (browser, site, asked)
}

#[test]
fn selects_and_copies_text() {
    let dir = TempDir::new();
    let (mut browser, ..) = start(&dir);
    browser.press(CTRL, "c");
    assert_eq!(copied(), "", "nothing is selected");
    let (from, to) = (browser.on_line(5.0, 0), browser.on_line(400.0, 1));
    browser.drag(from, to);
    browser.picture("selected.png");
    browser.press(CTRL, "c");
    assert_eq!(copied(), "Birinci satır\nikinci satır");
    // Two clicks are a word, three a line.
    for (clicks, wanted) in [(2, "Birinci"), (3, "Birinci satır")] {
        let (x, y) = browser.on_line(20.0, 0);
        browser.app.mouse_moved(x, y);
        for _ in 0..clicks {
            browser.app.mouse_down(Button::Left);
            browser.app.mouse_up();
        }
        browser.app.last_click = None;
        browser.press(CTRL, "c");
        assert_eq!(copied(), wanted);
    }
    // A click takes the selection away.
    COPIED.take();
    browser.click(browser.on_line(300.0, 0), Button::Left);
    browser.press(CTRL, "c");
    assert_eq!(copied(), "");
    browser.press(CTRL, "a");
    browser.press(CTRL, "c");
    assert!(copied().starts_with("Birinci satır\nikinci satır\nlink\nsave\nother"));
    // In a field, the same keys are for its text.
    browser.click(browser.on_line(40.0, 6), Button::Left);
    browser.press(CTRL, "a");
    browser.press(CTRL, "c");
    assert_eq!(copied(), "yazı");
}

#[test]
fn a_page_cannot_copy_without_the_person() {
    let dir = TempDir::new();
    let (mut browser, ..) = start(&dir);
    let loaded = browser.app.tabs.current_mut().loaded.as_mut().unwrap();
    loaded.input(Input::Key {
        key: PageKey::SelectAll,
        shift: false,
        control: true,
    });
    loaded.input(Input::Key {
        key: PageKey::Copy,
        shift: false,
        control: true,
    });
    browser.settle();
    assert_eq!(copied(), "");
}

#[test]
fn the_selection_follows_the_page() {
    let dir = TempDir::new();
    let site = super::site();
    let mut browser = Browser::start(dir.path(), Some(&site));
    let (x, y) = (5.0, browser.app.top() + 100.0);
    browser.app.mouse_moved(x, y);
    browser.app.show_page(LONG);
    browser.app.mouse_down(Button::Left);
    // Scrolled with the button down, but without moving the mouse.
    browser.app.mouse_moved(200.0, y);
    browser.app.show_page(LONG);
    browser.app.scroll_by(1000.0);
    browser.settle();
    browser.app.mouse_up();
    browser.press(CTRL, "c");
    assert!(copied().lines().count() > 20, "{}", copied());
}

#[test]
fn the_menu_fits_what_is_under_the_mouse() {
    let dir = TempDir::new();
    let text = strings();
    let (mut browser, site, _) = start(&dir);

    browser.right_click(300.0, 0);
    browser.picture("menu-page.png");
    assert!(browser.offers(&[text.reload, text.save_page, text.select_all]));
    assert!(!browser.offers(&[text.back]) && !browser.offers(&[text.copy]));

    browser.right_click(12.0, 2);
    browser.picture("menu-link.png");
    assert!(browser.offers(&[text.open_link_in_tab, text.save_link, text.copy_link]));
    assert!(!browser.offers(&[text.save_page]));
    browser.click_on(text.copy_link);
    assert_eq!(copied(), format!("{site}/next"));
    browser.right_click(12.0, 2);
    browser.click_on(text.open_link_in_tab);
    assert_eq!(
        browser.addresses(),
        [format!("{site}/"), format!("{site}/next")]
    );

    browser.right_click(20.0, 5);
    browser.picture("menu-picture.png");
    assert!(browser.offers(&[text.open_picture, text.save_picture]));
    browser.click_on(text.copy_picture_address);
    assert_eq!(copied(), format!("{site}/a.svg"));

    // The browser goes back with the menu as well.
    browser.go(&format!("{site}/next"));
    browser.right_click(300.0, 0);
    browser.click_on(text.back);
    assert_eq!(browser.address(), format!("{site}/"));
    browser.right_click(300.0, 0);
    assert!(browser.offers(&[text.forward]));
}

#[test]
fn the_menu_of_a_field_edits_it() {
    let dir = TempDir::new();
    let text = strings();
    let (mut browser, ..) = start(&dir);
    browser.right_click(20.0, 6);
    assert!(browser.offers(&[text.undo, text.paste, text.select_all]));
    assert!(!browser.offers(&[text.cut]));
    browser.click_on(text.select_all);
    browser.right_click(20.0, 6);
    browser.picture("menu-field.png");
    browser.click_on(text.cut);
    assert_eq!(copied(), "yazı");
    COPIED.set(("yeni".into(), false));
    browser.right_click(20.0, 6);
    assert!(!browser.offers(&[text.select_all]), "it is empty");
    browser.click_on(text.paste);
    browser.press(CTRL, "a");
    browser.press(CTRL, "c");
    assert_eq!(copied(), "yeni");
}

#[test]
fn searches_only_after_a_click() {
    let dir = TempDir::new();
    let text = strings();
    let (mut browser, _, asked) = start(&dir);
    // An own engine on this computer, so that the test sends nothing anywhere.
    let (engine, found) = site();
    let mut store = store(&dir);
    let address = format!("{engine}/find?q=%s");
    let id = store.add_search_engine("Yerel", "y", &address).unwrap();
    store
        .set_setting(&fang_store::keys::SEARCH_ENGINE, &id)
        .unwrap();
    browser.app.engines = store.search_engines().unwrap();
    let (from, to) = (browser.on_line(5.0, 1), browser.on_line(400.0, 1));
    browser.drag(from, to);
    let before = asked.lock().unwrap().len();
    browser.right_click(20.0, 1);
    browser.picture("menu-selection.png");
    assert!(browser.offers(&[text.copy]));
    let label = text.search_selection.replacen("{}", "Yerel", 1);
    let label = label.replacen("{}", "ikinci satır", 1);
    assert_eq!(found.lock().unwrap().len(), 0);
    assert_eq!(asked.lock().unwrap().len(), before);
    browser.click_on(&label);
    assert_eq!(found.lock().unwrap()[0], "/find?q=ikinci+sat%C4%B1r");
    assert_eq!(browser.addresses().len(), 2);
    assert_eq!(browser.app.tabs.active(), 1);
    // This engine does not know pictures.
    browser.right_click(20.0, 5);
    let label = text.search_picture.replace("{}", "Yerel");
    assert!(!browser.offers(&[&label]));
    browser.app.act(Action::Cancel);
    browser.app.engines = fang_store::Engines {
        list: fang_store::BUILT_IN_ENGINES.to_vec(),
        chosen: 2,
        ..browser.app.engines.clone()
    };
    browser.right_click(20.0, 5);
    let label = text.search_picture.replace("{}", "Google");
    assert!(browser.offers(&[&label]));
}

#[test]
fn links_with_download_are_saved() {
    let dir = TempDir::new();
    let (mut browser, site, _) = start(&dir);
    browser.click(browser.on_line(12.0, 3), Button::Left);
    let info = browser.until_stage(Stage::Done);
    assert_eq!(info.name(), "ad.txt");
    assert_eq!(browser.address(), format!("{site}/"));
    // With the keyboard as well.
    browser.press(ModifiersState::empty(), "Escape");
    browser.press(ModifiersState::empty(), "Enter");
    browser.until(|info| info.name() == "ad (1).txt" && info.stage == Stage::Done);
    // Another site does not decide what is saved. This address is opened instead.
    browser.press(ModifiersState::empty(), "Escape");
    browser.click(browser.on_line(12.0, 4), Button::Left);
    assert_eq!(browser.infos().len(), 2);
    assert_eq!(browser.address(), "http://localhost:1/x.txt");
}

#[test]
fn saves_links_pictures_and_pages() {
    let dir = TempDir::new();
    let text = strings();
    let (mut browser, ..) = start(&dir);
    for (x, line, label, name) in [
        (12.0, 3, text.save_link, "ad.txt"),
        (20.0, 5, text.save_picture, "a.svg"),
        (300.0, 0, text.save_page, "Sayfa.html"),
    ] {
        browser.right_click(x, line);
        browser.click_on(label);
        // The person is always asked where, and here there is no window for that.
        let info = browser.until(|info| info.name() == name && info.complete && !info.busy);
        assert!(info.choosing);
        let id = browser.app.download_infos()[0].0;
        let place = dir.path().join(format!("mine-{name}"));
        browser.app.place_chosen(id, Some(place.clone()));
        browser.until_stage(Stage::Done);
        assert!(place.exists(), "{name}");
    }
}

#[test]
fn a_page_cannot_open_menus() {
    let dir = TempDir::new();
    let (mut browser, ..) = start(&dir);
    let target = Target {
        link: Some("file:///C:/Windows/win.ini".into()),
        picture: Some("javascript:x".into()),
        selected: Private("\u{202e}".into()),
        ..Target::default()
    };
    browser.app.menu_answered(0, target.clone());
    browser.app.menu_answered(1, target.clone());
    assert!(!browser.is_open());
    // Even with the right number, only web addresses count.
    browser.right_click(300.0, 0);
    browser.app.close_overlay();
    browser.app.ask_for_menu();
    let number = browser.app.menu_number();
    browser.app.menu_answered(number, target.clone());
    assert!(!browser.offers(&[strings().save_link]) && !browser.offers(&[strings().save_picture]));
    // The answer counts once, and not after something else was done.
    browser.app.close_overlay();
    browser.app.menu_answered(number, target.clone());
    assert!(!browser.is_open());
    browser.settle();
    browser.app.close_overlay();
    browser.app.ask_for_menu();
    browser.app.forget_wishes();
    browser.app.close_overlay();
    let number = browser.app.menu_number();
    browser.app.menu_answered(number, target);
    assert!(!browser.is_open());
}

#[test]
fn the_address_bar_has_a_menu() {
    let dir = TempDir::new();
    let text = strings();
    let (mut browser, site, _) = start(&dir);
    let area = browser.app.chrome_area(Hit::Address).unwrap();
    let place = (area.x + 300.0, area.y + 10.0);
    browser.click(place, Button::Right);
    browser.picture("menu-address.png");
    assert!(browser.offers(&[text.cut, text.copy, text.paste, text.select_all]));
    assert!(!browser.offers(&[text.undo]));
    browser.click_on(text.copy);
    assert_eq!(copied(), format!("{site}/"));
    COPIED.set((format!("{site}/next"), false));
    browser.click(place, Button::Right);
    browser.click_on(text.paste_and_go);
    assert_eq!(browser.address(), format!("{site}/next"));
}

#[test]
fn copies_from_private_windows_are_marked() {
    let _guard = SHARED.lock();
    let (dir, text) = (TempDir::new(), strings());
    let (site, _) = site();
    for private in [false, true] {
        let mut browser = match private {
            true => Browser::start_private(dir.path()),
            false => Browser::start(dir.path(), None),
        };
        browser.go(&site);
        let copies = |wanted: &str| assert_eq!(COPIED.take(), (wanted.to_owned(), private));
        // From the text of the page, its fields, a menu and the address bar.
        browser.press(CTRL, "a");
        browser.press(CTRL, "c");
        let (all, hidden) = COPIED.take();
        assert!(all.starts_with("Birinci satır") && hidden == private);
        browser.click(browser.on_line(40.0, 6), Button::Left);
        browser.press(CTRL, "a");
        browser.press(CTRL, "c");
        copies("yazı");
        browser.right_click(12.0, 2);
        browser.click_on(text.copy_link);
        copies(&format!("{site}/next"));
        browser.press(CTRL, "l");
        browser.press(CTRL, "c");
        copies(&format!("{site}/"));
        browser.close();
    }
}

#[test]
fn opens_links_in_a_private_window() {
    let _guard = SHARED.lock();
    let (dir, text) = (TempDir::new(), strings());
    let (mut browser, site, asked) = start(&dir);
    browser.right_click(12.0, 2);
    browser.picture("menu-link-private.png");
    browser.click_on(text.open_link_private);
    // Tests cannot start the program, so there is a notice instead. This window loads nothing.
    assert_eq!(browser.notices(), 1);
    assert_eq!(browser.addresses(), [format!("{site}/")]);
    assert!(!asked.lock().unwrap().contains(&"/next".to_owned()));
    // On a page without a link, and in a private window, the row makes no sense.
    browser.right_click(300.0, 0);
    assert!(browser.find(text.open_link_private).is_none());
    browser.close();
    let mut browser = Browser::start_private(dir.path());
    browser.go(&site);
    browser.right_click(12.0, 2);
    assert!(browser.find(text.open_link_in_tab).is_some());
    assert!(browser.find(text.open_link_private).is_none());
}
