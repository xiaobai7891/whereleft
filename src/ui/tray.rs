//! The icon in the notification area and its menu.

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{LIM_SMALL, LoadIconMetric};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_SETVERSION, NOTIFYICON_VERSION_4,
    NOTIFYICONDATAW, NOTIFYICONDATAW_0, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR};

use crate::text::{Lang, Text, t};

/// Something happened to the icon; the event is in the low word of `LPARAM`.
pub const WM_TRAY: u32 = WM_APP + 3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrayCommand {
    Open,
    Restore,
    Pause,
    Quit,
}

const COMMANDS: [(TrayCommand, Text); 4] = [
    (TrayCommand::Open, Text::Open),
    (TrayCommand::Restore, Text::Restore),
    (TrayCommand::Pause, Text::PauseRecording),
    (TrayCommand::Quit, Text::Quit),
];

fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() }
}

/// Also needed again after Explorer has been restarted.
pub fn add(hwnd: HWND) {
    let mut icon = data(hwnd);
    icon.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
    icon.uCallbackMessage = WM_TRAY;
    for (slot, unit) in icon.szTip.iter_mut().zip("whereleft".encode_utf16()) {
        *slot = unit;
    }
    icon.Anonymous = NOTIFYICONDATAW_0 { uVersion: NOTIFYICON_VERSION_4 };
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default().into();
        icon.hIcon = LoadIconMetric(Some(instance), PCWSTR(1 as _), LIM_SMALL).unwrap_or_default();
        let _ = Shell_NotifyIconW(NIM_ADD, &icon);
        let _ = Shell_NotifyIconW(NIM_SETVERSION, &icon);
        let _ = DestroyIcon(icon.hIcon);
    }
}

pub fn remove(hwnd: HWND) {
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &data(hwnd));
    }
}

/// Must not be called while the application's state is borrowed.
pub fn menu(hwnd: HWND, lang: Lang, paused: bool) -> Option<TrayCommand> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for (i, (command, label)) in COMMANDS.iter().enumerate() {
            let ticked = *command == TrayCommand::Pause && paused;
            let flags = if ticked { MF_STRING | MF_CHECKED } else { MF_STRING };
            let _ = AppendMenuW(menu, flags, i + 1, &HSTRING::from(t(lang, *label)));
        }
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // without this the menu stays open when the user clicks elsewhere
        let _ = SetForegroundWindow(hwnd);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let chosen = TrackPopupMenu(menu, flags, at.x, at.y, None, hwnd, None);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        COMMANDS.get((chosen.0 as usize).wrapping_sub(1)).map(|(command, _)| *command)
    }
}
