//! The shields. All browsers of one program share them, so every test here runs in a program
//! of its own.

use super::*;
use crate::app::shields::Do;
use fang_shields::{Blocking, Cookies, Https, SiteRules};

/// Runs the calling test again in another program. Returns whether this is that program.
pub fn alone() -> bool {
    if std::env::var_os("FANG_ALONE").is_some() {
        return true;
    }
    let name = std::thread::current().name().unwrap().to_owned();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&name, "--exact", "--nocapture"])
        .env("FANG_ALONE", "1")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{name}\n{text}");
    false
}

/// A page with ads. Gives its address and the paths that were asked for.
pub fn site_with_ads() -> (String, Arc<Mutex<Vec<String>>>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    let site = serve(move |path| {
        seen.lock().unwrap().push(path.to_owned());
        let ads: String = (0..12).map(|n| format!("<img src=/ads/{n}.png>")).collect();
        format!("<title>Haber</title><h1>Haber</h1>{ads}<img src=/photo.svg>")
    });
    Loader::shared()
        .shields()
        .load(["/ads/*$image\n".to_owned()])
        .unwrap();
    (site, asked)
}

/// Files of the site itself are only blocked in this mode.
pub fn block_more(browser: &mut Browser) {
    let settings = Settings {
        blocking: Blocking::Aggressive,
        ..browser.app.settings
    };
    browser.app.act(Action::Set(settings));
}

fn rules(site: &str) -> SiteRules {
    let url = Url::parse(site).unwrap();
    Loader::shared().shields().site_rules(&url)
}

#[test]
fn the_panel_counts_and_changes_one_site() {
    if !alone() {
        return;
    }
    let text = strings();
    let (dir, (site, asked)) = (TempDir::new(), site_with_ads());
    let ads = |asked: &Mutex<Vec<String>>| {
        let mut asked = asked.lock().unwrap();
        let count = asked
            .iter()
            .filter(|path| path.starts_with("/ads/"))
            .count();
        asked.clear();
        count
    };
    let mut browser = Browser::start(dir.path(), None);
    assert!(browser.app.shields_view().is_none(), "our own page");
    assert!(browser.app.chrome_area(Hit::Shields).is_none());
    block_more(&mut browser);
    browser.go(&site);
    assert_eq!(ads(&asked), 0);
    let view = browser.app.shields_view().unwrap();
    assert_eq!((view.on, view.count), (true, 12));
    browser.picture("shields-button.png");

    browser.click_button(Hit::Shields);
    assert!(browser.find(text.blocked_here).is_some());
    browser.picture("shields-panel.png");
    browser.click_button(Hit::Shields);
    assert!(
        matches!(browser.app.overlay, Overlay::None),
        "a second click"
    );
    browser.click_button(Hit::Shields);
    browser.click_on(text.blocked_here);
    browser.picture("shields-panel-list.png");
    browser.click_on(text.blocked_here);
    browser.click_on(text.advanced);
    browser.picture("shields-panel-advanced.png");
    browser.click_on(text.blocking);
    browser.picture("shields-panel-choices.png");
    browser.click_on(text.blocking_off);
    assert_eq!(ads(&asked), 12, "the page was loaded again");
    assert_eq!(rules(&site).blocking, Some(Blocking::Off));
    assert_eq!(browser.app.shields_view().unwrap().count, 0);
    browser.click_on(text.blocking_aggressive);
    assert_eq!(rules(&site), SiteRules::default(), "like all sites again");
    assert_eq!(ads(&asked), 0);

    browser.click_on(text.shields_up);
    assert!(rules(&site).off);
    assert_eq!(ads(&asked), 12);
    assert!(!browser.app.shields_view().unwrap().on);
    assert!(browser.find(text.advanced).is_none(), "nothing works now");
    browser.picture("shields-panel-off.png");
    browser.close();

    // The next start of the browser knows it.
    Loader::shared().restore_sites(&[]);
    let mut browser = Browser::start(dir.path(), Some(&site));
    assert!(!browser.app.shields_view().unwrap().on);
    browser.go("fang://settings");
    browser.app.act(Action::Chapter(Chapter::Shields));
    assert!(browser.find("127.0.0.1").is_some());
    browser.app.act(Action::Shields(Do::RemoveSite(0)));
    assert!(browser.find("127.0.0.1").is_none());
    browser.close();
    Loader::shared().restore_sites(&[]);
    let _browser = Browser::start(dir.path(), None);
    assert_eq!(rules(&site), SiteRules::default());
}

#[test]
fn the_panel_fits_into_every_window() {
    if !alone() {
        return;
    }
    let (dir, (site, _)) = (TempDir::new(), site_with_ads());
    let mut browser = Browser::start(dir.path(), None);
    block_more(&mut browser);
    browser.go(&site);
    browser.click_button(Hit::Shields);
    browser.app.act(Action::Shields(Do::Advanced));
    browser.app.act(Action::Shields(Do::List));
    for (width, height) in [
        (330.0, 300.0),
        (400.0, 700.0),
        (1000.0, 500.0),
        (1900.0, 1000.0),
    ] {
        browser.app.resized((width, height));
        browser.app.scroll_shields(-1000.0);
        browser.settle();
        browser.picture(&format!("shields-panel-{width}.png"));
        browser.app.scroll_shields(1000.0);
        browser.picture(&format!("shields-panel-{width}-end.png"));
        assert!(browser.find(strings().filter_lists).is_some(), "{width}");
        for element in browser.app.panels() {
            let area = element.area;
            assert!(area.x >= 0.0 && area.x + area.width <= width, "{area:?}");
            assert!(area.y >= 0.0 && area.y + area.height <= height, "{area:?}");
        }
    }
}

#[test]
fn asks_before_an_insecure_page() {
    if !alone() {
        return;
    }
    let (text, dir, site) = (strings(), TempDir::new(), site());
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.app.act(Action::Set(Settings {
        https: Https::Strict,
        ..browser.app.settings
    }));
    browser.go(&format!("{site}/local"));
    assert!(
        browser.app.problem().is_none(),
        "this computer is no danger"
    );
    // Nobody can have this address, so nothing leaves the computer.
    browser.go("http://240.0.0.1/private");
    let notice = browser.app.problem().unwrap();
    assert_eq!(notice.buttons, [text.go_back, text.continue_insecure]);
    for (width, height) in [(400.0, 600.0), (1000.0, 700.0), (1900.0, 1000.0)] {
        browser.app.resized((width, height));
        browser.picture(&format!("insecure-{width}.png"));
    }
    let button = |browser: &Browser, wanted: usize| {
        let (width, height) = browser.app.size;
        let size = (width, height - browser.app.top());
        let notice = browser.app.problem().unwrap();
        let places = (0..size.0 as usize / 8)
            .flat_map(|x| (0..size.1 as usize / 8).map(move |y| (x as f32 * 8.0, y as f32 * 8.0)));
        let found = places
            .into_iter()
            .find(|place| notice.over_button(&browser.app.fonts, size, *place) == Some(wanted));
        let (x, y) = found.unwrap();
        (x, y + browser.app.top())
    };
    let place = button(&browser, 0);
    browser.click(place, Button::Left);
    assert_eq!(browser.address(), format!("{site}/local"));

    browser.go("http://240.0.0.1/private");
    let place = button(&browser, 1);
    browser.click(place, Button::Left);
    let page = browser.app.tabs.current().loaded.as_ref().unwrap();
    assert!(!matches!(
        page.problem,
        Some(crate::page::Problem::Insecure(_))
    ));
    assert!(page.problem.is_some(), "nobody is there");
}

#[test]
fn filter_lists_are_chosen_in_the_settings() {
    if !alone() {
        return;
    }
    let text = strings();
    let dir = TempDir::new();
    let server = serve(|_| "[Adblock Plus 2.0]\n! Title: Test\n||ads.test^\n".into());
    let mut browser = Browser::start(dir.path(), None);
    browser.go("fang://settings");
    browser.app.act(Action::Chapter(Chapter::Filters));
    browser.app.act(Action::Shields(Do::AddRule));
    browser.type_text("! x");
    browser.press(ModifiersState::empty(), "Enter");
    assert!(browser.find(text.rule_invalid).is_some());
    browser.picture("shields-add-rule.png");
    browser.press(CTRL, "a");
    browser.type_text("||own.test^");
    browser.press(ModifiersState::empty(), "Enter");
    assert_eq!(browser.app.filters.rules, ["||own.test^"]);
    browser.app.act(Action::Shields(Do::AddList));
    let address = format!("{server}/list.txt");
    let Overlay::Filter(dialog) = &mut browser.app.overlay else {
        panic!("no dialog");
    };
    dialog.field.set(&address);
    browser.press(ModifiersState::empty(), "Enter");
    assert_eq!(browser.app.filters.lists, std::slice::from_ref(&address));
    let start = Instant::now();
    while crate::filters::status(&address).is_none() {
        assert!(start.elapsed() < LONG);
        browser.next_event();
    }
    browser.app.resized((1000.0, 900.0));
    browser.picture("settings-filters.png");
    browser.app.scroll_by(10_000.0);
    browser.picture("settings-filters-end.png");
    browser.app.resized((420.0, 700.0));
    browser.picture("settings-filters-narrow.png");
    browser.close();
    let mut browser = Browser::start(dir.path(), None);
    assert_eq!(browser.app.filters.rules, ["||own.test^"]);
    browser.app.act(Action::Shields(Do::RemoveRule(0)));
    browser.app.act(Action::Shields(Do::RemoveList(0)));
    assert!(browser.app.filters.rules.is_empty() && browser.app.filters.lists.is_empty());
}

#[test]
fn forgets_a_site_when_it_is_closed() {
    if !alone() {
        return;
    }
    let (dir, site) = (TempDir::new(), site());
    let mut browser = Browser::start(dir.path(), Some(&site));
    Loader::shared().add_cookie_for("127.0.0.1", "gone");
    Loader::shared().add_cookie_for("other.test", "stays");
    browser.app.open_shields();
    browser.app.advanced = true;
    browser.click_on(strings().forget_site);
    assert_eq!(rules(&site).forget, Some(true));
    assert!(browser.app.shields_due().next().is_none(), "it is open");
    browser.press(CTRL, "t");
    assert_eq!(browser.app.tabs.list().len(), 2);
    browser.app.close_tab(0);
    assert!(browser.app.shields_due().next().is_some());
    assert_eq!(Loader::shared().cookies().len(), 2, "not at once");
    browser.app.forget_closed();
    browser.settle();
    let left = Loader::shared().cookies();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].name, "stays");

    browser.go(&site);
    Loader::shared().add_cookie_for("127.0.0.1", "gone");
    browser.close();
    assert_eq!(store(&dir).cookies().unwrap().len(), 1, "at the end");
}

#[test]
fn clearing_sites_also_clears_their_shields() {
    if !alone() {
        return;
    }
    let (dir, (site, _)) = (TempDir::new(), site_with_ads());
    let mut browser = Browser::start(dir.path(), Some(&site));
    browser.app.open_shields();
    browser.app.act(Action::Shields(Do::Choose(
        crate::app::shields::Choice::Cookies(Cookies::BlockAll),
    )));
    browser.settle();
    assert_eq!(rules(&site).cookies, Some(Cookies::BlockAll));
    browser.app.close_overlay();
    browser.press(SHIFT | CTRL, "Delete");
    browser.app.act(Action::ClearRange(4));
    browser.app.act(Action::ClearSites);
    browser.press(ModifiersState::empty(), "Enter");
    assert_eq!(rules(&site), SiteRules::default());
}
