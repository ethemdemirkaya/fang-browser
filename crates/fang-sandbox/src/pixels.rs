//! Shared memory in which a page process paints and from which the browser process copies.

use crate::Process;
use crate::message::{FrameHandle, MAX_SIDE};
use crate::process::give;
use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{NonNull, null};
use std::sync::atomic::{AtomicU32, Ordering};
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    PAGE_READWRITE, UnmapViewOfFile,
};

/// A mapped view of whole pixels. It stays valid when the other process ends, and the other
/// process cannot make it smaller.
struct View {
    start: NonNull<AtomicU32>,
    pixels: usize,
}

// SAFETY: the view is plain memory that belongs to this value.
unsafe impl Send for View {}

impl View {
    fn map(section: &OwnedHandle, access: u32, pixels: usize) -> io::Result<Self> {
        // SAFETY: the handle is valid. Fails if the section is smaller than asked.
        let view = unsafe { MapViewOfFile(section.as_raw_handle(), access, 0, 0, pixels * 4) };
        match NonNull::new(view.Value.cast()) {
            Some(start) => Ok(Self { start, pixels }),
            None => Err(io::Error::last_os_error()),
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        let view = MEMORY_MAPPED_VIEW_ADDRESS {
            Value: self.start.as_ptr().cast::<c_void>(),
        };
        // SAFETY: mapped in `map`, and nothing borrows it any more.
        unsafe { UnmapViewOfFile(view) };
    }
}

fn count(width: u32, height: u32) -> io::Result<usize> {
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(width as usize * height as usize)
}

/// The side of the browser process. It only ever reads.
pub struct Frame {
    section: OwnedHandle,
    view: View,
    pub width: u32,
    pub height: u32,
}

impl Frame {
    pub fn new(width: u32, height: u32) -> io::Result<Self> {
        let pixels = count(width, height)?;
        let bytes = pixels as u64 * 4;
        // SAFETY: no name and no file, so nobody else can open this memory. It cannot be made
        // executable, because the protection does not allow it.
        let section = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                null(),
                PAGE_READWRITE,
                (bytes >> 32) as u32,
                bytes as u32,
                null(),
            )
        };
        if section.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a new handle that nothing else owns.
        let section = unsafe { OwnedHandle::from_raw_handle(section) };
        let view = View::map(&section, FILE_MAP_READ, pixels)?;
        Ok(Self {
            section,
            view,
            width,
            height,
        })
    }

    /// Lets a page process paint here. In tests that is a thread of this process.
    pub fn give(&self, process: Option<&Process>) -> io::Result<FrameHandle> {
        Ok(FrameHandle {
            handle: give(process, &self.section, FILE_MAP_READ | FILE_MAP_WRITE)?,
            width: self.width,
            height: self.height,
        })
    }

    /// Copies the start of a row. The page process may be writing at the same time; then the
    /// copy is a mix of both, which is only ever a matter of looks.
    pub fn read_row(&self, row: u32, out: &mut [u32]) {
        if row >= self.height {
            return;
        }
        // SAFETY: valid for `pixels` atomics as long as `self` lives. Atomics may change
        // under a shared reference.
        let all = unsafe { std::slice::from_raw_parts(self.view.start.as_ptr(), self.view.pixels) };
        let row = &all[row as usize * self.width as usize..][..self.width as usize];
        for (out, pixel) in out.iter_mut().zip(row) {
            *out = pixel.load(Ordering::Relaxed);
        }
    }
}

/// The side of the page process.
pub struct Canvas {
    view: View,
    pub width: u32,
    pub height: u32,
}

impl Canvas {
    /// Takes over the handle of a message from the browser process, which is trusted.
    pub fn open(frame: FrameHandle) -> io::Result<Self> {
        let pixels = count(frame.width, frame.height)?;
        // SAFETY: the browser process made this handle for us and forgets it.
        let section = unsafe { OwnedHandle::from_raw_handle(frame.handle as usize as *mut c_void) };
        Ok(Self {
            view: View::map(&section, FILE_MAP_READ | FILE_MAP_WRITE, pixels)?,
            width: frame.width,
            height: frame.height,
        })
    }

    pub fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: only this process writes here, and only through this borrow. The browser
        // process reads with atomics and accepts any value.
        unsafe { std::slice::from_raw_parts_mut(self.view.start.as_ptr().cast(), self.view.pixels) }
    }
}
