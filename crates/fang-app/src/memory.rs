//! How much memory Fang uses.

use windows_sys::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// RAM in bytes that only this process uses, as in the task manager.
pub fn used() -> Option<u64> {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2 {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
        ..Default::default()
    };
    let (place, size) = ((&raw mut counters).cast(), counters.cb);
    // SAFETY: Windows writes at most `size` bytes, which is the size of the structure. The
    // short structure is the start of the long one, and the size says which one it is.
    let done = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), place, size) };
    // Windows versions before 2023 do not know this structure.
    (done != 0).then_some(counters.PrivateWorkingSetSize as u64)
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
