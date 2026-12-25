//! New passwords.

use crate::{Error, Result, Secret};
use zeroize::Zeroizing;

/// Without letters that look like others: `I`, `l`, `1`, `O` and `0`.
const GROUPS: [&[u8]; 4] = [
    b"abcdefghijkmnopqrstuvwxyz",
    b"ABCDEFGHJKLMNPQRSTUVWXYZ",
    b"23456789",
    b"-_.:!",
];
const USUAL: usize = 20;
/// Shorter ones would not be safe, whatever the page allows.
const SHORTEST: usize = 12;

/// A random password with something of every group, because many sites want that. `longest` is
/// what the field takes. `None` if that is too short for a good one.
pub fn generate(longest: usize) -> Result<Option<Secret>> {
    if longest < SHORTEST {
        return Ok(None);
    }
    let all = GROUPS.concat();
    let length = USUAL.min(longest);
    // Trying again until it fits makes every fitting password equally likely.
    loop {
        let mut text = Zeroizing::new(String::with_capacity(length));
        for _ in 0..length {
            text.push(char::from(all[below(all.len())?]));
        }
        let has = |group: &&[u8]| text.bytes().any(|byte| group.contains(&byte));
        if GROUPS.iter().all(has) {
            return Ok(Some(text.as_str().into()));
        }
    }
}

/// A random number below `end`, which is at most 256, all equally likely.
fn below(end: usize) -> Result<usize> {
    let limit = 256 - 256 % end;
    loop {
        let mut byte = [0];
        aws_lc_rs::rand::fill(&mut byte).map_err(|_| Error::Crypto)?;
        let number = usize::from(byte[0]);
        if number < limit {
            return Ok(number % end);
        }
    }
}
