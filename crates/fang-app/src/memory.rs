//! How much memory Fang uses.

use crate::page;

/// RAM in bytes of this process.
pub fn own() -> Option<u64> {
    fang_sandbox::memory(None)
}

/// RAM in bytes of this process and all page processes.
pub fn used() -> Option<u64> {
    Some(own()? + page::memory())
}

#[cfg(test)]
mod tests {
    #[test]
    fn measures_memory() {
        if let Some(used) = super::used() {
            assert!((100_000..4_000_000_000).contains(&used), "{used}");
        }
    }
}
