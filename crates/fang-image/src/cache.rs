use crate::{Error, Image, ImageInfo, Limits, decode, read_info};
use std::collections::HashMap;
use std::sync::Arc;

/// Images of a page or tab, within a budget of bytes.
///
/// The compressed bytes and the decoded pixels both count. When there is too much, the pixels
/// that were not used for the longest time go first, since they can be decoded again. Only if
/// the compressed bytes alone are over the budget are whole images forgotten.
///
/// The budget covers what the cache holds. An `Arc<Image>` that the caller keeps stays alive.
pub struct ImageCache {
    entries: HashMap<String, Entry>,
    budget: usize,
    used: usize,
    limits: Limits,
    clock: u64,
}

struct Entry {
    bytes: Arc<[u8]>,
    info: ImageInfo,
    pixels: Pixels,
    last_used: u64,
}

enum Pixels {
    Dropped,
    Ready(Arc<Image>),
    /// Remembered, so that a broken image is not tried again at every repaint.
    Failed(Error),
}

impl Pixels {
    fn bytes(&self) -> usize {
        match self {
            Self::Ready(image) => image.pixels.len(),
            _ => 0,
        }
    }
}

impl ImageCache {
    pub fn new(budget: usize, limits: Limits) -> Self {
        Self {
            entries: HashMap::new(),
            budget,
            used: 0,
            limits,
            clock: 0,
        }
    }

    /// Stores the compressed bytes under `key`, usually the address, and returns the size.
    pub fn insert(
        &mut self,
        key: impl Into<String>,
        bytes: impl Into<Arc<[u8]>>,
    ) -> Result<ImageInfo, Error> {
        let (key, bytes) = (key.into(), bytes.into());
        let info = read_info(&bytes, &self.limits)?;
        self.remove(&key);
        self.used += bytes.len();
        self.clock += 1;
        let entry = Entry {
            bytes,
            info,
            pixels: Pixels::Dropped,
            last_used: self.clock,
        };
        self.entries.insert(key, entry);
        self.shrink();
        Ok(info)
    }

    /// The natural size, without decoding and without counting as use.
    pub fn info(&self, key: &str) -> Option<ImageInfo> {
        self.entries.get(key).map(|entry| entry.info)
    }

    /// The compressed bytes, for example to start an [`crate::Animation`].
    pub fn bytes(&self, key: &str) -> Option<Arc<[u8]>> {
        self.entries.get(key).map(|entry| entry.bytes.clone())
    }

    /// Returns the pixels for drawing at `width` x `height` device pixels, and decodes them if
    /// needed. `None` means that the cache does not have the image: load it again.
    ///
    /// The result can be up to twice as large as asked, so that resizing a window does not
    /// decode everything again. A single image over the whole budget is returned but not kept.
    pub fn get(
        &mut self,
        key: &str,
        (width, height): (u32, u32),
    ) -> Option<Result<Arc<Image>, Error>> {
        let entry = self.entries.get_mut(key)?;
        self.clock += 1;
        entry.last_used = self.clock;
        match &entry.pixels {
            Pixels::Failed(error) => return Some(Err(error.clone())),
            Pixels::Ready(image) => {
                let fits = |have: u32, want: u32, natural: u32| {
                    let want = want.clamp(1, natural.max(1));
                    have >= want && have <= want.saturating_mul(2)
                };
                let natural = match entry.info.format {
                    // Drawn at any size asked, also above the natural one.
                    #[cfg(feature = "svg")]
                    crate::Format::Svg => (u32::MAX, u32::MAX),
                    _ => (entry.info.width, entry.info.height),
                };
                if fits(image.width, width, natural.0) && fits(image.height, height, natural.1) {
                    return Some(Ok(image.clone()));
                }
            }
            Pixels::Dropped => {}
        }

        // Free the old pixels first, so that both are never in memory together.
        self.used -= entry.pixels.bytes();
        entry.pixels = Pixels::Dropped;
        let result = decode(&entry.bytes, Some((width, height)), &self.limits).map(Arc::new);
        entry.pixels = match &result {
            Ok(image) => Pixels::Ready(image.clone()),
            Err(error) => Pixels::Failed(error.clone()),
        };
        self.used += entry.pixels.bytes();
        self.shrink();
        Some(result)
    }

    /// Drops the pixels of an image that went off screen, and keeps the compressed bytes.
    pub fn release(&mut self, key: &str) {
        if let Some(entry) = self.entries.get_mut(key)
            && matches!(entry.pixels, Pixels::Ready(_))
        {
            self.used -= entry.pixels.bytes();
            entry.pixels = Pixels::Dropped;
        }
    }

    /// Drops all pixels, for example when the tab goes to the background.
    pub fn release_all(&mut self) {
        for entry in self.entries.values_mut() {
            if matches!(entry.pixels, Pixels::Ready(_)) {
                self.used -= entry.pixels.bytes();
                entry.pixels = Pixels::Dropped;
            }
        }
    }

    pub fn remove(&mut self, key: &str) {
        if let Some(entry) = self.entries.remove(key) {
            self.used -= entry.bytes.len() + entry.pixels.bytes();
        }
    }

    pub fn set_budget(&mut self, budget: usize) {
        self.budget = budget;
        self.shrink();
    }

    /// Bytes held now, compressed and decoded together. Never over the budget.
    pub fn used(&self) -> usize {
        self.used
    }

    fn shrink(&mut self) {
        while self.used > self.budget {
            // Pages have at most a few hundred images, so a plain search is fast enough.
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| (entry.pixels.bytes() == 0, entry.last_used))
                .map(|(key, entry)| (key.clone(), entry.pixels.bytes() > 0));
            match oldest {
                Some((key, true)) => self.release(&key),
                Some((key, false)) => self.remove(&key),
                None => break,
            }
        }
    }
}
