//! Clock and time zone.

use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_IDATE};
use windows::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
    TzSpecificLocalTimeToSystemTime,
};
use windows::core::PCWSTR;

use crate::listing::LocalTime;

/// 1970 in ms since 1601, where Windows starts counting.
pub const EPOCH_MS: i64 = 11_644_473_600_000;

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// 2000 in seconds since 1601.
const YEAR_2000: i64 = 12_591_158_400;

fn ticks(time: FILETIME) -> i64 {
    (u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)) as i64
}

/// The time on the clock now, in seconds since it showed the beginning of 2000.
pub fn local_seconds() -> i64 {
    let (now, mut time, mut file) = (now_ms(), SYSTEMTIME::default(), FILETIME::default());
    let utc = (now + EPOCH_MS) as u64 * 10_000;
    let utc = FILETIME { dwLowDateTime: utc as u32, dwHighDateTime: (utc >> 32) as u32 };
    let mut local = SYSTEMTIME::default();
    unsafe {
        let _ = FileTimeToSystemTime(&utc, &mut time);
        let _ = SystemTimeToTzSpecificLocalTime(None, &time, &mut local);
        let _ = SystemTimeToFileTime(&local, &mut file);
    }
    ticks(file) / 10_000_000 - YEAR_2000
}

/// When a clock here shows this time. In seconds since 2000 like those of files, 0 for everything before.
pub fn utc_seconds(local: i64) -> u64 {
    let there = (local.saturating_add(YEAR_2000).max(0) as u64).saturating_mul(10_000_000);
    let there = FILETIME { dwLowDateTime: there as u32, dwHighDateTime: (there >> 32) as u32 };
    let (mut time, mut utc, mut file) = (SYSTEMTIME::default(), SYSTEMTIME::default(), FILETIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&there, &mut time);
        let _ = TzSpecificLocalTimeToSystemTime(None, &time, &mut utc);
        let _ = SystemTimeToFileTime(&utc, &mut file);
    }
    (ticks(file) / 10_000_000 - YEAR_2000).max(0) as u64
}

/// Whether the day comes before the month where the user lives.
pub fn is_day_first() -> bool {
    let mut order = [0; 4];
    unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_IDATE, Some(&mut order)) };
    order[0] == u16::from(b'1')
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
    fn local_time_and_back() {
        let utc = now_ms() / 1_000 + EPOCH_MS / 1_000 - YEAR_2000;
        assert!((utc_seconds(local_seconds()) as i64 - utc).abs() < 2);
        assert_eq!(utc_seconds(-1_000_000), 0);
        utc_seconds(i64::from(u32::MAX) * 60);
        is_day_first();
    }

    #[test]
    fn nonsense_times_do_not_crash() {
        for ms in [i64::MIN, -1, 0, i64::MAX] {
            local(ms);
        }
    }
}
