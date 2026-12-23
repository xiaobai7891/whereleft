//! Signing in, locking and shutting down.

use std::io;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Security::Authentication::Identity::{LsaFreeReturnBuffer, LsaGetLogonSessionData};
use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_STATISTICS, TokenStatistics};
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTS_CURRENT_SESSION, WTSFreeMemory, WTSINFOEXW, WTSQuerySessionInformationW,
    WTSRegisterSessionNotification, WTSSessionInfoEx,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken, SetProcessShutdownParameters};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};
use windows::core::PWSTR;

use super::time::EPOCH_MS;
use crate::snapshot::SessionKey;

pub fn current_session() -> io::Result<SessionKey> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let mut statistics = TOKEN_STATISTICS::default();
        let mut size = size_of::<TOKEN_STATISTICS>() as u32;
        let read =
            GetTokenInformation(token, TokenStatistics, Some((&raw mut statistics).cast()), size, &mut size);
        let _ = CloseHandle(token);
        read?;
        let mut data = std::ptr::null_mut();
        LsaGetLogonSessionData(&statistics.AuthenticationId, &mut data).ok()?;
        let logon_ms = (*data).LogonTime / 10_000 - EPOCH_MS;
        let _ = LsaFreeReturnBuffer(data.cast());
        Ok(SessionKey { logon_ms })
    }
}

pub fn is_locked() -> bool {
    /// `WTS_SESSIONSTATE_LOCK`
    const LOCKED: i32 = 0;
    let (mut data, mut size) = (PWSTR::null(), 0);
    unsafe {
        let asked =
            WTSQuerySessionInformationW(None, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut data, &mut size);
        if asked.is_err() || data.is_null() {
            return false;
        }
        let info = &*data.0.cast::<WTSINFOEXW>();
        let locked = info.Level == 1 && info.Data.WTSInfoExLevel1.SessionFlags == LOCKED;
        WTSFreeMemory(data.0.cast());
        locked
    }
}

/// `hwnd` gets `WM_WTSSESSION_CHANGE` when the user locks or unlocks.
pub fn watch(hwnd: HWND) -> io::Result<()> {
    unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) }.map_err(io::Error::from)
}

/// True from the moment Windows begins to close programs until the user cancels it.
pub fn is_shutting_down() -> bool {
    unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
}

/// Programs that end late see everything the others had open, and are still there after a cancelled shutdown.
pub fn end_last() -> io::Result<()> {
    unsafe { SetProcessShutdownParameters(0x100, 0) }.map_err(io::Error::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::time::now_ms;

    #[test]
    fn the_session_began_in_the_past_and_stays_the_same() {
        let session = current_session().unwrap();
        assert!(session.logon_ms < now_ms());
        assert!(session.logon_ms > now_ms() - 5 * 365 * 24 * 3_600_000);
        assert_eq!(session, current_session().unwrap());
    }

    #[test]
    fn windows_is_not_going_down_while_testing() {
        assert!(!is_shutting_down());
    }
}
