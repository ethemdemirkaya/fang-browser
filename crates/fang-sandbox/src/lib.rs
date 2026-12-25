//! Page processes without rights.
//!
//! Everything that reads bytes from the web runs in a page process: a second copy of the
//! program that cannot open files, use the network, start programs or see the window. If a
//! page takes it over through a mistake in our code, it still only has the messages of
//! [`message`] and a piece of shared memory for its pixels.
//!
//! All `unsafe` code is in `process`, `shared` and `pixels`.

pub mod forms;
pub mod message;
pub mod paper;
#[cfg(windows)]
mod pixels;
#[cfg(windows)]
mod process;
#[cfg(windows)]
mod shared;
pub mod target;
mod wire;

#[cfg(windows)]
pub use pixels::{Canvas, Frame};
#[cfg(windows)]
pub use process::{Mode, Process, Started, lock_down, memory, pipes, start};
#[cfg(windows)]
pub use shared::{SharedFile, share_file};
