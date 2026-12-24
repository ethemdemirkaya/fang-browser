//! Limits that keep a page from taking the whole computer.

/// How much one runtime may use.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Bytes on the script heap. Going over it throws a `RangeError`; if the script goes on
    /// anyway, it is stopped.
    pub memory: usize,
    /// Bytes of native stack that parsing and nested calls may use. The thread needs more
    /// than this.
    pub native_stack: usize,
    /// Nested calls from script to script.
    pub call_depth: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            memory: 256 << 20,
            native_stack: 512 << 10,
            call_depth: 10_000,
        }
    }
}

/// The end of the native stack that may be used. Native stacks grow down.
#[derive(Clone, Copy)]
pub(crate) struct Stack(usize);

impl Stack {
    /// Allows this many bytes from here on.
    pub fn from_here(bytes: usize) -> Stack {
        Stack(here().saturating_sub(bytes))
    }

    #[inline]
    pub fn ok(self) -> bool {
        here() > self.0
    }
}

/// Roughly where the stack is now. The address is only compared, never used.
#[inline(always)]
fn here() -> usize {
    let mark = 0u8;
    std::hint::black_box(&raw const mark) as usize
}
