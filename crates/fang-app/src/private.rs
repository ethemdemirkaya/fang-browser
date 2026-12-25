//! What makes a private window private outside of its own memory.
//!
//! A private window is a second browser process. It never sees the cookies, files, connections
//! and history of the other one, because it never loads them, and everything it learns is only
//! in its memory. So nothing has to be deleted at the end, and a crash leaves nothing either.
//! What Windows writes down about programs is not in our hands, but some of it can be avoided.

use fang_net::Url;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Diagnostics::Debug::{
    SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode,
};
use windows_sys::Win32::System::ErrorReporting::{WER_FAULT_REPORTING_FLAG_NOHEAP, WerSetFlags};

/// In place of an address: it comes through the standard input. Other programs can read the
/// command line of a process, and Windows can be set to write it down.
pub const HIDDEN: &str = "-";
/// Longer than any address that is opened.
const MAX_ADDRESS: u64 = 64 << 10;

const IS_PRIVATE: i32 = 31;

// Missing in `windows-sys`.
#[link(name = "msctf", kind = "raw-dylib")]
unsafe extern "system" {
    fn SetInputScope(window: HWND, scope: i32) -> i32;
}

fn arguments(dir: Option<&Path>, sandboxed: bool, hidden: bool) -> Vec<OsString> {
    let mut arguments: Vec<OsString> = Vec::new();
    if !sandboxed {
        arguments.push("--no-sandbox".into());
    }
    if let Some(dir) = dir {
        arguments.extend(["--profile-dir".into(), dir.into()]);
    }
    arguments.push("--private".into());
    if hidden {
        arguments.push(HIDDEN.into());
    }
    arguments
}

/// Opens a private window, or a tab in the one that is open. `dir` is the folder of the profile.
pub fn start(dir: Option<&Path>, url: Option<&Url>) -> io::Result<()> {
    // Tests must not start themselves again.
    if cfg!(test) {
        return Err(io::Error::other("not in tests"));
    }
    let mut child = Command::new(std::env::current_exe()?)
        .args(arguments(dir, crate::page::is_sandboxed(), url.is_some()))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // The pipe is closed at the end, which tells that the address is complete.
    if let (Some(mut pipe), Some(url)) = (child.stdin.take(), url) {
        pipe.write_all(url.as_str().as_bytes())?;
    }
    Ok(())
}

/// The address from [`start`].
pub fn hidden_address() -> io::Result<String> {
    let mut address = String::new();
    io::stdin().take(MAX_ADDRESS).read_to_string(&mut address)?;
    Ok(address)
}

/// After a crash, Windows would save parts of the memory to a file and maybe send it to
/// Microsoft. The page processes inherit the first setting.
pub fn avoid_crash_reports() {
    // SAFETY: both only change settings of this process.
    unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
        WerSetFlags(WER_FAULT_REPORTING_FLAG_NOHEAP);
    }
}

/// Tells Windows that this is a private window. Keyboards then learn no words from it, and
/// Recall takes no pictures of it.
pub fn mark(window: HWND) {
    // SAFETY: a wrong handle only gives an error, and without this the window works too.
    unsafe {
        SetInputScope(window, IS_PRIVATE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_address_is_in_the_command_line() {
        let dir = Path::new("C:/a b");
        assert_eq!(arguments(None, true, false), ["--private"]);
        assert_eq!(
            arguments(Some(dir), false, true),
            ["--no-sandbox", "--profile-dir", "C:/a b", "--private", "-"]
        );
    }
}
