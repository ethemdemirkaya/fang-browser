//! PDF files with text that can be selected and searched.
//!
//! The work is split like the browser. [`Drawing`] runs in the process of the page and turns
//! sheets into parts. [`File`] runs in the browser process, puts the parts into a file and
//! writes everything around them itself. So a page can only ever change what a sheet looks
//! like: scripts, forms, attached files and other active things have no way into the file.

mod draw;
mod file;
mod letters;
mod pen;
#[cfg(all(test, windows))]
mod tests;

pub use draw::{Drawing, Source};
pub use file::{Error, File};

use flate2::Compression;
use flate2::write::ZlibEncoder;
use std::io::Write;

fn pack(bytes: &[u8]) -> Vec<u8> {
    let mut out = ZlibEncoder::new(Vec::new(), Compression::default());
    // Writing to memory does not fail.
    let _ = out.write_all(bytes);
    out.finish().unwrap_or_default()
}
