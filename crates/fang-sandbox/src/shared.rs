//! Memory that two processes can see, and files as such memory.

use crate::Process;
use crate::message::FileHandle;
use crate::process::give;
use std::ffi::c_void;
use std::fs::File;
use std::io::{self, Read};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{NonNull, null};
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    PAGE_READONLY, PAGE_READWRITE, UnmapViewOfFile,
};

/// A mapped view. It stays valid when the other process ends, and the other process cannot
/// make it smaller.
pub(crate) struct View {
    pub start: NonNull<c_void>,
    pub length: usize,
}

// SAFETY: the view is plain memory that belongs to this value, and it gives out no
// references itself.
unsafe impl Send for View {}
// SAFETY: as above.
unsafe impl Sync for View {}

impl View {
    pub fn map(section: &OwnedHandle, access: u32, length: usize) -> io::Result<Self> {
        // SAFETY: the handle is valid. Fails if the section is smaller than asked.
        let view = unsafe { MapViewOfFile(section.as_raw_handle(), access, 0, 0, length) };
        match NonNull::new(view.Value) {
            Some(start) => Ok(Self { start, length }),
            None => Err(io::Error::last_os_error()),
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        let view = MEMORY_MAPPED_VIEW_ADDRESS {
            Value: self.start.as_ptr(),
        };
        // SAFETY: mapped in `map`, and nothing borrows it any more.
        unsafe { UnmapViewOfFile(view) };
    }
}

/// Memory for sharing: new and empty, or a file that can only be read.
pub(crate) fn section(file: Option<&File>, length: usize) -> io::Result<OwnedHandle> {
    let (handle, protection) = match file {
        Some(file) => (file.as_raw_handle(), PAGE_READONLY),
        None => (INVALID_HANDLE_VALUE, PAGE_READWRITE),
    };
    let size = length as u64;
    // SAFETY: it has no name, so nobody else can open this memory. It cannot be made
    // executable, because the protection does not allow it.
    let section = unsafe {
        CreateFileMappingW(
            handle,
            null(),
            protection,
            (size >> 32) as u32,
            size as u32,
            null(),
        )
    };
    if section.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new handle that nothing else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(section) })
}

/// Lets a page process read a file. In tests that is a thread of this process.
///
/// Windows tells the path of mapped files. If that is private, the page gets a copy without
/// a path instead, which needs as much RAM as the file.
pub fn share_file(
    mut file: &File,
    private_path: bool,
    process: Option<&Process>,
) -> io::Result<FileHandle> {
    let length = file.metadata()?.len();
    let bytes = usize::try_from(length).map_err(io::Error::other)?;
    let section = if private_path {
        let section = section(None, bytes)?;
        let view = View::map(&section, FILE_MAP_READ | FILE_MAP_WRITE, bytes)?;
        // SAFETY: new memory of this size that nobody else knows yet.
        let copy =
            unsafe { std::slice::from_raw_parts_mut(view.start.as_ptr().cast::<u8>(), bytes) };
        file.read_exact(copy)?;
        section
    } else {
        section(Some(file), bytes)?
    };
    Ok(FileHandle {
        handle: give(process, &section, FILE_MAP_READ)?,
        length,
    })
}

/// The bytes of a file that the browser process shared.
pub struct SharedFile(View);

impl SharedFile {
    /// Takes over the handle of a message from the browser process, which is trusted.
    pub fn open(file: FileHandle) -> io::Result<Self> {
        // SAFETY: the browser process made this handle for us and forgets it.
        let section = unsafe { OwnedHandle::from_raw_handle(file.handle as usize as *mut c_void) };
        let length = usize::try_from(file.length).map_err(io::Error::other)?;
        Ok(Self(View::map(&section, FILE_MAP_READ, length)?))
    }
}

impl AsRef<[u8]> for SharedFile {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: valid for `length` bytes as long as `self` lives. Nobody writes to a copy any
        // more, and Windows does not let anybody shorten a mapped file. Only installed fonts
        // are shared, which are replaced as a whole and not written to.
        unsafe { std::slice::from_raw_parts(self.0.start.as_ptr().cast(), self.0.length) }
    }
}
