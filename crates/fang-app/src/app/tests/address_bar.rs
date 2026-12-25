//! The address bar: suggestions, search engines, site information, and icons.

use super::*;

#[test]
fn searches_with_the_chosen_engine() {
    let dir = TempDir::new();
    let text = strings();
    let mut browser = Browser::start(dir.path(), None);
    let typed = |browser: &Browser, text| browser.app.typed(text).map(String::from);
    let search = |browser: &Browser, text| typed(browser, text).unwrap();
    assert_eq!(
        search(&browser, "ışık & ses"),
        "https://search.brave.com/search?q=%C4%B1%C5%9F%C4%B1k+%26+ses"
    );
    assert_eq!(typed(&browser, "  "), None);
    // The second list on the page is for private windows.
    let choose = |browser: &mut Browser, name| {
        let place = browser.places(name)[0];
        browser.click(place, Button::Left);
    };
    browser.app.resized((1100.0, 1000.0));
    browser.go("fang://settings");
    browser.app.act(Action::Chapter(Chapter::Search));
    browser.picture("settings-search.png");
    choose(&mut browser, "DuckDuckGo");
    assert_eq!(search(&browser, "a b"), "https://duckduckgo.com/?q=a+b");
    assert_eq!(search(&browser, "a.test"), "https://a.test/");

    browser.click_on(text.add);
    browser.type_text("Benim");
    browser.press(ModifiersState::empty(), "Tab");
    browser.type_text("vp");
    browser.press(ModifiersState::empty(), "Tab");
    browser.type_text("my.test/ara");
    browser.press(ModifiersState::empty(), "Enter");
    assert!(browser.find(text.engine_invalid).is_some());
    browser.picture("add-engine.png");
    browser.type_text("?q=%s");
    browser.press(ModifiersState::empty(), "Enter");
    assert!(matches!(browser.app.overlay, Overlay::None));
    assert_eq!(
        search(&browser, "vp ışık"),
        "https://my.test/ara?q=%C4%B1%C5%9F%C4%B1k"
    );
    assert_eq!(search(&browser, "x"), "https://duckduckgo.com/?q=x");
    choose(&mut browser, "Benim");
    browser.close();

    let mut browser = Browser::start(dir.path(), None);
    assert_eq!(search(&browser, "x"), "https://my.test/ara?q=x");
    browser.go("fang://settings");
    browser.app.act(Action::Focus(Focus::Search));
    browser.type_text("vp");
    assert!(browser.find("Benim").is_some(), "found by its keyword");
    browser.app.act(Action::RemoveEngine(0));
    browser.settle();
    // The chosen engine is gone, so the first one is used.
    assert_eq!(search(&browser, "x"), "https://search.brave.com/search?q=x");
}

/// Pages whose icon is one colour, by path. Also returns what was asked for.
fn site_with_icons() -> (String, Arc<Mutex<Vec<String>>>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    let site = serve(move |path| {
        seen.lock().unwrap().push(path.to_owned());
        match path.strip_prefix("/icon-") {
            Some(color) => format!(
                "<svg xmlns='http://www.w3.org/2000/svg' width='32' height='32'>\
                 <rect width='32' height='32' fill='#{color}'/></svg>"
            ),
            None => format!(
                "<title>Sayfa {path}</title><link rel=icon href='/icon-{}'><h1>Işık {path}</h1>\
                 <a href='/00ff00'>next</a>",
                &path[1..]
            ),
        }
    });
    (site, asked)
}

impl Browser {
    /// Waits for something that another thread brings.
    fn wait_until(&mut self, done: impl Fn(&Browser) -> bool) {
        while !done(self) {
            self.next_event();
        }
        self.settle();
    }

    fn tab_color(&self, index: usize) -> Option<&[u8]> {
        let image = self.app.tab_icon(&self.app.tabs.list()[index])?;
        assert_eq!((image.width, image.height), (16, 16));
        Some(&image.pixels[..3])
    }
}

#[test]
fn shows_icons_everywhere_but_loads_them_once() {
    let _guard = SHARED.lock();
    let dir = TempDir::new();
    let (site, asked) = site_with_icons();
    let mut browser = Browser::start(dir.path(), Some(&format!("{site}/ff0000")));
    browser.wait_until(|browser| browser.tab_color(0).is_some());
    assert_eq!(browser.tab_color(0), Some(&[255, 0, 0][..]));
    browser.press(CTRL, "d");
    browser.press(ModifiersState::empty(), "Enter");
    browser.press(CTRL | SHIFT, "b");
    let red = |pixels: &[u32], rows: std::ops::Range<usize>| {
        let rows = pixels[rows.start * 1100..rows.end * 1100].iter();
        rows.filter(|pixel| **pixel == 0xff0000).count()
    };
    let pixels = browser.picture("icons.png");
    assert_eq!(red(&pixels, 0..40), 256, "in the tab");
    assert_eq!(red(&pixels, 81..113), 256, "on the bookmark bar");
    browser.click_link("00ff00");
    browser.wait_until(|browser| browser.tab_color(0) == Some(&[0, 255, 0]));
    browser.close();
    let requests = |asked: &Arc<Mutex<Vec<String>>>| std::mem::take(&mut *asked.lock().unwrap());
    assert_eq!(
        requests(&asked),
        ["/ff0000", "/icon-ff0000", "/00ff00", "/icon-00ff00"]
    );

    // The next start shows the icons without loading anything.
    let mut browser = Browser::start(dir.path(), None);
    browser.press(CTRL, "h");
    browser.press(CTRL, "1");
    // The page of that tab loads now, and then its icon.
    while asked.lock().unwrap().len() < 2 {
        std::thread::sleep(Duration::from_millis(5));
    }
    requests(&asked);
    browser.press(CTRL, "2");
    let pixels = browser.picture("icons-history.png");
    let green = pixels.iter().filter(|pixel| **pixel == 0x00ff00).count();
    assert_eq!(green, 4 * 256, "one tab, the bar, and two visits");
    browser.go("fang://bookmarks");
    browser.click_on(strings().bar_folder);
    browser.picture("icons-bookmarks.png");
    assert!(requests(&asked).is_empty());

    // Without history and bookmarks, nothing of it is left.
    let mark = browser.app.bar[0].id;
    browser.app.act(Action::DeleteMark(mark));
    browser.settle();
    browser.press(CTRL | SHIFT, "Delete");
    browser.press(ModifiersState::empty(), "Enter");
    assert_eq!(browser.app.site_icon(&site), None);
    assert_eq!(
        store(&dir).icon(&fang_store::icon_site(&site)).unwrap(),
        None
    );
}

const NONE: ModifiersState = ModifiersState::empty();

/// A profile that knows some pages, and the address of the site that has them.
fn profile_with_pages(dir: &TempDir) {
    let mut store = store(dir);
    let day = 24 * 3_600_000;
    for (url, title, visits, days) in [
        ("https://www.ornek.test/", "Örnek Site", 5, 0),
        ("https://www.ornek.test/haber", "Işık haberleri", 2, 1),
        ("https://orman.test/agac", "Ağaçlar", 1, 3),
        ("http://eski.test/sayfa?a=1", "Eski ışık", 1, 40),
        ("https://uzun.test/a", &"Uzun başlık ".repeat(20), 1, 2),
    ] {
        for visit in 0..visits {
            let time = now() - days * day - visit * 1000;
            store.add_visit(url, title, time, true).unwrap();
        }
    }
    store
        .add_bookmark(
            fang_store::OTHER,
            "Işıklı yer imi",
            Some("https://imli.test/"),
            0,
        )
        .unwrap();
}

impl Browser {
    /// The text of the address bar, with what is selected in brackets.
    fn typed(&self) -> String {
        let field = &self.app.address;
        let range = field.selection();
        let text = field.text();
        if range.is_empty() {
            return text.to_owned();
        }
        let (before, selected) = (&text[..range.start], &text[range.clone()]);
        format!("{before}[{selected}]{}", &text[range.end..])
    }

    /// Titles of the rows under the address bar.
    fn rows(&self) -> Vec<String> {
        let panels = self.app.panels();
        let mut rows = Vec::new();
        for element in &panels {
            if let Look::Marked {
                text, dim: false, ..
            } = element.look
            {
                rows.push(text.to_owned());
            }
        }
        rows
    }
}

#[test]
fn completes_known_addresses() {
    let dir = TempDir::new();
    profile_with_pages(&dir);
    let mut browser = Browser::start(dir.path(), None);
    assert!(browser.rows().is_empty(), "nothing opens on its own");
    browser.type_text("or");
    assert_eq!(browser.typed(), "or[nek.test]");
    browser.picture("suggest-complete.png");
    // The first row is what Enter opens.
    assert_eq!(
        browser.rows(),
        ["Örnek Site", "or", "Işık haberleri", "Ağaçlar"]
    );
    browser.type_text("m");
    assert_eq!(browser.typed(), "orm[an.test]");
    browser.press(NONE, "Backspace");
    assert_eq!(browser.typed(), "orm");
    browser.press(NONE, "Backspace");
    assert_eq!(browser.typed(), "or", "deleting completes nothing");
    browser.type_text("m");
    browser.press(NONE, "End");
    assert_eq!(browser.typed(), "orman.test");
    browser.type_text("/a");
    assert_eq!(browser.typed(), "orman.test/a[gac]");
    // Text in the middle stays as it is.
    browser.press(NONE, "Escape");
    assert_eq!(browser.typed(), "orman.test/a");
    assert!(browser.rows().is_empty());
    browser.press(NONE, "Escape");
    assert_eq!(
        (browser.app.focus, browser.typed()),
        (Focus::Page, "".into())
    );
    browser.close();
    assert!(store(&dir).history("", 0..i64::MAX, 0, 99).unwrap().len() == 10);
}

#[test]
fn suggests_pages_bookmarks_and_tabs() {
    let _guard = SHARED.lock();
    let dir = TempDir::new();
    profile_with_pages(&dir);
    let (site, _) = site_with_icons();
    let mut browser = Browser::start(dir.path(), Some(&format!("{site}/0000ff")));
    browser.wait_until(|browser| browser.tab_color(0).is_some());
    browser.press(CTRL, "t");
    browser.type_text("ISIK");
    let page = "Sayfa /0000ff".to_owned();
    assert_eq!(
        browser.rows(),
        ["ISIK", "Işık haberleri", "Işıklı yer imi", "Eski ışık"]
    );
    browser.picture("suggest-words.png");
    browser.press(CTRL, "a");
    browser.type_text("sayfa");
    assert_eq!(browser.rows(), ["sayfa", &page, "Eski ışık"]);
    let pixels = browser.picture("suggest-tab.png");
    // The icon of the page is in its tab and in its row, and on the tile of the site.
    let blue = pixels.iter().filter(|pixel| **pixel == 0xff).count();
    assert_eq!(blue, 2 * 256 + 32 * 32);
    // Switching to the tab closes the empty one that was only used to find it.
    browser.press(NONE, "Down");
    assert_eq!(browser.typed(), format!("{site}/0000ff"));
    browser.press(NONE, "Enter");
    assert_eq!(browser.addresses(), [format!("{site}/0000ff")]);

    // Every source can be turned off.
    browser.press(CTRL, "t");
    let all = browser.app.settings;
    browser.app.set(Settings {
        suggest_tabs: false,
        suggest_history: false,
        ..all
    });
    browser.press(CTRL, "l");
    browser.type_text("isik");
    assert_eq!(browser.rows(), ["isik", "Işıklı yer imi"]);
    browser.app.set(Settings {
        suggest_bookmarks: false,
        ..browser.app.settings
    });
    browser.type_text("l");
    assert_eq!(browser.rows(), ["isikl"]);
}

#[test]
fn chooses_suggestions_with_the_keyboard() {
    let (dir, site) = (TempDir::new(), site());
    {
        let mut store = store(&dir);
        for (path, title) in [("/bir", "deneme bir"), ("/iki", "deneme iki")] {
            let url = format!("{site}{path}");
            store.add_visit(&url, title, now(), true).unwrap();
        }
        store
            .add_visit("https://a.test/", "deneme uc", now() - 1000, false)
            .unwrap();
    }
    let mut browser = Browser::start(dir.path(), None);
    browser.press(NONE, "Down");
    assert_eq!(browser.rows().len(), 2, "one page of each site");
    browser.picture("suggest-top.png");
    browser.press(NONE, "Escape");
    browser.type_text("deneme");
    assert_eq!(browser.rows().len(), 4);
    browser.press(NONE, "Up");
    assert_eq!(browser.typed(), "a.test");
    browser.picture("suggest-chosen.png");
    browser.press(SHIFT, "Delete");
    assert_eq!(browser.rows().len(), 3);
    browser.press(NONE, "Tab");
    assert_eq!(browser.typed(), "deneme", "the first row is what was typed");
    browser.press(NONE, "Tab");
    let chosen = browser.typed();
    assert!(chosen.starts_with(&site));
    browser.press(SHIFT, "Tab");
    assert_eq!(browser.typed(), "deneme");
    browser.press(NONE, "Down");
    browser.press(NONE, "Enter");
    assert_eq!(browser.address(), chosen);

    // Ctrl and Alt open tabs.
    browser.press(CTRL, "l");
    browser.type_text("deneme");
    browser.press(NONE, "Down");
    browser.press(ModifiersState::ALT, "Enter");
    // The page that was opened has another title by now.
    let other = if chosen.ends_with("/bir") {
        "iki"
    } else {
        "bir"
    };
    assert_eq!(browser.addresses(), [&*chosen, &format!("{site}/{other}")]);
    assert_eq!(browser.app.tabs.active(), 1);
    browser.close();
    let left = store(&dir).suggest("uc", now(), 9).unwrap();
    assert_eq!(left, []);
}

#[test]
fn uses_suggestions_with_the_mouse() {
    let (dir, site) = (TempDir::new(), site());
    for path in ["/bir", "/iki", "/uc"] {
        let mut store = store(&dir);
        let url = format!("{site}{path}");
        store
            .add_visit(&url, &format!("Sayfa {path}"), now(), true)
            .unwrap();
    }
    let mut browser = Browser::start(dir.path(), None);
    browser.type_text("sayfa");
    let place = browser.find("Sayfa /bir").unwrap();
    browser.app.mouse_moved(place.0, place.1);
    browser.picture("suggest-mouse.png");
    let area = browser.app.chrome_area(Hit::Address).unwrap();
    browser.click((area.x + area.width - 30.0, place.1), Button::Left);
    assert_eq!(browser.find("Sayfa /bir"), None);
    assert_eq!(browser.rows().len(), 3);
    let place = browser.find("Sayfa /iki").unwrap();
    browser.click(place, Button::Middle);
    assert_eq!(browser.addresses(), ["", &format!("{site}/iki")]);
    let address = (550.0, 60.0);
    browser.click(address, Button::Left);
    assert_eq!(browser.rows().len(), 1, "a click shows the most used sites");
    browser.type_text("sayfa");
    browser.click_on("Sayfa /uc");
    assert_eq!(browser.address(), format!("{site}/uc"));
    assert!(browser.rows().is_empty());
    // A click elsewhere closes the list and brings back the address.
    browser.click(address, Button::Left);
    browser.type_text("x");
    assert_eq!(browser.rows(), ["x"]);
    browser.click((500.0, 600.0), Button::Left);
    assert!(browser.rows().is_empty());
    assert!(site.ends_with(browser.typed().trim_end_matches("/uc")));
}

#[test]
fn searches_with_a_keyword() {
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), None);
    browser.type_text(":d ");
    assert_eq!((browser.typed().as_str(), browser.rows().len()), ("", 0));
    browser.type_text("a b");
    browser.picture("suggest-engine.png");
    let url = |browser: &Browser| browser.app.omnibox.first_url().to_owned();
    assert_eq!(url(&browser), "https://duckduckgo.com/?q=a+b");
    for _ in 0..4 {
        browser.press(NONE, "Backspace");
    }
    assert_eq!(browser.app.omnibox.engine_name(), None);
    browser.type_text(":g");
    browser.press(NONE, "Tab");
    assert_eq!(browser.app.omnibox.engine_name(), Some("Google"));
    browser.press(NONE, "Escape");
    assert_eq!(browser.app.omnibox.engine_name(), None);
    browser.type_text("!w fang");
    assert_eq!(url(&browser), "https://search.brave.com/search?q=%21w+fang");
}

#[test]
fn late_answers_change_nothing() {
    let dir = TempDir::new();
    profile_with_pages(&dir);
    let mut browser = Browser::start(dir.path(), None);
    // The database is busy while someone types.
    let (go_on, wait) = channel::<()>();
    browser.app.worker.run(move |_| {
        let _ = wait.recv();
        Ok(())
    });
    for key in ["o", "r"] {
        browser.app.key(&Key::Character(key.into()), Some(key));
    }
    assert_eq!((browser.typed().as_str(), browser.rows().len()), ("or", 1));
    let old = browser.app.omnibox.latest_question();
    browser.app.key(&Key::Character("m".into()), Some("m"));
    assert!(browser.app.omnibox.latest_question() > old);
    go_on.send(()).unwrap();
    browser.settle();
    assert_eq!(browser.typed(), "orm[an.test]");
    assert_eq!(browser.rows(), ["orman.test", "orm", "Ağaçlar"]);
    // An answer for a list that is closed by now.
    browser.app.key(&Key::Character("a".into()), Some("a"));
    browser.press(NONE, "Escape");
    assert_eq!(
        (browser.typed().as_str(), browser.rows().len()),
        ("orma", 0)
    );
}

#[test]
fn control_and_enter_add_com() {
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), None);
    browser.type_text("localhost:1/x");
    // Not one word, so it is opened as it is.
    browser.app.modifiers_changed(CTRL);
    browser.app.key(&Key::Named(NamedKey::Enter), None);
    assert_eq!(browser.address(), "http://localhost:1/x");
    browser.app.modifiers_changed(NONE);
    browser.settle();
    browser.app.edit_address();
    browser.type_text("fang-test-invalid");
    assert_eq!(
        browser.app.with_com().map(String::from),
        Some("https://fang-test-invalid.com/".into())
    );
    browser.type_text(" x");
    assert_eq!(browser.app.with_com(), None);
}

#[test]
fn asks_the_engine_only_if_wanted() {
    let _guard = SHARED.lock();
    let dir = TempDir::new();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    let engine = serve(move |path| {
        seen.lock().unwrap().push(path.to_owned());
        r#"["hava",["hava","hava durumu","havaalanı"]]"#.into()
    });
    let mut browser = Browser::start(dir.path(), None);
    let suggest = format!("{engine}/s?q=%s").leak();
    for engine in &mut browser.app.engines.list {
        engine.suggest = suggest;
    }
    let requests = || std::mem::take(&mut *asked.lock().unwrap());
    let pause = |browser: &mut Browser| {
        std::thread::sleep(Duration::from_millis(250));
        browser.app.tick();
    };
    browser.type_text("hava");
    assert_eq!(browser.app.omnibox.ask_at(), None, "off by default");
    browser.app.set(Settings {
        suggest_search: true,
        ..browser.app.settings
    });
    browser.press(CTRL, "l");
    browser.type_text("ha");
    browser.app.tick();
    assert_eq!(browser.rows(), ["ha"], "too early");
    browser.type_text("va");
    pause(&mut browser);
    browser.wait_until(|browser| browser.rows().len() > 1);
    assert_eq!(browser.rows(), ["hava", "hava durumu", "havaalanı"]);
    browser.picture("suggest-search.png");
    assert_eq!(requests(), ["/s?q=hava"]);
    assert_eq!(browser.app.omnibox.ask_at(), None);
    browser.press(NONE, "Down");
    assert_eq!(browser.typed(), "hava durumu");
    browser.type_text("x");
    assert_eq!(browser.rows(), ["hava durumux"]);
    // An answer that comes after the next key is not used.
    pause(&mut browser);
    browser.app.key(&Key::Character("y".into()), Some("y"));
    browser.press(NONE, "Escape");
    std::thread::sleep(Duration::from_millis(100));
    browser.settle();
    assert_eq!(
        (browser.rows().len(), browser.app.omnibox.ask_at()),
        (0, None)
    );

    requests();
    for (text, private) in [
        ("ornek.test/gizli", false),
        ("ben@ornek.test", false),
        ("hava", true),
    ] {
        browser.press(CTRL, "l");
        browser.app.private = private;
        browser.app.address.set(text);
        browser.app.address_edited(true);
        assert_eq!(browser.app.omnibox.ask_at(), None, "{text}");
        pause(&mut browser);
    }
    browser.settle();
    assert_eq!(requests(), [""; 0]);
}

#[test]
fn connects_early_only_to_known_sites() {
    let _guard = SHARED.lock();
    let dir = TempDir::new();
    // Counts connections. Nothing is ever sent over them.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let known = format!("http://{}", listener.local_addr().unwrap());
    let connections = || {
        std::thread::sleep(Duration::from_millis(300));
        std::iter::from_fn(|| listener.accept().ok()).count()
    };
    let mut browser = Browser::start(dir.path(), None);
    browser.type_text(known.strip_prefix("http://").unwrap());
    assert_eq!(connections(), 0, "never visited");
    store(&dir)
        .add_visit(&format!("{known}/"), "", now(), true)
        .unwrap();
    browser.press(CTRL, "a");
    browser.type_text("1");
    assert!(browser.typed().starts_with("1[27.0.0.1:"));
    assert_eq!(connections(), 0, "one letter is not enough");
    browser.type_text("27");
    while connections() == 0 {}

    // Pressing the button on a link is enough, before it goes up.
    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    other.set_nonblocking(true).unwrap();
    let link = format!("http://{}/x", other.local_addr().unwrap());
    let page = serve(move |_| format!("<a href='{link}'>link</a>"));
    browser.go(&page);
    browser.move_to_link("/x");
    std::thread::sleep(Duration::from_millis(100));
    assert!(other.accept().is_err(), "the mouse only passes");
    browser.app.mouse_down(Button::Left);
    while other.accept().is_err() {
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn tells_about_the_open_site() {
    let _guard = SHARED.lock();
    let (dir, site) = (TempDir::new(), site());
    let text = strings();
    let mut browser = Browser::start(dir.path(), Some(&format!("{site}/a")));
    let url = Url::parse(&site).unwrap();
    let other = Url::parse("https://a.test/").unwrap();
    // Other tests sign in on the same host.
    Loader::shared().forget_cookies(&url);
    Loader::shared().add_cookie("of-another-site");
    Loader::shared().add_cookie_for(url.host_str().unwrap(), "of-this-site");
    browser.click_button(Hit::Site);
    assert!(browser.find(text.not_secure_title).is_some());
    assert!(browser.find(text.certificate).is_none());
    let count = |count: &str| text.cookies_of_site.replace("{}", count);
    assert!(browser.find(&count("1")).is_some());
    browser.picture("site-not-secure.png");
    browser.click_on(text.delete);
    assert!(browser.find(&count("0")).is_some());
    assert!(browser.find(text.delete).is_none());
    assert_eq!(Loader::shared().count_cookies(&other), 1);
    Loader::shared().forget_cookies(&other);
    let saved = store(&dir).cookies().unwrap();
    assert!(saved.iter().all(|cookie| cookie.name != "of-this-site"));

    browser.click_on("+");
    assert_eq!(browser.app.zoom_percent(), 110);
    browser.picture("site-zoom.png");
    browser.click_on(text.reset);
    assert_eq!(browser.app.zoom_percent(), 100);
    // A second click on the sign closes it, and so does a click next to it.
    browser.click_button(Hit::Site);
    assert!(browser.find(text.site_zoom).is_none());
    browser.click_button(Hit::Site);
    browser.click((900.0, 600.0), Button::Left);
    assert!(browser.find(text.site_zoom).is_none());

    let certificate = fang_net::Certificate {
        subject: String::new(),
        issuer: "Let's Encrypt".into(),
        expires: 1_800_000_000,
    };
    for (certificate, name) in [
        (Some(certificate), "site-secure.png"),
        (None, "site-unknown.png"),
    ] {
        let known = certificate.is_some();
        let url = browser.app.tabs.current().url().unwrap().clone();
        browser.app.overlay = Overlay::Site(SiteBubble::with_certificate(url, certificate));
        browser.picture(name);
        assert_eq!(browser.find("Let's Encrypt").is_some(), known);
        assert_eq!(browser.find(text.no_certificate).is_none(), known);
    }
    // It does not stay over another page.
    browser.app.travel(true);
    browser
        .app
        .go(Url::parse(&format!("{site}/b")).unwrap(), None, false);
    browser.settle();
    assert!(matches!(browser.app.overlay, Overlay::None));
    browser.click_button(Hit::Site);
    browser.click_on(text.settings);
    assert_eq!(browser.address(), "fang://settings");
    assert!(matches!(browser.app.overlay, Overlay::None));
    assert!(
        browser.app.chrome_area(Hit::Site).is_none(),
        "our own pages have no sign"
    );
}

#[test]
fn suggests_on_the_new_tab_page() {
    let _guard = SHARED.lock();
    let dir = TempDir::new();
    profile_with_pages(&dir);
    let (site, _) = site_with_icons();
    let mut browser = Browser::start(dir.path(), Some(&format!("{site}/0000ff")));
    browser.wait_until(|browser| browser.tab_color(0).is_some());
    browser.press(CTRL, "t");
    let blue = |pixels: &[u32]| pixels.iter().filter(|pixel| **pixel == 0xff).count();
    // On its tile the icon is twice as large. Other sites have a letter.
    let pixels = browser.picture("start-icons.png");
    assert_eq!(blue(&pixels), 256 + 32 * 32);

    let place = |browser: &Browser, wanted: Action| {
        let elements = browser.app.inner_elements();
        let found = elements.iter().find(|one| one.action == Some(wanted));
        let area = found.unwrap().area;
        (area.x + 10.0, area.y + 10.0 + browser.app.top())
    };
    let field = place(&browser, Action::Focus(Focus::Search));
    browser.click(field, Button::Left);
    assert!(browser.rows().is_empty(), "the sites are there already");
    browser.type_text("or");
    let text = |browser: &mut Browser| browser.app.field().unwrap().text().to_owned();
    assert_eq!(text(&mut browser), "ornek.test");
    assert_eq!(browser.app.address.text(), "");
    assert_eq!(browser.rows().len(), 4);
    browser.picture("start-suggest.png");
    browser.press(NONE, "Down");
    assert_eq!(text(&mut browser), "or", "the search row");
    browser.press(NONE, "Escape");
    assert!(browser.rows().is_empty());
    assert_eq!(text(&mut browser), "or");
    // A click on the address bar leaves the text alone, and takes the suggestions along.
    browser.type_text("m");
    browser.click((550.0, 60.0), Button::Left);
    assert_eq!(
        (browser.app.focus, browser.typed().as_str()),
        (Focus::Address, "")
    );
    browser.type_text("x");
    assert_eq!(browser.rows(), ["x"]);
    browser.click(field, Button::Left);
    assert!(browser.rows().is_empty());
    assert_eq!(browser.app.address.text(), "");
    assert_eq!(text(&mut browser), "orman.test");

    browser.press(CTRL, "a");
    browser.type_text(":d ");
    assert_eq!(browser.app.omnibox.engine_name(), Some("DuckDuckGo"));
    browser.picture("start-engine.png");
    browser.press(NONE, "Backspace");
    browser.type_text("sayfa");
    // The page is open in the first tab.
    browser.press(NONE, "Down");
    browser.press(NONE, "Enter");
    assert_eq!(browser.addresses(), [format!("{site}/0000ff")]);

    // The button works like Enter.
    browser.press(CTRL, "t");
    browser.click(field, Button::Left);
    browser.type_text(&format!("{site}/00ff00"));
    let button = place(&browser, Action::StartSearch);
    browser.click(button, Button::Left);
    assert_eq!(browser.address(), format!("{site}/00ff00"));
}

#[test]
fn moves_together_with_the_rest() {
    let _guard = SHARED.lock();
    let dir = TempDir::new();
    let (site, _) = site_with_icons();
    let mut browser = Browser::start(dir.path(), Some(&format!("{site}/ff0000")));
    browser.wait_until(|browser| browser.tab_color(0).is_some());
    browser.press(CTRL, "t");
    let mut clock = Clock::start(&mut browser);
    browser.app.act(Action::CloseTab(0));
    clock.pass(&mut browser.app, 0);
    clock.pass(&mut browser.app, 60);
    let closing = browser.app.motion.closing(clock.0).next().unwrap();
    assert_eq!(closing.tab.icon.unwrap().pixels[..3], [255, 0, 0]);

    // Suggestions are there at once, and the window knows that they lie over the page.
    clock.pass(&mut browser.app, 1000);
    assert!(!browser.app.is_covered());
    browser.type_text("127");
    assert!(!browser.rows().is_empty() && browser.app.is_covered());
    clock.pass(&mut browser.app, 0);
    assert_eq!(browser.app.motion.overlay(clock.0), None);
}
