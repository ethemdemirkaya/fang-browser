//! Reading and writing of single values. A reader never trusts a length it finds.

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Broken {
    /// The message ends too early.
    Short,
    /// There are bytes after the end.
    Long,
    /// A value that this side never sends.
    Value,
    /// Over a limit of the protocol.
    TooLarge,
}

impl fmt::Display for Broken {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Short => "message ends too early",
            Self::Long => "message is too long",
            Self::Value => "message has a wrong value",
            Self::TooLarge => "message is over a limit",
        })
    }
}

impl std::error::Error for Broken {}

pub type Result<T> = std::result::Result<T, Broken>;

/// Numbers up to here can be calculated with, without losing whole pixels by much.
const MAX_NUMBER: f32 = 1e9;

#[derive(Default)]
pub struct Writer(pub Vec<u8>);

impl Writer {
    pub fn u8(&mut self, value: u8) {
        self.0.push(value);
    }

    pub fn u32(&mut self, value: u32) {
        self.0.extend(value.to_le_bytes());
    }

    pub fn u64(&mut self, value: u64) {
        self.0.extend(value.to_le_bytes());
    }

    pub fn f32(&mut self, value: f32) {
        self.0.extend(value.to_le_bytes());
    }

    pub fn text(&mut self, text: &str) {
        self.u32(text.len() as u32);
        self.0.extend(text.as_bytes());
    }
}

pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn bytes(&mut self, count: usize) -> Result<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count).ok_or(Broken::Short)?;
        self.0 = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let (taken, rest) = self.0.split_first_chunk().ok_or(Broken::Short)?;
        self.0 = rest;
        Ok(*taken)
    }

    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.array::<1>()?[0])
    }

    pub fn u32(&mut self) -> Result<u32> {
        self.array().map(u32::from_le_bytes)
    }

    pub fn u64(&mut self) -> Result<u64> {
        self.array().map(u64::from_le_bytes)
    }

    /// Only finite numbers of a useful size: the others break comparisons and sums.
    pub fn f32(&mut self) -> Result<f32> {
        let value = self.array().map(f32::from_le_bytes)?;
        if value.is_finite() && value.abs() <= MAX_NUMBER {
            Ok(value)
        } else {
            Err(Broken::Value)
        }
    }

    pub fn bool(&mut self) -> Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Broken::Value),
        }
    }

    pub fn text(&mut self, max: usize) -> Result<String> {
        let length = self.u32()? as usize;
        if length > max {
            return Err(Broken::TooLarge);
        }
        let bytes = self.bytes(length)?;
        let text = std::str::from_utf8(bytes).map_err(|_| Broken::Value)?;
        Ok(text.to_owned())
    }

    pub fn end(self) -> Result<()> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(Broken::Long)
        }
    }
}
