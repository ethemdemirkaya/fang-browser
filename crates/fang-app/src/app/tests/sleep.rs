//! Tabs that go to sleep, and when they do not.

use super::*;
use crate::tabs::Tab;

const MINUTE: Duration = Duration::from_secs(60);

/// Serves pages that the cache may keep, and notes which ones were asked for.
fn noted() -> (String, Arc<Mutex<Vec<String>>>) {
    let loads = Arc::new(Mutex::new(Vec::new()));
    let seen = loads.clone();
    let site = serve(move |path| {
        seen.lock().unwrap().push(path.to_owned());
        let keep = if path.starts_with("/kept") { "!" } else { "" };
        format!("{keep}<title>T {path}</title>{}", "<p>x".repeat(300))
    });
    (site, loads)
}

impl Browser {
    /// Opens these pages in tabs of their own. The last one is shown.
    fn with_tabs(dir: &TempDir, site: &str, paths: &[&str]) -> Self {
        let mut browser = Self::start(dir.path(), Some(&format!("{site}{}", paths[0])));
        for path in &paths[1..] {
            browser.press(CTRL, "t");
            browser.go(&format!("{site}{path}"));
        }
        browser
    }

    /// Lets time pass for the tabs without waiting for it.
    fn wait(&mut self, time: Duration) {
        self.app.sleep_tabs(Instant::now() + time);
    }

    fn change(&mut self, change: impl FnOnce(&mut Settings)) {
        let mut settings = self.app.settings;
        change(&mut settings);
        self.app.act(Action::Set(settings));
        self.settle();
    }

    /// One letter for every tab: asleep, loaded or neither.
    fn states(&self) -> String {
        let state = |tab: &Tab| match (tab.is_waiting(), tab.loaded.is_some()) {
            (true, false) => 'z',
            (false, true) => 'p',
            _ => '-',
        };
        self.app.tabs.list().iter().map(state).collect()
    }
}

#[test]
fn hidden_tabs_sleep_and_wake_at_the_same_place() {
    let (dir, (site, loads)) = (TempDir::new(), noted());
    let mut browser = Browser::with_tabs(&dir, &site, &["/first"]);
    browser.go(&format!("{site}/kept"));
    browser.app.scroll_to(1200.0);
    browser.settle();
    browser.press(CTRL, "t");
    browser.go(&format!("{site}/b"));
    browser.wait(29 * MINUTE);
    assert_eq!(browser.states(), "pp");
    let due = browser.app.next_sleep().unwrap();
    assert!(due > Instant::now() + 29 * MINUTE && due <= Instant::now() + 30 * MINUTE);

    browser.wait(31 * MINUTE);
    assert_eq!(browser.states(), "zp");
    assert_eq!(browser.app.next_sleep(), None, "nothing is left to do");
    let tab = &browser.app.tabs.list()[0];
    assert_eq!(tab.title(), Some("T /kept"));
    assert_eq!((tab.place(), tab.can_travel(false)), (1200.0, true));
    browser.app.act(Action::Pin(0));
    browser.picture("sleep.png");
    browser.app.act(Action::Pin(0));

    loads.lock().unwrap().clear();
    browser.click(browser.tab(0), Button::Left);
    assert_eq!(browser.states(), "pp");
    assert_eq!(browser.app.tabs.current().scroll, 1200.0);
    assert!(loads.lock().unwrap().is_empty(), "it came from the cache");
    browser.app.travel(false);
    browser.settle();
    assert_eq!(browser.address(), format!("{site}/first"));
    browser.close();
    let visits = store(&dir).history("", 0..i64::MAX, 0, 9).unwrap();
    assert_eq!(visits.len(), 3, "waking up is not a visit");
}

#[test]
fn the_time_is_a_setting() {
    let (dir, (site, _)) = (TempDir::new(), noted());
    let mut browser = Browser::with_tabs(&dir, &site, &["/a", "/b"]);
    browser.change(|settings| settings.sleep_minutes = 0);
    assert_eq!(browser.app.next_sleep(), None);
    browser.wait(600 * MINUTE);
    assert_eq!(browser.states(), "pp");
    browser.app.act(Action::ShowSettings(Chapter::Memory));
    browser.click_on(strings().minutes_5);
    browser.wait(4 * MINUTE);
    assert_eq!(browser.states(), "pp-");
    browser.wait(6 * MINUTE);
    assert_eq!(browser.states(), "zz-");
    browser.close();
    let browser = Browser::start(dir.path(), None);
    assert_eq!(browser.app.settings.sleep_minutes, 5);
}

#[test]
fn a_limit_lets_tabs_sleep_earlier() {
    let (dir, (site, _)) = (TempDir::new(), noted());
    let mut browser = Browser::with_tabs(&dir, &site, &["/a", "/b", "/c"]);
    assert_eq!(browser.app.limit_at, None, "there is no limit at first");
    browser.change(|settings| settings.ram_limit = 1 << 20);
    assert!(browser.app.limit_at.is_some());
    browser.wait(MINUTE);
    assert_eq!(browser.states(), "ppp");
    assert_eq!(browser.app.limit_at, None, "an idle browser has no timer");

    // The tests alone need more than this.
    browser.change(|settings| settings.ram_limit = 1);
    browser.wait(Duration::ZERO);
    assert_eq!(browser.states(), "ppp", "not in the middle of loading");
    browser.wait(MINUTE);
    assert_eq!(browser.states(), "zzp", "the visible tab stays");
    browser.click(browser.tab(0), Button::Left);
    browser.wait(MINUTE);
    assert_eq!(browser.states(), "pzz");
}

#[test]
fn the_tab_that_was_hidden_first_goes_first() {
    let (dir, (site, _)) = (TempDir::new(), noted());
    let mut browser = Browser::with_tabs(&dir, &site, &["/a", "/b", "/c"]);
    let order = |browser: &Browser| -> Vec<usize> {
        let tabs = browser.app.sleepy().into_iter();
        tabs.map(|(_, index)| index).collect()
    };
    assert_eq!(order(&browser), [0, 1]);
    browser.click(browser.tab(0), Button::Left);
    assert_eq!(order(&browser), [1, 2]);
    browser.click(browser.tab(1), Button::Left);
    assert_eq!(order(&browser), [2, 0]);
}

#[test]
fn some_tabs_stay_awake() {
    let (go, next) = channel();
    let part = answer("text/html", 100, b"<title>x</title><p>one</p>");
    let slow = serve_pieces(vec![vec![part, Vec::new()]], next);
    let (dir, (site, _)) = (TempDir::new(), noted());
    let mut browser = Browser::with_tabs(&dir, &site, &["/a", "/b", "/c"]);
    // One is still loading.
    browser.app.open(slow, None, true);
    while browser.app.tabs.list()[3].loaded.is_none() {
        browser.next_event();
    }
    // One has crashed. Its page tells so, and there is no process to end.
    let tab = browser.app.tabs.get_mut(1).unwrap();
    tab.loaded.as_mut().unwrap().stop();
    browser.wait(600 * MINUTE);
    assert_eq!(browser.states(), "zppp");
    assert!(!browser.app.tabs.list()[1].has_page());
    drop(go);
}

#[test]
fn chosen_sites_stay_awake() {
    let text = strings();
    let (dir, (site, _)) = (TempDir::new(), noted());
    let mut browser = Browser::with_tabs(&dir, &site, &["/a", "/b"]);
    browser.click(browser.tab(0), Button::Right);
    browser.click_on(text.keep_awake);
    browser.wait(600 * MINUTE);
    assert_eq!(browser.states(), "pp");

    browser.app.act(Action::ShowSettings(Chapter::Memory));
    assert!(browser.find("127.0.0.1").is_some());
    browser.app.act(Action::AddAwakeSite);
    browser.type_text("two words");
    browser.press(ModifiersState::empty(), "Enter");
    assert!(browser.find(text.not_a_site).is_some());
    browser.picture("sleep-site.png");
    browser.press(CTRL, "a");
    browser.type_text("www.Example.com/x");
    browser.press(ModifiersState::empty(), "Enter");
    assert_eq!(browser.app.awake, ["127.0.0.1", "example.com"]);
    browser.close();

    let mut browser = Browser::start(dir.path(), None);
    assert_eq!(browser.app.awake, ["127.0.0.1", "example.com"]);
    browser.click(browser.tab(0), Button::Left);
    browser.click(browser.tab(0), Button::Right);
    browser.click_on(text.let_sleep);
    assert_eq!(browser.app.awake, ["example.com"]);
    browser.click(browser.tab(1), Button::Left);
    browser.wait(31 * MINUTE);
    assert_eq!(browser.states(), "zp-");
    // They go with the other settings of sites.
    browser.press(CTRL | SHIFT, "Delete");
    browser.click_on(text.all_time);
    browser.click_on(text.clear_sites);
    browser.click_on(text.delete);
    assert!(browser.app.awake.is_empty());
}

#[test]
fn late_news_does_not_wake_a_tab() {
    let (dir, (site, loads)) = (TempDir::new(), noted());
    let mut browser = Browser::with_tabs(&dir, &site, &["/a", "/b"]);
    let page = browser.app.tabs.list()[0].shown.unwrap();
    // The process ends while a message of it, or its end, is still on the way.
    browser.wait(31 * MINUTE);
    browser.app.event(Event::Page(page::Event::News(page)));
    browser.settle();
    assert_eq!(browser.states(), "zp");
    assert_eq!(browser.app.tabs.list()[0].title(), Some("T /a"));
    assert_eq!(loads.lock().unwrap().len(), 2);
    // A tab that is loaded again without being shown has its full time once more.
    browser.app.act(Action::ReloadTab(0, Reload::Page));
    browser.settle();
    assert_eq!(browser.states(), "pp");
    browser.wait(29 * MINUTE);
    assert_eq!(browser.states(), "pp");
    browser.wait(31 * MINUTE);
    assert_eq!(browser.states(), "zp");
}

#[test]
fn sleeping_tabs_are_saved_and_come_back() {
    let (dir, (site, _)) = (TempDir::new(), noted());
    let mut browser = Browser::with_tabs(&dir, &site, &["/a"]);
    browser.app.scroll_to(900.0);
    browser.press(CTRL, "t");
    browser.go(&format!("{site}/b"));
    browser.wait(31 * MINUTE);
    browser.crash();
    let mut browser = Browser::start(dir.path(), None);
    assert_eq!(browser.states(), "zp");
    assert_eq!(browser.app.tabs.list()[0].title(), Some("T /a"));
    browser.click(browser.tab(0), Button::Left);
    assert_eq!(browser.app.tabs.current().scroll, 900.0);
}

#[test]
fn the_settings_show_live_numbers() {
    let text = strings();
    let (dir, (site, _)) = (TempDir::new(), noted());
    let mut browser = Browser::with_tabs(&dir, &site, &["/a", "/b"]);
    assert_eq!(browser.app.next_usage(), None);
    browser.app.act(Action::ShowSettings(Chapter::Memory));
    browser.settle();
    assert!(browser.app.next_usage().is_some());
    browser.wait(31 * MINUTE);
    // Pages are threads in tests, so there is nothing to measure.
    browser.app.tabs.get_mut(0).unwrap().saved = Some(12 << 20);
    browser.app.tick();
    assert!(browser.find(text.memory_all).is_some());
    assert!(browser.find("T /a").is_some());
    let freed = text.asleep_saved.replace("{}", "12 MB");
    assert!(browser.find(&freed).is_some());
    assert!(browser.find("12 MB").is_some(), "all together");
    browser.picture("sleep-settings.png");
    let next = browser.app.next_usage().unwrap();
    assert!(next > Instant::now(), "not all the time");
    browser.app.act(Action::Chapter(Chapter::About));
    assert_eq!(browser.app.next_usage(), None);

    // The card says it too.
    let ((x, y), mut clock) = (browser.tab(0), Clock::start(&mut browser));
    browser.app.mouse_moved(x, y);
    clock.pass(&mut browser.app, 0);
    clock.pass(&mut browser.app, 900);
    clock.pass(&mut browser.app, 400);
    assert!(browser.app.motion.has_card());
    browser.picture("sleep-card.png");
}
