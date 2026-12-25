//! Fields in bytes: the length in 4 bytes, then the content.

use zeroize::Zeroizing;

/// Puts fields after each other. The memory is reserved first: a vector that grows leaves its
/// old content behind.
pub fn join(fields: &[&[u8]]) -> Zeroizing<Vec<u8>> {
    let size = fields.iter().map(|field| field.len() + 4).sum();
    let mut all = Zeroizing::new(Vec::with_capacity(size));
    for field in fields {
        all.extend((field.len() as u32).to_le_bytes());
        all.extend(*field);
    }
    all
}

/// Takes fields from the start. Everything is `None` if it does not fit.
pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (first, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(first)
    }

    pub fn number(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    pub fn long(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    pub fn bytes(&mut self) -> Option<&'a [u8]> {
        let count = self.number()?;
        self.take(count as usize)
    }

    pub fn text(&mut self) -> Option<&'a str> {
        std::str::from_utf8(self.bytes()?).ok()
    }

    pub fn time(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.bytes()?.try_into().ok()?))
    }
}
