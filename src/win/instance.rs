//! Only one copy runs per signed-in user.

use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, PostMessageW, SMTO_NORMAL,
    SendMessageTimeoutW, WM_COPYDATA,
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
    let Some(window) = other(class) else { return };
    unsafe {
        let _ = PostMessageW(Some(window), message, WPARAM(0), LPARAM(0));
    }
}

/// The same with some text, which arrives with `WM_COPYDATA` and this number.
pub fn tell_other(class: PCWSTR, number: usize, text: &str) {
    // The message stays in line while the other copy is busy, and is lost when this runs out, so wait long.
    // Sending it again instead could do it twice.
    const PATIENCE_MS: u32 = 30_000;
    let Some(window) = other(class) else { return };
    let text: Vec<u16> = text.encode_utf16().collect();
    let data = COPYDATASTRUCT {
        dwData: number,
        cbData: size_of_val(&text[..]) as u32,
        lpData: text.as_ptr().cast_mut().cast(),
    };
    let data = LPARAM(&raw const data as isize);
    unsafe {
        SendMessageTimeoutW(window, WM_COPYDATA, WPARAM(0), data, SMTO_NORMAL, PATIENCE_MS, None);
    }
}

/// What has arrived with `WM_COPYDATA`, if it has this number.
///
/// # Safety
/// `data` is what came with that message.
pub unsafe fn told(data: LPARAM, number: usize) -> Option<String> {
    const LONGEST: usize = 1 << 16;
    let data = unsafe { (data.0 as *const COPYDATASTRUCT).as_ref()? };
    let length = data.cbData as usize / 2;
    if data.dwData != number || data.lpData.is_null() || length > LONGEST {
        return None;
    }
    // nobody promises that it is aligned
    let units = (0..length).map(|i| unsafe { data.lpData.cast::<u16>().add(i).read_unaligned() });
    String::from_utf16(&units.collect::<Vec<u16>>()).ok()
}

/// The window of the copy that is running.
fn other(class: PCWSTR) -> Option<HWND> {
    // it may have been started a moment ago and have no window yet
    for _ in 0..20 {
        unsafe {
            if let Ok(window) = FindWindowW(class, None) {
                let mut process = 0;
                GetWindowThreadProcessId(window, Some(&mut process));
                let _ = AllowSetForegroundWindow(process);
                return Some(window);
            }
        }
        sleep(Duration::from_millis(100));
    }
    None
}
