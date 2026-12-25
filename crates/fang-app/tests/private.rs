//! A real private window next to a normal one, on a desktop that nobody sees: what is left in
//! the files after it was closed, and after it was killed.
#![cfg(windows)]

#[path = "../src/test.rs"]
#[allow(dead_code)]
mod test;

use fang_store::{Store, Time, keys};
use std::path::Path;
use std::ptr::null;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use test::{TempDir, serve_all, traces};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, TRUE, WAIT_OBJECT_0};
use windows_sys::Win32::System::StationsAndDesktops::{
    CloseDesktop, CreateDesktopW, EnumDesktopWindows, HDESK,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, GetExitCodeProcess, PROCESS_INFORMATION, STARTUPINFOW, TerminateProcess,
    WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowTextW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
};

const GENERIC_ALL: u32 = 0x1000_0000;
const LONG: Duration = Duration::from_secs(60);

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Waits until `done` gives something.
fn wait_for<T>(what: &str, mut done: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + LONG;
    loop {
        if let Some(result) = done() {
            return result;
        }
        assert!(Instant::now() < end, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

struct Desktop {
    handle: HDESK,
    name: Vec<u16>,
}

impl Desktop {
    fn new() -> Self {
        let name = wide(&format!("fang-test-{}", std::process::id()));
        // SAFETY: the name ends with a zero, and everything else may be missing.
        let handle =
            unsafe { CreateDesktopW(name.as_ptr(), null(), null(), 0, GENERIC_ALL, null()) };
        assert!(!handle.is_null(), "{}", std::io::Error::last_os_error());
        Self { handle, name }
    }

    fn start(&mut self, dir: &Path, arguments: &str) -> Fang {
        let program = env!("CARGO_BIN_EXE_fang");
        let line = format!(
            "\"{program}\" --profile-dir \"{}\" {arguments}",
            dir.display()
        );
        let mut line = wide(&line);
        let start = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpDesktop: self.name.as_mut_ptr(),
            ..Default::default()
        };
        let mut process = PROCESS_INFORMATION::default();
        // SAFETY: all texts end with a zero and live until the call returns.
        let ok = unsafe {
            CreateProcessW(
                null(),
                line.as_mut_ptr(),
                null(),
                null(),
                0,
                0,
                null(),
                null(),
                &start,
                &mut process,
            )
        };
        assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
        // SAFETY: the handle is ours and not needed.
        unsafe { CloseHandle(process.hThread) };
        Fang {
            process: process.hProcess,
            id: process.dwProcessId,
        }
    }

    /// The window of a process whose title contains this text.
    fn window(&self, fang: &Fang, title: &str) -> Option<HWND> {
        struct Search<'a>(u32, &'a str, Option<HWND>);
        unsafe extern "system" fn look(window: HWND, search: LPARAM) -> i32 {
            // SAFETY: this is the search from below, which lives until the end of the call.
            let search = unsafe { &mut *(search as *mut Search) };
            let (mut id, mut text) = (0, [0; 300]);
            // SAFETY: both only write to our variables.
            let length = unsafe {
                GetWindowThreadProcessId(window, &mut id);
                GetWindowTextW(window, text.as_mut_ptr(), text.len() as i32)
            };
            let text = String::from_utf16_lossy(&text[..length as usize]);
            if id == search.0 && text.contains(search.1) {
                search.2 = Some(window);
            }
            TRUE
        }
        let mut search = Search(fang.id, title, None);
        // SAFETY: the desktop is open, and `look` gets what it expects.
        unsafe { EnumDesktopWindows(self.handle, Some(look), &raw mut search as LPARAM) };
        search.2
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        // SAFETY: nobody uses it any more.
        unsafe { CloseDesktop(self.handle) };
    }
}

struct Fang {
    process: HANDLE,
    id: u32,
}

impl Fang {
    /// Waits for the end of the process and returns its code.
    fn end(&self) -> u32 {
        let mut code = 0;
        // SAFETY: the handle is open until this is dropped.
        unsafe {
            let ended = WaitForSingleObject(self.process, LONG.as_millis() as u32);
            assert_eq!(ended, WAIT_OBJECT_0, "it does not end");
            GetExitCodeProcess(self.process, &mut code);
        }
        code
    }

    fn close(&self, window: HWND) {
        // SAFETY: this only sends a message.
        unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
        assert_eq!(self.end(), 0);
    }

    fn kill(&self) {
        // SAFETY: the handle is open, and the process is ours.
        unsafe { TerminateProcess(self.process, 9) };
        self.end();
    }
}

impl Drop for Fang {
    fn drop(&mut self) {
        // SAFETY: the process is ours. Does nothing if it has ended already.
        unsafe {
            TerminateProcess(self.process, 9);
            CloseHandle(self.process);
        }
    }
}

#[test]
fn a_private_window_leaves_nothing() {
    let since = SystemTime::now() - Duration::from_secs(2);
    let all = TempDir::new();
    let (dir, temp) = (&all.path().join("profile"), all.path().join("temp"));
    let files = all.path().join("files");
    std::fs::create_dir(&temp).unwrap();
    // The windows get a folder for temporary files that nobody else writes to.
    for name in ["TEMP", "TMP"] {
        // SAFETY: this is the only test in this program, and no other thread runs yet.
        unsafe { std::env::set_var(name, &temp) };
    }
    {
        // The lists would come from the network.
        let mut store = Store::open(dir).unwrap().store;
        let off = fang_shields::LISTS.iter();
        let off: Vec<_> = off.map(|list| format!("-{}", list.name)).collect();
        store.set_setting(&keys::LISTS, &off.join("\n")).unwrap();
        // Two tabs are closed at once at the end.
        store.set_setting(&keys::WARN_CLOSE, &false).unwrap();
        // Never the real one.
        let files = files.to_str().unwrap().to_owned();
        store.set_setting(&keys::DOWNLOAD_FOLDER, &files).unwrap();
    }
    // Every path sets a cookie of its own name. The page loads a picture that needs it.
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    let site = serve_all(move |request| {
        let (path, cookies) = (request.path.clone(), request.header("cookie").to_owned());
        seen.lock().unwrap().push((path.clone(), cookies));
        if path == "/favicon.ico" {
            return ("404 Not Found".into(), String::new());
        }
        if path == "/dosya-gizli77" {
            let head = "200 OK\r\nContent-Type: application/zip\r\n\
                        Content-Disposition: attachment; filename=saved.zip";
            return (head.into(), "PK..".into());
        }
        let name = path.trim_matches('/').replace(".png", "");
        let head = format!(
            "200 OK\r\nContent-Type: text/html\r\nSet-Cookie: k-{name}=kurabiye-{name}; Max-Age=9999"
        );
        let page = format!("<title>baslik-{name}</title><img src='/{name}.png'>govde-{name}");
        (head, page)
    });
    let cookies_of = |path: &str| {
        let asked = asked.lock().unwrap();
        let found = asked.iter().rfind(|(other, _)| other == path);
        found.map(|(_, cookies)| cookies.clone())
    };

    let mut desktop = Desktop::new();
    let normal = desktop.start(dir, &format!("{site}/acik55"));
    let window = wait_for("the normal page", || {
        desktop.window(&normal, "baslik-acik55")
    });
    wait_for("its picture", || cookies_of("/acik55.png"));

    let words = ["gizli66", "gizli77"];
    let folders = [all.path()];
    for kill in [false, true] {
        asked.lock().unwrap().clear();
        let private = desktop.start(dir, &format!("--private {site}/gizli66"));
        wait_for("the private page", || {
            desktop.window(&private, "baslik-gizli66")
        });
        let cookies = wait_for("its picture", || cookies_of("/gizli66.png"));
        assert_eq!(cookies, "k-gizli66=kurabiye-gizli66", "none of the others");

        // Another start opens a tab in the same window.
        let second = desktop.start(dir, &format!("--private {site}/gizli77"));
        assert_eq!(second.end(), 0);
        let title = "baslik-gizli77";
        let window = wait_for("the second page", || desktop.window(&private, title));
        let cookies = wait_for("its cookies", || cookies_of("/gizli77"));
        assert!(cookies.contains("kurabiye-gizli66"), "{cookies}");
        // A download leaves the file in its folder and nothing else.
        let third = desktop.start(dir, &format!("--private {site}/dosya-gizli77"));
        assert_eq!(third.end(), 0);
        let count = if kill { 2 } else { 1 };
        let saved = || -> Vec<_> {
            let names = std::fs::read_dir(&files).into_iter().flatten();
            let names = names.map(|file| file.unwrap().file_name().into_string().unwrap());
            names.filter(|name| name.ends_with(".zip")).collect()
        };
        wait_for("the file", || (saved().len() == count).then_some(()));
        assert!(dir.join("private.lock").exists());
        let found = traces(&folders, since, &words);
        assert!(found.is_empty(), "while it is open: {found:?}");

        match kill {
            true => private.kill(),
            false => private.close(window),
        }
        assert!(!dir.join("private.lock").exists());
        let found = traces(&folders, since, &words);
        assert!(found.is_empty(), "killed: {kill}, {found:?}");
        assert!(traces(&folders, since, &["saved.zip"]).is_empty());
        let left = std::fs::read_dir(&files).unwrap().count();
        assert_eq!(left, count, "nothing unfinished");
    }

    // The normal window did not learn anything either, and works as before.
    asked.lock().unwrap().clear();
    let second = desktop.start(dir, &format!("{site}/acik88"));
    assert_eq!(second.end(), 0);
    wait_for("the last page", || desktop.window(&normal, "baslik-acik88"));
    let cookies = wait_for("its cookies", || cookies_of("/acik88"));
    assert_eq!(cookies, "k-acik55=kurabiye-acik55");
    normal.close(window);
    assert!(traces(&folders, since, &words).is_empty());
    // The search finds what is really there.
    assert!(!traces(&folders, since, &["kurabiye-acik88"]).is_empty());
    let store = Store::open(dir).unwrap().store;
    assert_eq!(store.history("", 0..Time::MAX, 0, 9).unwrap().len(), 2);
    assert!(store.downloads().unwrap().is_empty());
}
