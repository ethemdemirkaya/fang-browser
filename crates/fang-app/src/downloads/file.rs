//! Downloaded files on the disk. An unfinished one has its own ending, so that nobody opens it,
//! and nothing that is already there is ever replaced.

use super::name;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_INVALID_NAME, ERROR_NOT_SUPPORTED,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, MOVEFILE_COPY_ALLOWED, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

const UNFINISHED: &str = ".fangdownload";
/// More files with the same name are a mistake.
const MAX_NUMBER: u32 = 1000;
/// Windows asks before it opens a file with this, and Office opens it without macros. It does
/// not name the site, because everybody who gets the file could read that.
const FROM_THE_WEB: &str = "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=about:internet\r\n";
/// Longer paths need a special form.
const MAX_PATH: usize = 240;

/// Where the bytes are until the file is complete.
pub fn unfinished(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(UNFINISHED);
    name.into()
}

/// A free name in the folder and its unfinished file, which is empty.
pub fn create(folder: &Path, name: &str) -> io::Result<(PathBuf, File)> {
    fs::create_dir_all(folder)?;
    for number in 0..MAX_NUMBER {
        let path = folder.join(name::numbered(name, number));
        if fs::symlink_metadata(&path).is_ok() {
            continue;
        }
        match create_at(&path) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            result => return Ok((path, result?)),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// The mark is there before the first byte.
pub fn create_at(path: &Path) -> io::Result<File> {
    let own = unfinished(path);
    let file = File::create_new(&own)?;
    if let Err(error) = mark(&own) {
        drop(file);
        let _ = fs::remove_file(own);
        return Err(error);
    }
    Ok(file)
}

/// Opens the unfinished file again, with `length` bytes that are surely right.
pub fn reopen(path: &Path, length: u64) -> io::Result<File> {
    let own = unfinished(path);
    // Something else may have taken its place.
    if !fs::symlink_metadata(&own)?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut file = OpenOptions::new().write(true).open(&own)?;
    if file.metadata()?.len() < length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    file.set_len(length)?;
    io::Seek::seek(&mut file, io::SeekFrom::End(0))?;
    mark(&own)?;
    Ok(file)
}

fn stream(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(":Zone.Identifier");
    name.into()
}

/// Notes that the file comes from the web.
fn mark(path: &Path) -> io::Result<()> {
    let result =
        File::create(stream(path)).and_then(|mut file| file.write_all(FROM_THE_WEB.as_bytes()));
    match result {
        // Disks for cameras and similar cannot store this.
        Err(error)
            if matches!(
                error.raw_os_error().map(|code| code as u32),
                Some(ERROR_INVALID_NAME | ERROR_NOT_SUPPORTED)
            ) =>
        {
            Ok(())
        }
        result => result,
    }
}

pub fn is_marked(path: &Path) -> bool {
    fs::read_to_string(stream(path)).is_ok_and(|text| text.contains("ZoneId=3"))
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Moves a file, also to another disk, but never over another one.
fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    let long = |path: &Path| -> io::Result<Vec<u16>> {
        let path = std::path::absolute(path)?;
        let text = path.as_os_str();
        if text.len() < MAX_PATH || text.to_string_lossy().starts_with(r"\\") {
            return Ok(wide(&path));
        }
        let mut long = std::ffi::OsString::from(r"\\?\");
        long.push(text);
        Ok(wide(Path::new(&long)))
    };
    let (from, to) = (long(from)?, long(to)?);
    let flags = MOVEFILE_COPY_ALLOWED | MOVEFILE_WRITE_THROUGH;
    // SAFETY: both paths end with a zero and live longer than the call.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Gives the complete file its name, or the next free one. Returns where it is now.
pub fn finish(path: &Path, wanted: &Path) -> io::Result<PathBuf> {
    finish_with(path, wanted, mark)
}

fn finish_with(
    path: &Path,
    wanted: &Path,
    mark: impl Fn(&Path) -> io::Result<()>,
) -> io::Result<PathBuf> {
    let own = unfinished(path);
    let folder = wanted.parent().unwrap_or(Path::new(""));
    let name = wanted.file_name().unwrap_or_default().to_string_lossy();
    for number in 0..MAX_NUMBER {
        let place = folder.join(name::numbered(&name, number));
        match move_new(&own, &place) {
            Err(error)
                if matches!(
                    error.raw_os_error().map(|code| code as u32),
                    Some(ERROR_ALREADY_EXISTS | ERROR_FILE_EXISTS)
                ) => {}
            // A folder with this name.
            Err(_) if place.is_dir() => {}
            result => {
                result?;
                // The mark moves with the file, but maybe not to another disk.
                if let Err(error) = mark(&place)
                    && !is_marked(&place)
                {
                    // Without it, nobody would be warned. So the file is unfinished again, or
                    // gone if not even that works.
                    if move_new(&place, &own).is_err() {
                        let _ = fs::remove_file(&place);
                    }
                    return Err(error);
                }
                return Ok(place);
            }
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

pub fn discard(path: &Path) {
    let _ = fs::remove_file(unfinished(path));
}

/// Free bytes for this person on the disk of a folder.
pub fn free_space(folder: &Path) -> Option<u64> {
    let mut free = 0;
    let folder = wide(folder);
    // SAFETY: the path ends with a zero, and the number is written before the call returns.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            folder.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test::TempDir;

    #[test]
    fn never_replaces_a_file() {
        let dir = TempDir::new();
        let folder = dir.path().join("new folder");
        let (first, mut file) = create(&folder, "a.txt").unwrap();
        file.write_all(b"one").unwrap();
        // Another download with the same name, while the first is running.
        let (second, _) = create(&folder, "a.txt").unwrap();
        assert_eq!(first, folder.join("a.txt"));
        assert_eq!(second, folder.join("a (1).txt"));
        assert!(!first.exists() && is_marked(&unfinished(&first)));
        // Somebody else takes the name before it is complete.
        fs::write(&first, "other").unwrap();
        fs::create_dir(folder.join("a (2).txt")).unwrap();
        drop(file);
        let done = finish(&first, &first).unwrap();
        assert_eq!(done, folder.join("a (1).txt"));
        assert_eq!(fs::read_to_string(&first).unwrap(), "other");
        assert_eq!(fs::read_to_string(&done).unwrap(), "one");
        assert!(is_marked(&done) && !unfinished(&first).exists());
        assert_eq!(finish(&second, &first).unwrap(), folder.join("a (3).txt"));
    }

    #[test]
    fn no_file_gets_its_name_without_the_mark() {
        let dir = TempDir::new();
        let (path, mut file) = create(dir.path(), "a.txt").unwrap();
        file.write_all(b"one").unwrap();
        drop(file);
        let own = unfinished(&path);
        let refuse = |place: &Path| {
            fs::remove_file(stream(place)).unwrap();
            Err(io::ErrorKind::PermissionDenied.into())
        };
        assert!(finish_with(&path, &path, refuse).is_err());
        assert!(!path.exists());
        assert_eq!(fs::read(&own).unwrap(), b"one");
        // Something else took the place of the unfinished file, so there is no way back.
        let taken = |place: &Path| {
            fs::write(&own, "other").unwrap();
            refuse(place)
        };
        mark(&own).unwrap();
        assert!(finish_with(&path, &path, taken).is_err());
        assert!(!path.exists());
        assert_eq!(fs::read(&own).unwrap(), b"other");
        // The mark cannot be written again here, but it came with the file.
        mark(&own).unwrap();
        let locked = |_: &Path| Err(io::ErrorKind::PermissionDenied.into());
        assert_eq!(finish_with(&path, &path, locked).unwrap(), path);
        assert!(is_marked(&path));
    }

    #[test]
    fn goes_on_only_with_what_is_there() {
        let dir = TempDir::new();
        let (path, mut file) = create(dir.path(), "a.txt").unwrap();
        file.write_all(b"12345").unwrap();
        drop(file);
        assert!(reopen(&path, 6).is_err());
        let mut file = reopen(&path, 3).unwrap();
        file.write_all(b"xy").unwrap();
        drop(file);
        assert_eq!(fs::read(unfinished(&path)).unwrap(), b"123xy");
        discard(&path);
        assert!(reopen(&path, 0).is_err());
        assert!(free_space(dir.path()).unwrap() > 0);
    }

    #[test]
    fn handles_long_paths() {
        let dir = TempDir::new();
        let folder = dir.path().join("x".repeat(120)).join("y".repeat(120));
        let (path, _) = create(&folder, "a.txt").unwrap();
        assert_eq!(finish(&path, &path).unwrap(), path);
        assert!(path.exists());
    }
}
