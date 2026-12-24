//! What Windows does with downloaded files: it knows their folder, shows them and opens them.
//! Only a click of the person leads here. Tests never do any of it.

use std::path::{Path, PathBuf};

/// The folder that Windows keeps for downloads.
#[cfg(not(test))]
pub fn standard_folder() -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath};
    let mut text = std::ptr::null_mut();
    // SAFETY: the pointer is written before the call returns. Without an error it leads to
    // text that ends with a zero, and it has to be freed in both cases.
    let folder = unsafe {
        let result = SHGetKnownFolderPath(&FOLDERID_Downloads, 0, std::ptr::null_mut(), &mut text);
        let found = (result == 0 && !text.is_null()).then(|| {
            let length = (0..).take_while(|at| *text.add(*at) != 0).count();
            let text = std::slice::from_raw_parts(text, length);
            PathBuf::from(std::ffi::OsString::from_wide(text))
        });
        CoTaskMemFree(text.cast());
        found
    };
    folder.unwrap_or_else(|| {
        let home = std::env::var_os("USERPROFILE").map_or_else(std::env::temp_dir, PathBuf::from);
        home.join("Downloads")
    })
}

#[cfg(test)]
pub fn standard_folder() -> PathBuf {
    let name = format!("fang-app-test-{}-downloads", std::process::id());
    std::env::temp_dir().join(name)
}

/// Opens the folder of a file and marks it there.
pub fn show(path: &Path) {
    use std::os::windows::process::CommandExt;
    if cfg!(test) {
        return;
    }
    let windows = std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into());
    let mut explorer = std::process::Command::new(Path::new(&windows).join("explorer.exe"));
    if path.is_dir() {
        explorer.arg(path);
    } else {
        // Names of files cannot have quotes, so nothing can get out of these.
        explorer.raw_arg(format!("/select,\"{}\"", path.display()));
    }
    let _ = explorer.spawn();
}

/// Opens a file with its program. Windows warns about programs from the web by itself, because
/// of the mark that every downloaded file has.
#[cfg(not(test))]
pub fn open(path: &Path) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let file: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let nothing = std::ptr::null();
    // SAFETY: the path ends with a zero and lives longer than the call.
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            nothing,
            file.as_ptr(),
            nothing,
            nothing,
            SW_SHOWNORMAL,
        );
    }
}

#[cfg(test)]
pub fn open(_: &Path) {}
