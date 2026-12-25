//! Shared memory in which a page process paints and from which the browser process copies.

use crate::Process;
use crate::message::{FrameHandle, MAX_SIDE};
use crate::process::give;
use crate::shared::{View, section};
use std::ffi::c_void;
use std::io;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::sync::atomic::AtomicU32;
use windows_sys::Win32::System::Memory::{FILE_MAP_READ, FILE_MAP_WRITE};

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
        let section = section(None, pixels * 4)?;
        let view = View::map(&section, FILE_MAP_READ, pixels * 4)?;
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
        let start = self.view.start.as_ptr().cast::<AtomicU32>();
        // SAFETY: a view begins on a page, so it is aligned, and it is valid as long as `self`
        // lives. Atomics may change under a shared reference.
        let all = unsafe { std::slice::from_raw_parts(start, self.view.length / 4) };
        let row = &all[row as usize * self.width as usize..][..self.width as usize];
        copy(row, out);
    }
}

/// Atomics cannot be copied many at a time by the compiler, but one instruction does it.
#[cfg(target_arch = "x86_64")]
fn copy(from: &[AtomicU32], to: &mut [u32]) {
    let count = from.len().min(to.len());
    // SAFETY: both have at least `count` pixels. The compiler does not look into assembly, so
    // for it these are reads of memory that others may change, as with atomics. The direction
    // flag is always clear here.
    unsafe {
        std::arch::asm!(
            "rep movsb",
            inout("rcx") count * 4 => _,
            inout("rsi") from.as_ptr() => _,
            inout("rdi") to.as_mut_ptr() => _,
            options(nostack, preserves_flags),
        );
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn copy(from: &[AtomicU32], to: &mut [u32]) {
    for (to, from) in to.iter_mut().zip(from) {
        *to = from.load(std::sync::atomic::Ordering::Relaxed);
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
            view: View::map(&section, FILE_MAP_READ | FILE_MAP_WRITE, pixels * 4)?,
            width: frame.width,
            height: frame.height,
        })
    }

    pub fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: only this process writes here, and only through this borrow. The browser
        // process reads with atomics and accepts any value.
        unsafe {
            std::slice::from_raw_parts_mut(self.view.start.as_ptr().cast(), self.view.length / 4)
        }
    }
}
