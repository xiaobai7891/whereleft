//! The icon in the notification area and its menu.

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{LIM_SMALL, LoadIconMetric};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NOTIFYICON_VERSION_4, NOTIFYICONDATAW, NOTIFYICONDATAW_0, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR};

use crate::text::{self, Lang, Text, t};

/// Something happened to the icon; the event is in the low word of `LPARAM`.
pub const WM_TRAY: u32 = WM_APP + 3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrayCommand {
    NextWaiting,
    Open,
    Restore,
    Mute,
    Pause,
    Quit,
}

/// The numbers of the icons in the program.
const USUAL: usize = 1;
const WAITING: usize = 2;

/// What the icon and its menu say.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Status {
    pub lang: Lang,
    /// Sessions that wait for the user.
    pub waiting: usize,
    pub muted: bool,
    pub paused: bool,
}

impl Status {
    fn tip(&self) -> String {
        match self.waiting {
            0 => "whereleft".into(),
            waiting => format!("whereleft · {}", text::counted(self.lang, Text::Waiting, waiting)),
        }
    }

    /// Every line of the menu, and whether it is ticked.
    fn commands(&self) -> Vec<(TrayCommand, String, bool)> {
        let next = (self.waiting > 0).then(|| {
            (TrayCommand::NextWaiting, text::counted(self.lang, Text::NextWaiting, self.waiting), false)
        });
        let others = [
            (TrayCommand::Open, Text::Open, false),
            (TrayCommand::Restore, Text::Restore, false),
            (TrayCommand::Mute, Text::MuteForAnHour, self.muted),
            (TrayCommand::Pause, Text::PauseRecording, self.paused),
            (TrayCommand::Quit, Text::Quit, false),
        ];
        let others =
            others.map(|(command, label, ticked)| (command, t(self.lang, label).to_string(), ticked));
        next.into_iter().chain(others).collect()
    }
}

fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() }
}

/// Also needed again after Explorer has been restarted.
pub fn add(hwnd: HWND, status: Status) {
    put(hwnd, status, true);
}

pub fn update(hwnd: HWND, status: Status) {
    put(hwnd, status, false);
}

fn put(hwnd: HWND, status: Status, is_new: bool) {
    let mut icon = data(hwnd);
    icon.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
    icon.uCallbackMessage = WM_TRAY;
    // the last one stays 0
    let room = icon.szTip.len() - 1;
    for (slot, unit) in icon.szTip[..room].iter_mut().zip(status.tip().encode_utf16()) {
        *slot = unit;
    }
    icon.Anonymous = NOTIFYICONDATAW_0 { uVersion: NOTIFYICON_VERSION_4 };
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default().into();
        let picture = PCWSTR(if status.waiting > 0 { WAITING } else { USUAL } as _);
        icon.hIcon = LoadIconMetric(Some(instance), picture, LIM_SMALL).unwrap_or_default();
        let _ = Shell_NotifyIconW(if is_new { NIM_ADD } else { NIM_MODIFY }, &icon);
        if is_new {
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &icon);
        }
        let _ = DestroyIcon(icon.hIcon);
    }
}

pub fn remove(hwnd: HWND) {
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &data(hwnd));
    }
}

/// Must not be called while the application's state is borrowed.
pub fn menu(hwnd: HWND, status: Status) -> Option<TrayCommand> {
    let commands = status.commands();
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for (i, (_, label, ticked)) in commands.iter().enumerate() {
            let flags = if *ticked { MF_STRING | MF_CHECKED } else { MF_STRING };
            let _ = AppendMenuW(menu, flags, i + 1, &HSTRING::from(label));
        }
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // without this the menu stays open when the user clicks elsewhere
        let _ = SetForegroundWindow(hwnd);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let chosen = TrackPopupMenu(menu, flags, at.x, at.y, None, hwnd, None);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        commands.get((chosen.0 as usize).wrapping_sub(1)).map(|(command, ..)| *command)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn those_that_wait_come_first_in_the_menu() {
        let mut status = Status { lang: Lang::Zh, waiting: 0, muted: true, paused: false };
        let first = |status: Status| status.commands().remove(0);
        assert_eq!((status.tip().as_str(), first(status).0), ("whereleft", TrayCommand::Open));
        let ticked = status.commands().into_iter().filter(|(.., ticked)| *ticked);
        assert_eq!(ticked.map(|(command, ..)| command).collect::<Vec<_>>(), [TrayCommand::Mute]);
        status.waiting = 2;
        assert_eq!(status.tip(), "whereleft · 待处理 (2)");
        assert_eq!(first(status), (TrayCommand::NextWaiting, "下一个待处理 (2)".into(), false));
    }
}
