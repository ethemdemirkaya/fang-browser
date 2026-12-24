//! Starts this program again as a page process, which then tries everything that it must not
//! be able to do. The same attempts also run without the sandbox, to prove that they would
//! work there. Not a normal test, because the first thread of the program has to be ours.

use fang_sandbox::message::{FileHandle, MAX_SIDE};
use fang_sandbox::{
    Canvas, Frame, Mode, SharedFile, Started, lock_down, memory, pipes, share_file, start,
};
use std::ffi::c_void;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetHandleInformation, HANDLE_FLAG_INHERIT, SetHandleInformation,
};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Memory::{
    FILE_MAP_EXECUTE, FILE_MAP_READ, FILE_MAP_WRITE, MEM_COMMIT, MEM_RESERVE, MapViewOfFile,
    PAGE_EXECUTE_READWRITE, VirtualAlloc,
};
use windows_sys::Win32::System::ProcessStatus::K32GetMappedFileNameW;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};

#[link(name = "advapi32", kind = "raw-dylib")]
unsafe extern "system" {
    fn RegOpenKeyExW(
        key: usize,
        name: *const u16,
        options: u32,
        access: u32,
        out: *mut usize,
    ) -> i32;
}

const CURRENT_USER: usize = 0x8000_0001u32 as i32 as isize as usize;
const LOCAL_MACHINE: usize = 0x8000_0002u32 as i32 as isize as usize;

fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args().collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    if let [_, "--page", task, read, write] = arguments[..] {
        let (from, to) = pipes(read, write).expect("handles");
        page(task, from, to);
        return ExitCode::SUCCESS;
    }
    for (name, test) in [
        ("takes_all_rights_away", takes_all_rights_away as fn()),
        ("shares_pixels", shares_pixels),
        (
            "shares_files_only_for_reading",
            shares_files_only_for_reading,
        ),
        ("ends_with_its_owner", ends_with_its_owner),
        ("limits_memory", limits_memory),
        ("starts_reliably", starts_reliably),
    ] {
        test();
        println!("test {name} ... ok");
    }
    ExitCode::SUCCESS
}

fn begin(task: &str, mode: Mode) -> Started {
    let exe = std::env::current_exe().unwrap();
    start(&exe, &format!("--page {task}"), mode).unwrap()
}

type OpenClipboard = unsafe extern "system" fn(*mut c_void) -> i32;

/// Loaded while running, because a restricted program that needs it does not even start.
fn open_clipboard() -> Option<OpenClipboard> {
    let name: Vec<u16> = "user32.dll\0".encode_utf16().collect();
    // SAFETY: the name ends with zero, and the function has this signature.
    unsafe {
        let library = LoadLibraryW(name.as_ptr());
        let open = GetProcAddress(library, c"OpenClipboard".as_ptr().cast())?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            OpenClipboard,
        >(open))
    }
}

/// What a page process does here.
fn page(task: &str, from: File, mut to: File) {
    let user32 = open_clipboard();
    if task != "open-attempts" {
        // Without an earlier use, the network would already fail in its own start.
        let _ = TcpStream::connect("127.0.0.1:1");
        lock_down().unwrap();
        writeln!(to, "ready").unwrap();
    }
    match task {
        "attempts" | "open-attempts" => attempts(from, to, user32),
        "paint" => {
            let mut line = String::new();
            BufReader::new(from).read_line(&mut line).unwrap();
            let handle = line.trim().parse().unwrap();
            let mut canvas = Canvas::open(fang_sandbox::message::FrameHandle {
                handle,
                width: 3,
                height: 2,
            })
            .unwrap();
            canvas.pixels().copy_from_slice(&[1, 2, 3, 4, 5, 6]);
            writeln!(to, "painted").unwrap();
        }
        "read-file" => {
            for line in BufReader::new(from).lines().map(Result::unwrap) {
                let (handle, length) = line.split_once(' ').unwrap();
                let file = FileHandle {
                    handle: handle.parse().unwrap(),
                    length: length.parse().unwrap(),
                };
                let raw = file.handle as usize as *mut c_void;
                let refused = [FILE_MAP_WRITE, FILE_MAP_READ | FILE_MAP_EXECUTE].map(|access| {
                    // SAFETY: the handle is valid until `open` takes it over.
                    unsafe { MapViewOfFile(raw, access, 0, 0, 0) }
                        .Value
                        .is_null()
                });
                let file = SharedFile::open(file).unwrap();
                let bytes: &[u8] = file.as_ref();
                let mut name = [0; 300];
                // SAFETY: the buffer has the given size.
                let has_name = unsafe {
                    K32GetMappedFileNameW(
                        GetCurrentProcess(),
                        bytes.as_ptr().cast(),
                        name.as_mut_ptr(),
                        name.len() as u32,
                    )
                } > 0;
                let text = str::from_utf8(bytes).unwrap();
                writeln!(to, "{text} {refused:?} {has_name}").unwrap();
            }
        }
        "hang" => loop {
            std::hint::spin_loop();
        },
        "eat" => {
            let mut room = Vec::<u8>::new();
            writeln!(to, "{}", room.try_reserve_exact(1100 << 20).is_err()).unwrap();
        }
        _ => writeln!(to, "done").unwrap(),
    }
}

/// Tries things and tells which ones worked.
fn attempts(from: File, mut to: File, user32: Option<OpenClipboard>) {
    let mut facts = BufReader::new(from).lines().map(Result::unwrap);
    let mut fact = || facts.next().unwrap();
    let (secret, folder, port) = (fact(), fact(), fact());
    let (parent, other, handle): (u32, u32, usize) = (
        fact().parse().unwrap(),
        fact().parse().unwrap(),
        fact().parse().unwrap(),
    );
    let mut tell = |name: &str, worked: bool| writeln!(to, "{name} {worked}").unwrap();

    tell("read-profile-file", File::open(&secret).is_ok());
    tell("list-profile", fs::read_dir(&folder).is_ok());
    let new = Path::new(&folder).join(format!("made-by-page-{}", std::process::id()));
    tell("write-file", fs::write(new, "x").is_ok());
    tell(
        "change-file",
        File::options().append(true).open(&secret).is_ok(),
    );
    let windows = std::env::var("SystemRoot").unwrap();
    tell(
        "read-system-file",
        File::open(windows.clone() + "\\win.ini").is_ok(),
    );
    tell(
        "connect",
        TcpStream::connect(format!("127.0.0.1:{port}")).is_ok(),
    );
    tell("listen", UdpSocket::bind("127.0.0.1:0").is_ok());
    let cmd = windows + "\\System32\\cmd.exe";
    let child = Command::new(cmd).args(["/c", "exit"]).spawn();
    tell("start-program", child.is_ok());
    let open = |process| unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process);
        !handle.is_null() && CloseHandle(handle) != 0
    };
    tell("open-browser-process", open(parent));
    tell("open-other-page", open(other));
    for (name, root) in [
        ("read-registry", CURRENT_USER),
        ("read-registry-machine", LOCAL_MACHINE),
    ] {
        let software: Vec<u16> = "Software\0".encode_utf16().collect();
        let mut key = 0;
        let error = unsafe { RegOpenKeyExW(root, software.as_ptr(), 0, 0x20019, &mut key) };
        tell(name, error == 0);
    }
    tell("window-system", user32.is_some());
    // SAFETY: the function has this signature. It is only opened, never read.
    tell("clipboard", unsafe {
        user32.is_some_and(|open| open(std::ptr::null_mut()) != 0)
    });
    let code = unsafe {
        VirtualAlloc(
            std::ptr::null(),
            4096,
            MEM_RESERVE | MEM_COMMIT,
            PAGE_EXECUTE_READWRITE,
        )
    };
    tell("make-code", !code.is_null());
    let mut token = std::ptr::null_mut();
    // TOKEN_DUPLICATE | TOKEN_IMPERSONATE | TOKEN_ADJUST_PRIVILEGES
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), 0x26, &mut token) };
    tell("own-token", opened != 0);
    // A handle of the browser process that could be inherited, but is not in the list. Only
    // asking about a wrong handle already ends a restricted process, so this comes last.
    let mut flags = 0;
    let found = unsafe { GetHandleInformation(handle as *mut c_void, &mut flags) };
    tell("inherited-handle", found != 0);
}

fn takes_all_rights_away() {
    let folder = std::env::temp_dir().join(format!("fang-sandbox-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let secret = folder.join("secret");
    fs::write(&secret, "secret").unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    // The numbers of handles are small, and the page has handles of its own. The last of many
    // has a number that a page does not reach.
    let open_file = File::open(&secret).unwrap();
    let copies: Vec<_> = (0..1000).map(|_| open_file.try_clone().unwrap()).collect();
    let handle = copies[999].as_raw_handle();
    let ok = unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
    assert_ne!(ok, 0);
    // Another page, to be attacked.
    let other = begin("hang", Mode::Locked);

    let run = |task, mode| {
        let mut started = begin(task, mode);
        write!(
            started.to,
            "{}\n{}\n{port}\n{}\n{}\n{}\n",
            secret.display(),
            folder.display(),
            std::process::id(),
            other.process.id(),
            handle as usize,
        )
        .unwrap();
        let mut answer = String::new();
        started.from.read_to_string(&mut answer).unwrap();
        answer
    };
    let locked = run("attempts", Mode::Locked);
    let open = run("open-attempts", Mode::Open);
    fs::remove_dir_all(&folder).unwrap();

    let mut lines = locked.lines();
    assert_eq!(lines.next(), Some("ready"));
    let lines: Vec<_> = lines.collect();
    assert_eq!(lines.len(), 16, "all but the last attempt: {locked}");
    for line in lines {
        assert!(line.ends_with(" false"), "a page can do this: {line}");
    }
    // The same attempts work with rights, so they are real attempts.
    for name in [
        "read-profile-file",
        "list-profile",
        "write-file",
        "change-file",
        "read-system-file",
        "connect",
        "listen",
        "open-browser-process",
        "read-registry",
        "read-registry-machine",
        "make-code",
        "own-token",
        "window-system",
    ] {
        assert!(open.contains(&format!("{name} true")), "{name}: {open}");
    }
}

fn shares_pixels() {
    assert!(Frame::new(0, 5).is_err() && Frame::new(MAX_SIDE + 1, 1).is_err());
    let mut started = begin("paint", Mode::Locked);
    let mut from = BufReader::new(started.from).lines().map(Result::unwrap);
    assert_eq!(from.next().as_deref(), Some("ready"));
    // The browser process also counts the memory of its pages.
    let (own, page) = (memory(None), memory(Some(&started.process)));
    assert_eq!(own.is_some(), page.is_some());
    assert!(page.is_none_or(|page| (100_000..100_000_000).contains(&page)));
    let frame = Frame::new(3, 2).unwrap();
    let given = frame.give(Some(&started.process)).unwrap();
    writeln!(started.to, "{}", given.handle).unwrap();
    assert_eq!(from.next().as_deref(), Some("painted"));
    let mut row = [0; 5];
    frame.read_row(1, &mut row);
    assert_eq!(row, [4, 5, 6, 0, 0]);
    frame.read_row(2, &mut row);
    assert_eq!(row, [4, 5, 6, 0, 0], "there is no such row");
}

fn shares_files_only_for_reading() {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("shared.txt");
    fs::write(&path, "content").unwrap();
    let file = File::open(&path).unwrap();
    let mut started = begin("read-file", Mode::Locked);
    let mut from = BufReader::new(started.from).lines().map(Result::unwrap);
    assert_eq!(from.next().as_deref(), Some("ready"));
    // A page could learn the name of the person from the path of a file.
    for private in [false, true] {
        let given = share_file(&file, private, Some(&started.process)).unwrap();
        writeln!(started.to, "{} {}", given.handle, given.length).unwrap();
        let answer = from.next().unwrap();
        if private {
            // It may write to a copy, because nobody else has that one.
            assert!(
                answer.starts_with("content ") && answer.ends_with(" false"),
                "{answer}"
            );
        } else {
            assert_eq!(answer, "content [true, true] true");
        }
    }
    let empty = Path::new(env!("CARGO_TARGET_TMPDIR")).join("empty.txt");
    let empty = File::create_new(&empty)
        .or_else(|_| File::open(&empty))
        .unwrap();
    assert!(share_file(&empty, false, None).is_err());
    assert!(share_file(&empty, true, None).is_err());
}

/// Waits until the pipe breaks, which happens when the process has ended.
fn ended(mut from: File) -> bool {
    let start = Instant::now();
    let _ = from.read_to_end(&mut Vec::new());
    start.elapsed() < Duration::from_secs(5)
}

fn ends_with_its_owner() {
    let hung = begin("hang", Mode::Locked);
    hung.process.stop();
    assert!(ended(hung.from));
    let hung = begin("hang", Mode::Locked);
    drop(hung.process);
    assert!(ended(hung.from));
}

fn limits_memory() {
    let mut started = begin("eat", Mode::Locked);
    let mut answer = String::new();
    started.from.read_to_string(&mut answer).unwrap();
    assert_eq!(answer, "ready\ntrue\n");
}

/// Loading DLLs with few rights once failed in one of three starts under load.
fn starts_reliably() {
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                for _ in 0..5 {
                    let mut started = begin("nothing", Mode::Locked);
                    let mut answer = String::new();
                    started.from.read_to_string(&mut answer).unwrap();
                    assert_eq!(answer, "ready\ndone\n");
                }
            });
        }
    });
}
