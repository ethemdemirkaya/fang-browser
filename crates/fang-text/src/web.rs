//! Fonts that a page brings along. They are only asked for when a character on the page
//! needs them, and the text is shown in another font until they arrive.

use crate::face::{Source, unique};
use crate::installed::Installed;
use crate::library::distance;
use fang_css::{FontFace, FontSource};
use read_fonts::model::Blob;
use std::error::Error;
use std::io::Read;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Largest font after decompression. Fonts with all Chinese characters are close to this.
const MAX_SIZE: usize = 12 << 20;
/// All fonts of one page together.
const MAX_PAGE: usize = 24 << 20;

#[derive(Clone)]
enum State {
    /// No character needed it yet.
    Idle,
    Wanted,
    Loading,
    Ready(Source),
    Failed,
}

#[derive(Clone)]
struct Slot {
    state: State,
    /// Position in the list of sources that is tried now.
    source: usize,
}

#[derive(Default)]
struct Slots {
    list: Vec<Slot>,
    /// Bytes of the fonts that are ready.
    size: usize,
}

/// The `@font-face` rules of a page and the fonts that were loaded for them.
pub struct WebFonts {
    rules: Vec<FontFace>,
    slots: Mutex<Slots>,
    /// Changes with every download.
    stamp: AtomicU32,
}

impl WebFonts {
    /// The addresses in the rules must be complete.
    pub fn new(rules: Vec<FontFace>) -> Self {
        let slot = |_: &FontFace| Slot {
            state: State::Idle,
            source: 0,
        };
        let list = rules.iter().map(slot).collect();
        Self {
            rules,
            slots: Mutex::new(Slots { list, size: 0 }),
            stamp: AtomicU32::new(unique()),
        }
    }

    pub fn rules(&self) -> &[FontFace] {
        &self.rules
    }

    fn slots(&self) -> MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// For new rules, with the fonts that are already there or on their way. A page that is
    /// still arriving gets more rules from time to time.
    pub fn update(&self, rules: Vec<FontFace>) -> Self {
        let new = Self::new(rules);
        let old = self.slots();
        let mut slots = new.slots();
        for (rule, slot) in new.rules.iter().zip(&mut slots.list) {
            if let Some(at) = self.rules.iter().position(|known| known == rule) {
                *slot = old.list[at].clone();
            }
        }
        slots.size = old.size;
        drop(slots);
        new
    }

    /// Address that a rule uses now.
    fn address(&self, rule: usize, slot: &Slot) -> Option<&str> {
        match self.rules[rule].sources.get(slot.source)? {
            FontSource::Url(url) => Some(url),
            FontSource::Local(_) => None,
        }
    }

    /// Addresses of the fonts to download now. Each one is returned only once.
    pub fn wanted(&self) -> Vec<Box<str>> {
        let mut wanted: Vec<Box<str>> = Vec::new();
        for (rule, slot) in self.slots().list.iter_mut().enumerate() {
            if let State::Wanted = slot.state
                && let Some(url) = self.address(rule, slot)
            {
                slot.state = State::Loading;
                if !wanted.iter().any(|known| &**known == url) {
                    wanted.push(url.into());
                }
            }
        }
        wanted
    }

    /// Takes the result of a download, unpacked by [`unpack`]. After a failure the next
    /// source of the rules is tried. In any case the page has to be laid out again.
    pub fn add(&self, url: &str, data: Option<Vec<u8>>) {
        let size = data.as_ref().map_or(0, Vec::len);
        let slots = &mut *self.slots();
        let source = data
            .filter(|_| slots.size + size <= MAX_PAGE)
            .and_then(|data| Source::new(Blob::Shared(Arc::new(data)), 0));
        for (rule, slot) in slots.list.iter_mut().enumerate() {
            let waits = matches!(slot.state, State::Wanted | State::Loading);
            if !waits || self.address(rule, slot) != Some(url) {
                continue;
            }
            slot.state = match &source {
                Some(source) => State::Ready(source.clone()),
                None => {
                    slot.source += 1;
                    State::Idle
                }
            };
        }
        if source.is_some() {
            slots.size += size;
        }
        // Known widths are no longer right, or did not ask for the next source.
        self.stamp.store(unique(), Ordering::Relaxed);
    }

    pub(crate) fn stamp(&self) -> u32 {
        self.stamp.load(Ordering::Relaxed)
    }

    /// The rules for a family in the style that fits best. There are several if each one is
    /// for other characters.
    pub(crate) fn family(&self, family: &str, weight: u16, italic: bool) -> Vec<usize> {
        let same = |rule: &&FontFace| &*rule.family == family;
        let far = |rule: &FontFace| distance(rule.weight, rule.italic, weight, italic);
        let best = self.rules.iter().filter(same).map(far).min();
        // Later rules win.
        (0..self.rules.len())
            .rev()
            .filter(|at| same(&&self.rules[*at]) && Some(far(&self.rules[*at])) == best)
            .collect()
    }

    /// The font of a rule. If it is not there yet, it is asked for.
    pub(crate) fn font(&self, rule: usize, installed: &mut Installed) -> Option<Source> {
        let slots = &mut *self.slots();
        let slot = &mut slots.list[rule];
        while matches!(slot.state, State::Idle) {
            slot.state = match self.rules[rule].sources.get(slot.source) {
                Some(FontSource::Url(_)) => State::Wanted,
                Some(FontSource::Local(name)) => match installed.full_name(name) {
                    Some(source) => State::Ready(source),
                    None => {
                        slot.source += 1;
                        State::Idle
                    }
                },
                None => State::Failed,
            };
        }
        match &slot.state {
            State::Ready(source) => Some(source.clone()),
            _ => None,
        }
    }
}

/// Whether a downloaded file begins like a font. Pages may not read other files as "fonts".
pub fn is_font(file: &[u8]) -> bool {
    let Some((kind, rest)) = file.split_first_chunk::<4>() else {
        return false;
    };
    match kind {
        // The length of the whole file comes after the type of the font inside.
        b"wOF2" | b"wOFF" => rest.get(4..8) == Some(&(file.len() as u32).to_be_bytes()),
        // The number of tables, 6 bytes later the first one: name, checksum, place, length.
        [0, 1, 0, 0] | b"OTTO" => {
            let (Some(count), Some(table)) = (rest.get(..2), rest.get(8..24)) else {
                return false;
            };
            let number = |at: usize| u32::from_be_bytes([0, 1, 2, 3].map(|i| table[at + i]));
            let end = u64::from(number(8)) + u64::from(number(12));
            (1..=100).contains(&u16::from_be_bytes([count[0], count[1]]))
                && table[..4].iter().all(|byte| matches!(byte, b' '..=b'~'))
                && end <= file.len() as u64
        }
        _ => false,
    }
}

/// Turns a downloaded font file into one that can be used. Compressed files grow, but not
/// beyond a limit.
pub fn unpack(file: Vec<u8>) -> Option<Vec<u8>> {
    let font = match file.get(..4)? {
        b"wOF2" => {
            // The sizes come from the file, so nothing is reserved for them.
            let mut brotli = |data: &[u8], size: usize| {
                let reader = brotli_decompressor::Decompressor::new(data, 4096);
                read(reader, size)
            };
            wuff::decompress_woff2_with_custom_brotli(&file, &mut brotli).ok()?
        }
        b"wOFF" => {
            if woff_size(&file)? > MAX_SIZE {
                return None;
            }
            let mut inflate =
                |data: &[u8], size: usize| read(flate2::read::ZlibDecoder::new(data), size);
            wuff::decompress_woff1_with_custom_z(&file, &mut inflate).ok()?
        }
        _ => file,
    };
    (font.len() <= MAX_SIZE).then_some(font)
}

/// Size of all tables together, before and after decompression, whichever is larger.
fn woff_size(file: &[u8]) -> Option<usize> {
    let count = u16::from_be_bytes(file.get(12..14)?.try_into().ok()?);
    let tables = file.get(44..)?.as_chunks::<20>().0;
    let number = |table: &[u8; 20], at: usize| {
        u32::from_be_bytes([table[at], table[at + 1], table[at + 2], table[at + 3]]) as usize
    };
    let sizes = tables.iter().take(usize::from(count));
    Some(
        sizes
            .map(|table| number(table, 8).max(number(table, 12)))
            .sum(),
    )
}

fn read(reader: impl Read, size: usize) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut data = Vec::new();
    reader
        .take(size.min(MAX_SIZE) as u64)
        .read_to_end(&mut data)?;
    if data.len() == size {
        Ok(data)
    } else {
        Err("wrong size".into())
    }
}
