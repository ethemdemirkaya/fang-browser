//! Sets of characters.

use super::fold;

pub(super) const MAX: u32 = 0x10FFFF;

/// Ranges in order that do not touch, and a quick answer for ASCII.
#[derive(Clone, PartialEq, Debug)]
pub(super) struct Set {
    ascii: u128,
    ranges: Box<[(u32, u32)]>,
}

impl Set {
    pub fn from_ranges(mut all: Vec<(u32, u32)>) -> Set {
        all.sort_unstable();
        let mut out: Vec<(u32, u32)> = Vec::with_capacity(all.len());
        for (a, b) in all {
            match out.last_mut() {
                Some(l) if a <= l.1.saturating_add(1) => l.1 = l.1.max(b),
                _ => out.push((a, b)),
            }
        }
        let mut ascii = 0;
        for &(a, b) in &out {
            for c in a..=b.min(127) {
                ascii |= 1u128 << c;
            }
        }
        Set {
            ascii,
            ranges: out.into(),
        }
    }

    pub fn ranges(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.ranges.iter().copied()
    }

    pub fn max(&self) -> u32 {
        self.ranges.last().map_or(0, |r| r.1)
    }

    #[inline]
    pub fn has(&self, c: u32) -> bool {
        if c < 128 {
            return self.ascii >> c & 1 != 0;
        }
        let i = self.ranges.partition_point(|r| r.1 < c);
        self.ranges.get(i).is_some_and(|r| r.0 <= c)
    }

    /// The same, but any form of the letter counts.
    pub fn has_fold(&self, c: u32, unicode: bool) -> bool {
        self.has(c) || fold::equivalents(c, unicode).any(|c| self.has(c))
    }

    pub fn not(&self) -> Set {
        let mut out = Vec::with_capacity(self.ranges.len() + 1);
        let mut next = 0;
        for &(a, b) in &self.ranges {
            if a > next {
                out.push((next, a - 1));
            }
            next = b + 1;
        }
        if next <= MAX {
            out.push((next, MAX));
        }
        Set::from_ranges(out)
    }

    pub fn and(&self, o: &Set) -> Set {
        let (mut i, mut j) = (0, 0);
        let mut out = Vec::new();
        while let (Some(x), Some(y)) = (self.ranges.get(i), o.ranges.get(j)) {
            let (a, b) = (x.0.max(y.0), x.1.min(y.1));
            if a <= b {
                out.push((a, b));
            }
            if x.1 < y.1 { i += 1 } else { j += 1 }
        }
        Set::from_ranges(out)
    }

    /// Adds all forms of the letters.
    pub fn closed(&self, unicode: bool) -> Set {
        let mut out: Vec<(u32, u32)> = self.ranges().collect();
        let size: u32 = self.ranges().map(|r| r.1 - r.0 + 1).sum();
        if size < 4000 {
            for (a, b) in self.ranges() {
                for c in a..=b {
                    out.extend(
                        fold::equivalents(c, unicode)
                            .filter(|e| *e != c)
                            .map(|e| (e, e)),
                    );
                }
            }
        } else {
            // It is quicker to ask all letters whether one of their forms is here.
            for c in 0..=if unicode { fold::LAST_CASED } else { 0xFFFF } {
                if !self.has(c) && fold::equivalents(c, unicode).any(|e| self.has(e)) {
                    out.push((c, c));
                }
            }
        }
        Set::from_ranges(out)
    }
}
