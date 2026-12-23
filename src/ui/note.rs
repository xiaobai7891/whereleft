//! The text box for a folder's note. It lies on top of the row and has the keyboard until it is left.

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Controls::{EM_LIMITTEXT, EM_SETSEL};
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VIRTUAL_KEY, VK_ESCAPE, VK_RETURN, VK_TAB};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Result};

use super::search;

/// Sent to the parent when the user is done; `WPARAM` is 0 when nothing should be saved.
/// Can come twice, because the box also loses the focus when it is closed with a key.
pub const WM_NOTE_DONE: u32 = WM_APP + 5;

const LONGEST: usize = 200;

pub fn create(parent: HWND, instance: HINSTANCE) -> Result<HWND> {
    let hwnd = search::text_box(parent, instance)?;
    unsafe {
        SendMessageW(hwnd, EM_LIMITTEXT, Some(WPARAM(LONGEST)), None);
        SetWindowSubclass(hwnd, Some(subclass), 1, 0).ok()?;
    }
    Ok(hwnd)
}

pub fn set_text(hwnd: HWND, text: &str) {
    unsafe {
        let _ = SetWindowTextW(hwnd, &HSTRING::from(text));
        SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
    }
}

pub fn show(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNA);
        let _ = SetFocus(Some(hwnd));
    }
}

pub fn hide(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

extern "system" fn subclass(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
    let done = |save: bool| unsafe {
        if let Ok(parent) = GetParent(hwnd) {
            SendMessageW(parent, WM_NOTE_DONE, Some(WPARAM(save as usize)), None);
        }
    };
    match message {
        WM_KEYDOWN => match VIRTUAL_KEY(w.0 as u16) {
            VK_RETURN | VK_TAB => {
                done(true);
                return LRESULT(0);
            }
            VK_ESCAPE => {
                done(false);
                return LRESULT(0);
            }
            _ => {}
        },
        // the characters of these keys and of Ctrl+F; the box would beep
        WM_CHAR if matches!(w.0, 0x06 | 0x09 | 0x0a | 0x0d | 0x1b) => return LRESULT(0),
        WM_KILLFOCUS => {
            let result = unsafe { DefSubclassProc(hwnd, message, w, l) };
            done(true);
            return result;
        }
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, message, w, l) }
}
