//! Only one copy runs per signed-in user.

use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LPARAM, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, PostMessageW,
};
use windows::core::{PCWSTR, w};

/// `None` when another copy is already running. The handle is meant to live as long as the program.
pub fn claim() -> Option<HANDLE> {
    unsafe {
        let mutex = CreateMutexW(None, false, w!(r"Local\whereleft.single-instance"));
        let taken = GetLastError() == ERROR_ALREADY_EXISTS;
        // a copy started as administrator denies access, which also means that it exists
        mutex.ok().filter(|_| !taken)
    }
}

/// Sends a message to the running copy's window and lets it come to the front.
pub fn notify_other(class: PCWSTR, message: u32) {
    // it may have been started a moment ago and have no window yet
    for _ in 0..20 {
        unsafe {
            if let Ok(window) = FindWindowW(class, None) {
                let mut process = 0;
                GetWindowThreadProcessId(window, Some(&mut process));
                let _ = AllowSetForegroundWindow(process);
                let _ = PostMessageW(Some(window), message, WPARAM(0), LPARAM(0));
                return;
            }
        }
        sleep(Duration::from_millis(100));
    }
}
