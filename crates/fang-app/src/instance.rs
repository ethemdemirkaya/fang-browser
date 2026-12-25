//! Only one process may use a profile. A second start hands its address to the first one.
//!
//! The first process keeps `fang.lock` open, which nobody else can then write to. Windows closes
//! it even after a crash. The file contains the name of a pipe that takes addresses. The name is
//! random, and the file is as private as the profile, so another user can neither guess the pipe
//! nor put a false one in its place.
//!
//! The private window has a file of its own, `private.lock`, which Windows deletes with the
//! process. So a private start never ends up in the normal window, nor the other way round.

use fang_net::Url;
use std::collections::hash_map::RandomState;
use std::fs::{self, File, OpenOptions};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, ErrorKind, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::Path;
use std::ptr::null_mut;
use std::time::Duration;
use windows_sys::Win32::Foundation::{
    ERROR_NO_DATA, ERROR_PIPE_CONNECTED, ERROR_SHARING_VIOLATION, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, PIPE_ACCESS_INBOUND, SECURITY_IDENTIFICATION,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};

/// Which window an address is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Normal,
    Private,
}

impl Kind {
    fn file(self) -> &'static str {
        match self {
            Self::Normal => "fang.lock",
            Self::Private => "private.lock",
        }
    }
}

/// Longer addresses are cut, and then refused as invalid or opened short.
const MAX_ADDRESS: u64 = 64 << 10;
/// How long to wait for a process that is just closing.
const TRIES: u32 = 50;
const PAUSE: Duration = Duration::from_millis(100);

/// The right to use a profile, until it is dropped.
pub struct Lock {
    _file: File,
    pipe: String,
}

pub enum Claim {
    Ours(Lock),
    /// Another process has the profile and has taken the address.
    HandedOver,
    /// Another process has the profile but does not answer.
    Busy,
}

/// Takes the profile in `dir`, or else gives `address` to the process that has it.
pub fn claim(dir: &Path, kind: Kind, address: &str) -> io::Result<Claim> {
    claim_within(dir, kind, address, TRIES)
}

fn claim_within(dir: &Path, kind: Kind, address: &str, tries: u32) -> io::Result<Claim> {
    fs::create_dir_all(dir)?;
    for _ in 0..tries {
        if let Some(lock) = lock(dir, kind)? {
            return Ok(Claim::Ours(lock));
        }
        if hand_over(dir, kind, address).is_ok() {
            return Ok(Claim::HandedOver);
        }
        std::thread::sleep(PAUSE);
    }
    Ok(Claim::Busy)
}

/// `None` if another process has it.
pub fn lock(dir: &Path, kind: Kind) -> io::Result<Option<Lock>> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    options.share_mode(FILE_SHARE_READ);
    if kind == Kind::Private {
        options.custom_flags(FILE_FLAG_DELETE_ON_CLOSE);
    }
    let file = options.open(dir.join(kind.file()));
    let mut file = match file {
        Ok(file) => file,
        Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => {
            return Ok(None);
        }
        // Somebody still reads the file of a private window that is gone.
        Err(error) if kind == Kind::Private && error.kind() == ErrorKind::PermissionDenied => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    // The standard library seeds this from the random numbers of the system.
    let random = || RandomState::new().build_hasher().finish();
    let pipe = format!(r"\\.\pipe\fang-{:016x}{:016x}", random(), random());
    file.write_all(pipe.as_bytes())?;
    Ok(Some(Lock { _file: file, pipe }))
}

fn hand_over(dir: &Path, kind: Kind, address: &str) -> io::Result<()> {
    let mut name = String::new();
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(dir.join(kind.file()))?
        .read_to_string(&mut name)?;
    if !name.starts_with(r"\\.\pipe\fang-") {
        return Err(io::Error::other("not a pipe"));
    }
    // The other end may know who we are, but not act in our name.
    let mut pipe = OpenOptions::new()
        .write(true)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(name)?;
    pipe.write_all(address.as_bytes())
}

impl Lock {
    /// Calls `open` for every later start, with its address if it had one. Uses a thread that
    /// sleeps until then.
    pub fn listen(&self, open: impl Fn(Option<Url>) + Send + 'static) -> io::Result<()> {
        let mut pipe = create_pipe(&self.pipe)?;
        std::thread::Builder::new()
            .stack_size(64 << 10)
            .spawn(move || {
                while let Ok(text) = receive(&mut pipe) {
                    if text.is_empty() {
                        open(None);
                    } else if let Some(url) = web_address(&text) {
                        open(Some(url));
                    }
                }
            })?;
        Ok(())
    }
}

/// Other programs may only open web pages, never a page of the browser itself.
pub fn web_address(text: &str) -> Option<Url> {
    // Text without a scheme is completed, but "fang://history" must not become a host "fang".
    let scheme = text.trim().split_once("://").map(|(scheme, _)| scheme);
    let web = scheme.is_none_or(|scheme| {
        scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")
    });
    let url = web.then(|| fang_net::parse_address(text).ok())?;
    url.filter(crate::tabs::is_web)
}

/// A pipe that can only be read here. Without a security descriptor Windows lets only this
/// user, administrators and the system write to it.
fn create_pipe(name: &str) -> io::Result<File> {
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: the name ends with a zero, and a null security descriptor is allowed.
    let handle = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            0,
            4096,
            0,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle is valid and nobody else owns it.
    Ok(unsafe { File::from_raw_handle(handle) })
}

/// Waits for the next process that connects and returns what it sends.
fn receive(pipe: &mut File) -> io::Result<String> {
    let handle = pipe.as_raw_handle();
    // SAFETY: the handle is an open pipe, and it is not used for overlapped calls.
    let connected = unsafe { ConnectNamedPipe(handle, null_mut()) };
    if connected == 0 {
        let error = io::Error::last_os_error();
        // A quick client connected, or even wrote and left, before the call.
        let early = [ERROR_PIPE_CONNECTED, ERROR_NO_DATA].map(|code| Some(code as i32));
        if !early.contains(&error.raw_os_error()) {
            return Err(error);
        }
    }
    let mut bytes = Vec::new();
    // A client that breaks off has sent nothing useful, but the next one may.
    let read = pipe.take(MAX_ADDRESS).read_to_end(&mut bytes);
    // SAFETY: the handle is an open pipe.
    unsafe { DisconnectNamedPipe(handle) };
    Ok(match read {
        Ok(_) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) => "?".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test::TempDir;
    use std::sync::mpsc;

    #[test]
    fn hands_addresses_to_the_first_process() {
        let dir = TempDir::new();
        let Claim::Ours(first) = claim(dir.path(), Kind::Normal, "").unwrap() else {
            panic!("the profile is free");
        };
        let (send, received) = mpsc::channel();
        first
            .listen(move |url| send.send(url.map(String::from)).unwrap())
            .unwrap();
        for address in ["https://a.test/ışık", "", "fang://history", "b.test"] {
            assert!(matches!(
                claim(dir.path(), Kind::Normal, address).unwrap(),
                Claim::HandedOver
            ));
        }
        let next = || received.recv_timeout(Duration::from_secs(5)).unwrap();
        let first_address = next().unwrap();
        assert!(first_address.starts_with("https://a.test/"));
        assert_eq!(next(), None);
        // The page of the browser itself was refused.
        assert_eq!(next().as_deref(), Some("https://b.test/"));
    }

    #[test]
    fn a_silent_owner_keeps_the_profile() {
        let dir = TempDir::new();
        let Ok(Claim::Ours(first)) = claim(dir.path(), Kind::Normal, "") else {
            panic!("the profile is free");
        };
        assert!(matches!(
            claim_within(dir.path(), Kind::Normal, "", 2).unwrap(),
            Claim::Busy
        ));
        drop(first);
        assert!(matches!(
            claim(dir.path(), Kind::Normal, "").unwrap(),
            Claim::Ours(_)
        ));
    }

    #[test]
    fn a_private_window_is_found_apart_and_leaves_no_file() {
        let dir = TempDir::new();
        let file = dir.path().join("private.lock");
        let Ok(Claim::Ours(normal)) = claim(dir.path(), Kind::Normal, "") else {
            panic!("the profile is free");
        };
        for _ in 0..2 {
            let Ok(Claim::Ours(private)) = claim(dir.path(), Kind::Private, "") else {
                panic!("there is no private window yet");
            };
            let (send, received) = mpsc::channel();
            private
                .listen(move |url| send.send(url.map(String::from)).unwrap())
                .unwrap();
            let second = claim(dir.path(), Kind::Private, "secret.test").unwrap();
            assert!(matches!(second, Claim::HandedOver));
            let address = received.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(address.as_deref(), Some("https://secret.test/"));
            assert!(file.exists());
            // The same happens when the process ends in any other way.
            drop(private);
            assert!(!file.exists());
        }
        drop(normal);
        assert!(dir.path().join("fang.lock").exists());
    }

    #[test]
    fn other_programs_cannot_open_own_pages() {
        for text in ["fang://history", " FANG://settings", "file:///C:/x", ""] {
            assert_eq!(web_address(text), None, "{text}");
        }
        for text in ["a.test/x", "HTTP://a.test/?y=fang://history"] {
            assert!(web_address(text).is_some(), "{text}");
        }
    }
}
