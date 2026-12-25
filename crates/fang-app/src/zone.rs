//! The local time of the person, for scripts.

use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::System::Time::{
    FileTimeToSystemTime, GetTimeZoneInformation, SystemTimeToFileTime,
    SystemTimeToTzSpecificLocalTime, TIME_ZONE_INFORMATION,
};

/// Milliseconds from 1601, where Windows starts to count, to 1970.
const START: f64 = 11_644_473_600_000.0;

static ZONE: OnceLock<TIME_ZONE_INFORMATION> = OnceLock::new();

/// Asks Windows. A page process has to do this while it may.
pub fn learn() -> &'static TIME_ZONE_INFORMATION {
    ZONE.get_or_init(|| {
        let mut zone = TIME_ZONE_INFORMATION::default();
        // SAFETY: Windows fills in the structure.
        unsafe { GetTimeZoneInformation(&mut zone) };
        zone
    })
}

/// How many minutes the local time is ahead of UTC, at a time in milliseconds since 1970.
pub fn offset(utc: f64) -> i32 {
    let ticks = (utc + START) * 1e4;
    // Without rules for other times, those of the nearest one are used.
    let ticks = ticks.clamp(0.0, 9.0e18) as u64;
    let time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let (mut from, mut to) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    let mut local = FILETIME::default();
    // SAFETY: all of them only read and write the structures given here.
    let worked = unsafe {
        FileTimeToSystemTime(&time, &mut from) != 0
            && SystemTimeToTzSpecificLocalTime(learn(), &from, &mut to) != 0
            && SystemTimeToFileTime(&to, &mut local) != 0
    };
    if !worked {
        return 0;
    }
    let local = u64::from(local.dwHighDateTime) << 32 | u64::from(local.dwLowDateTime);
    ((local as f64 - ticks as f64) / 6e8).round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_local_time() {
        let zone = learn();
        let summer = offset(1.75e12);
        let own = [zone.StandardBias, zone.DaylightBias].map(|bias| -(zone.Bias + bias));
        assert!(own.contains(&summer), "{summer} {own:?}");
        assert_eq!(offset(f64::NAN), offset(f64::NAN));
    }
}
