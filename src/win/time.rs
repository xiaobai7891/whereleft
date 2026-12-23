//! Clock and time zone.

use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

use crate::listing::LocalTime;

/// 1970 in ms since 1601, where Windows starts counting.
pub const EPOCH_MS: i64 = 11_644_473_600_000;

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Local calendar time of a moment in ms since 1970, using the daylight saving rules of that day.
pub fn local(ms: i64) -> LocalTime {
    /// The last moment `FileTimeToSystemTime` accepts.
    const LATEST: i64 = 0x7fff_35f4_f06c_58f0;
    let ticks = ms.saturating_add(EPOCH_MS).saturating_mul(10_000).clamp(0, LATEST) as u64;
    let file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&file, &mut utc);
        let _ = SystemTimeToTzSpecificLocalTime(None, &utc, &mut local);
    }
    LocalTime {
        year: local.wYear,
        month: local.wMonth,
        day: local.wDay,
        hour: local.wHour,
        minute: local.wMinute,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::SystemInformation::GetLocalTime;

    #[test]
    fn agrees_with_the_system_clock() {
        // retried because a minute may end between the two calls
        let same = (0..3).any(|_| {
            let system = unsafe { GetLocalTime() };
            let ours = local(now_ms());
            (ours.year, ours.month, ours.day, ours.hour, ours.minute)
                == (system.wYear, system.wMonth, system.wDay, system.wHour, system.wMinute)
        });
        assert!(same);
    }

    #[test]
    fn nonsense_times_do_not_crash() {
        for ms in [i64::MIN, -1, 0, i64::MAX] {
            local(ms);
        }
    }
}
