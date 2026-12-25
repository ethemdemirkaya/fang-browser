//! Downloads in the window. All files go to temporary folders, and nothing is opened.

use super::shields::alone;
use super::*;
use crate::app::downloads::Act;
use crate::downloads::{Info, Stage, Starter};
use crate::test::{serve_all, serve_pieces};

const FILE: &str = "200 OK\r\nContent-Type: application/zip";

/// Pages with links to files. `/page` is one, `/new` opens the file in a new tab.
fn files() -> String {
    serve_all(|asked| {
        let html = "200 OK\r\nContent-Type: text/html".to_owned();
        match &*asked.path {
            "/a.zip" => (FILE.into(), "PK..".into()),
            "/note" => {
                let head = "200 OK\r\nContent-Type: text/html\r\n\
                            Content-Disposition: attachment; filename=\"not.html\"";
                (head.into(), "<h1>not".into())
            }
            "/setup.exe" => (FILE.into(), "MZ".into()),
            "/new" => (html, "<a target=_blank href=/a.zip>file</a>".into()),
            "/post" => {
                let form = "<form method=post action=/bill><input name=a><button>x</button></form>";
                (html, form.into())
            }
            "/bill" => (FILE.into(), asked.method.clone()),
            "/favicon.ico" => ("404 Not Found".into(), String::new()),
            path => (
                html,
                format!("<title>{path}</title><a href=/a.zip>file</a>"),
            ),
        }
    })
}

/// Pieces of a file, with a signal between them.
fn slow_file() -> (String, std::sync::mpsc::Sender<()>) {
    let (send, next) = channel();
    let first = answer("application/zip", 8, b"PK..");
    let url = serve_pieces(vec![vec![first, b"more".to_vec()]], next);
    (format!("{url}slow.zip"), send)
}

impl Browser {
    fn with_folder(dir: &TempDir, address: Option<&str>) -> Self {
        let mut browser = Self::start(dir.path(), None);
        browser.app.set_download_folder(&dir.path().join("files"));
        if let Some(address) = address {
            browser.go(address);
        }
        browser
    }

    pub fn infos(&self) -> Vec<Info> {
        let infos = self.app.download_infos();
        infos.into_iter().map(|(_, info)| info).collect()
    }

    /// Waits until this is true for the newest download.
    pub fn until(&mut self, done: impl Fn(&Info) -> bool) -> Info {
        let start = Instant::now();
        loop {
            if let Some(info) = self.infos().into_iter().next()
                && done(&info)
            {
                self.settle();
                return info;
            }
            // Not every byte is news, and a thread ends a little after its last news.
            if let Ok(event) = self.events.recv_timeout(Duration::from_millis(20)) {
                self.app.event(event);
            }
            assert!(start.elapsed() < LONG, "{:?}", self.infos());
        }
    }

    pub fn until_stage(&mut self, stage: Stage) -> Info {
        self.until(|info| info.stage == stage && !info.busy)
    }

    fn act_on_first(&mut self, act: Act) {
        let id = self.app.download_infos()[0].0;
        self.app.act(Action::Download(id, act));
    }
}

#[test]
fn a_link_to_a_file_leaves_the_page_alone() {
    let (dir, site) = (TempDir::new(), files());
    let mut browser = Browser::with_folder(&dir, Some(&format!("{site}/page")));
    assert!(browser.app.downloads_view().is_none(), "no button yet");
    browser.click_link("a.zip");
    let info = browser.until_stage(Stage::Done);
    assert_eq!(info.path, dir.path().join("files").join("a.zip"));
    assert_eq!(std::fs::read(&info.path).unwrap(), b"PK..");
    assert_eq!(info.source.unwrap().as_str(), format!("{site}/page"));
    assert_eq!(browser.address(), format!("{site}/page"));
    assert!(browser.app.tabs.current().loaded.is_some());
    assert_eq!(browser.notices(), 0);
    // The bubble shows it, and there is a button now.
    assert!(matches!(browser.app.overlay, Overlay::Downloads));
    assert!(browser.app.downloads_view().is_some());
    browser.picture("downloads-bubble.png");
    browser.press(ModifiersState::empty(), "Escape");
    assert!(matches!(browser.app.overlay, Overlay::None));

    // A page that wants to be saved is saved, and a second file of the same name is new.
    browser.go(&format!("{site}/note"));
    let info = browser.until_stage(Stage::Done);
    assert_eq!(info.name(), "not.html");
    browser.press(ModifiersState::empty(), "Escape");
    browser.click_link("a.zip");
    browser.until(|info| info.name() == "a (1).zip" && info.stage == Stage::Done);
    browser.close();
    let saved = store(&dir).downloads().unwrap();
    assert_eq!(saved.len(), 3);
    // None of them was a visit.
    let visits = store(&dir).history("", 0..i64::MAX, 0, 9).unwrap();
    assert_eq!(visits.len(), 1);
}

#[test]
fn a_tab_that_was_only_for_a_file_closes() {
    let (dir, site) = (TempDir::new(), files());
    let mut browser = Browser::with_folder(&dir, Some(&format!("{site}/new")));
    browser.click_link("a.zip");
    browser.until_stage(Stage::Done);
    assert_eq!(browser.addresses(), [format!("{site}/new")]);
}

#[test]
fn an_empty_tab_stays_empty() {
    let (dir, site) = (TempDir::new(), files());
    let mut browser = Browser::with_folder(&dir, Some(&format!("{site}/a.zip")));
    browser.until_stage(Stage::Done);
    assert_eq!(browser.addresses().len(), 1);
    assert!(browser.app.tabs.current().loaded.is_none());
    assert_eq!(browser.notices(), 0);
}

#[test]
fn a_download_does_not_need_its_tab() {
    let (dir, site) = (TempDir::new(), files());
    let (file, next) = slow_file();
    let mut browser = Browser::with_folder(&dir, Some(&format!("{site}/page")));
    browser.press(CTRL, "t");
    browser.go(&format!("{site}/other"));
    browser.go(&file);
    browser.until(|info| info.received == 4);
    // So few bytes are no news for the window, so it is told here.
    let id = browser.app.download_infos()[0].0;
    browser.app.event(Event::Download(News::Changed(id)));
    let view = browser.app.downloads_view().unwrap();
    assert_eq!(view.progress, Some(0.5));
    browser.picture("downloads-running.png");
    browser.press(ModifiersState::empty(), "Escape");
    browser.press(CTRL, "w");
    assert_eq!(browser.addresses().len(), 1);
    next.send(()).unwrap();
    let info = browser.until_stage(Stage::Done);
    assert_eq!(std::fs::read(info.path).unwrap(), b"PK..more");
}

#[test]
fn an_unfinished_download_waits_after_a_restart() {
    let dir = TempDir::new();
    let (file, _next) = slow_file();
    let mut browser = Browser::with_folder(&dir, Some(&file));
    browser.until(|info| info.received == 4);
    browser.close();
    let mut browser = Browser::start(dir.path(), None);
    let info = &browser.infos()[0];
    assert_eq!(info.stage, Stage::Paused);
    // Nothing is loaded before the person wants it, and the button is not in the way.
    assert!(browser.app.downloads_view().is_none());
    browser.press(CTRL, "j");
    assert_eq!(browser.address(), "fang://downloads");
    assert!(browser.find(strings().resume).is_some());
    browser.picture("downloads-paused.png");
    browser.act_on_first(Act::Cancel);
    let files = || std::fs::read_dir(dir.path().join("files")).unwrap().count();
    browser.until(|info| info.stage == Stage::Canceled && files() == 0);
}

#[test]
fn the_page_searches_and_clears_the_list() {
    let (dir, site) = (TempDir::new(), files());
    let text = strings();
    let mut browser = Browser::with_folder(&dir, None);
    for path in ["/a.zip", "/note", "/setup.exe"] {
        browser.go(&format!("{site}{path}"));
        browser.until(|info| info.url.path() == path && !info.busy);
        browser.press(ModifiersState::empty(), "Escape");
    }
    browser.press(CTRL, "j");
    assert_eq!(browser.app.download_lines().len(), 3);
    assert!(browser.find(text.keep).is_some());
    browser.picture("downloads-page.png");
    browser.type_text("NOT.H");
    assert!(browser.find(text.keep).is_none());
    assert!(browser.find(text.show_in_folder).is_some());
    browser.type_text("x");
    assert!(browser.find(text.nothing_found).is_some());
    browser.press(CTRL, "a");
    browser.press(ModifiersState::empty(), "Delete");

    // The file with a question is not finished, so it stays.
    browser.click_on(text.clear_list);
    assert_eq!(browser.infos().len(), 1);
    assert!(dir.path().join("files/a.zip").exists(), "files stay");
    browser.click_on(text.keep);
    let info = browser.until_stage(Stage::Done);
    assert_eq!(info.name(), "setup.exe");
    // A file that was deleted by hand cannot be opened.
    std::fs::remove_file(&info.path).unwrap();
    browser.press(ModifiersState::empty(), "F5");
    browser.press(CTRL, "j");
    assert!(browser.app.download_lines()[0].ends_with(text.file_gone));
    browser.close();
    assert_eq!(store(&dir).downloads().unwrap().len(), 1);
}

#[test]
fn the_person_chooses_the_place() {
    let (dir, site) = (TempDir::new(), files());
    let mut browser = Browser::with_folder(&dir, None);
    let settings = Settings {
        ask_place: true,
        ..browser.app.settings
    };
    browser.app.act(Action::Set(settings));
    for keep in [true, false] {
        browser.go(&format!("{site}/a.zip"));
        // There is no window, so nobody opens a dialog.
        browser.until(|info| info.choosing && !info.busy);
        let id = browser.app.download_infos()[0].0;
        let place = dir.path().join("mine.zip");
        browser.app.place_chosen(id, keep.then(|| place.clone()));
        browser.until_stage(Stage::Done);
        assert_eq!(browser.infos().len(), 1);
        assert_eq!(std::fs::read(place).unwrap(), b"PK..");
    }
}

#[test]
fn never_sends_a_form_again() {
    let (dir, site) = (TempDir::new(), files());
    let mut browser = Browser::with_folder(&dir, Some(&format!("{site}/post")));
    browser.press(ModifiersState::empty(), "Tab");
    browser.type_text("1");
    browser.press(ModifiersState::empty(), "Enter");
    let info = browser.until_stage(Stage::Done);
    assert_eq!(std::fs::read(&info.path).unwrap(), b"POST");
    assert!(!info.can_retry());
    browser.close();
    assert!(store(&dir).downloads().unwrap()[0].once);
}

#[test]
fn shields_apply_to_downloads() {
    if !alone() {
        return;
    }
    let (dir, site) = (TempDir::new(), files());
    let mut browser = Browser::with_folder(&dir, Some(&format!("{site}/page")));
    let count = |browser: &Browser| browser.app.shields_view().unwrap().count;
    Loader::shared()
        .shields()
        .load(["/a.zip\n".to_owned()])
        .unwrap();
    super::shields::block_more(&mut browser);
    browser.settle();
    let before = count(&browser);
    let url = Url::parse(&format!("{site}/a.zip")).unwrap();
    browser.app.save_link(url, None, true, false);
    let info = browser.until(|info| !info.busy && info.stage != Stage::Running);
    assert_eq!(info.stage, Stage::Failed(crate::downloads::Reason::Blocked));
    assert_eq!(count(&browser), before + 1);
}

/// `Starter` is what a page gets: it must follow the settings of this moment.
#[test]
fn uses_the_chosen_folder() {
    let dir = TempDir::new();
    let mut browser = Browser::start(dir.path(), None);
    browser.app.set_download_folder(&dir.path().join("Ü"));
    let Starter { folder, ask, .. } = browser.app.starter();
    assert_eq!((folder, ask), (dir.path().join("Ü"), false));
    browser.close();
    let browser = Browser::start(dir.path(), None);
    assert_eq!(browser.app.starter().folder, dir.path().join("Ü"));
}

/// Names in the folder for downloads.
fn in_folder(dir: &TempDir) -> Vec<String> {
    let files = std::fs::read_dir(dir.path().join("files"));
    let names = files
        .into_iter()
        .flatten()
        .map(|file| file.unwrap().file_name());
    let mut names: Vec<_> = names.map(|name| name.into_string().unwrap()).collect();
    names.sort();
    names
}

#[test]
fn a_private_window_leaves_only_complete_files() {
    let _guard = SHARED.lock();
    let since = std::time::SystemTime::now() - Duration::from_secs(2);
    let (dir, text) = (TempDir::new(), strings());
    let site = serve_all(|asked| match &*asked.path {
        "/adres-gizli-93" => {
            let head = "200 OK\r\nContent-Type: application/zip\r\n\
                        Content-Disposition: attachment; filename=done.zip";
            (head.into(), "PK..".into())
        }
        "/setup.exe" => (FILE.into(), "MZ".into()),
        _ => (
            "200 OK\r\nContent-Type: text/html".into(),
            "<title>baslik-gizli-93</title><a href=/adres-gizli-93>file</a>".into(),
        ),
    });
    let folder = dir.path().join("files");
    Browser::with_folder(&dir, None).close();
    // It takes the folder from the profile.
    let mut browser = Browser::start_private(dir.path());
    assert_eq!(browser.app.download_folder(), folder);
    browser.go(&format!("{site}/sayfa"));
    browser.click_link("adres-gizli-93");
    let info = browser.until_stage(Stage::Done);
    assert_eq!(info.source.unwrap().path(), "/sayfa");
    assert_eq!(browser.app.lost_downloads(), 0);

    // One that runs, and one that waits for an answer.
    let (slow, _next) = slow_file();
    browser.go(&slow);
    browser.until(|info| info.received == 4);
    browser.press(ModifiersState::empty(), "Escape");
    browser.go(&format!("{site}/setup.exe"));
    browser.until_stage(Stage::Asks);
    browser.press(ModifiersState::empty(), "Escape");
    assert_eq!(in_folder(&dir).len(), 3);
    // The window asks before it deletes them, also when its last tab closes.
    let question = text.unfinished_downloads.replace("{}", "2");
    while browser.addresses().len() > 1 {
        browser.press(CTRL, "w");
    }
    browser.press(CTRL, "w");
    assert!(browser.find(&question).is_some() && !browser.app.quit);
    browser.picture("private-downloads.png");
    browser.press(ModifiersState::empty(), "Escape");
    assert!(browser.find(&question).is_none() && !browser.app.quit);
    browser.app.ask_to_quit();
    browser.click_on(text.close);
    assert!(browser.app.quit);
    browser.close();

    assert_eq!(in_folder(&dir), ["done.zip"]);
    let mark = folder.join("done.zip:Zone.Identifier");
    let mark = std::fs::read_to_string(mark).unwrap();
    assert!(mark.contains("ZoneId=3") && !mark.contains("127.0.0.1"));
    let words = ["-gizli-93", "done.zip", "setup.exe", "slow.zip"];
    let found = crate::test::traces(&[dir.path()], since, &words);
    assert!(found.is_empty(), "{found:?}");
    assert!(store(&dir).downloads().unwrap().is_empty());
}

#[test]
fn a_file_allowed_in_the_last_moment_stays() {
    let _guard = SHARED.lock();
    let (dir, site) = (TempDir::new(), files());
    Browser::with_folder(&dir, None).close();
    let mut browser = Browser::start_private(dir.path());
    browser.go(&format!("{site}/setup.exe"));
    browser.until_stage(Stage::Asks);
    browser.act_on_first(Act::Keep);
    browser.close();
    assert_eq!(in_folder(&dir), ["setup.exe"]);
}

#[test]
fn a_normal_window_keeps_unfinished_files_unless_it_forgets_them() {
    let _guard = SHARED.lock();
    for clear in [false, true] {
        let dir = TempDir::new();
        let (file, _next) = slow_file();
        let mut browser = Browser::with_folder(&dir, Some(&file));
        browser.until(|info| info.received == 4);
        browser.app.set(Settings {
            clear_on_exit: clear,
            ..browser.app.settings
        });
        browser.app.ask_to_quit();
        assert_eq!(browser.app.quit, !clear, "only a loss is worth a question");
        browser.close();
        assert_eq!(in_folder(&dir).len(), usize::from(!clear));
    }
}

#[test]
fn both_windows_use_the_same_folder() {
    let _guard = SHARED.lock();
    let dir = TempDir::new();
    let mut normal = Browser::with_folder(&dir, None);
    normal.settle();
    let mut private = Browser::start_private(dir.path());
    let other = dir.path().join("other");
    private.app.set_download_folder(&other);
    private.settle();
    normal.app.focused();
    normal.settle();
    assert_eq!(normal.app.download_folder(), other);
}
