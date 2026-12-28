//! Keys that Windows tells us about whichever program is being used.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::core::Result;

use crate::hotkey::Hotkey;

/// There is only one.
const ID: i32 = 1;

/// The window gets `WM_HOTKEY`. Fails if another program has these keys already. To be called by the thread of the
/// window.
pub fn register(hwnd: HWND, hotkey: Hotkey) -> Result<()> {
    let held =
        [(hotkey.ctrl, MOD_CONTROL), (hotkey.alt, MOD_ALT), (hotkey.shift, MOD_SHIFT), (hotkey.win, MOD_WIN)];
    let held = held.into_iter().filter(|(is_held, _)| *is_held);
    let held = held.fold(MOD_NOREPEAT, |all, (_, one)| HOT_KEY_MODIFIERS(all.0 | one.0));
    unsafe { RegisterHotKey(Some(hwnd), ID, held, hotkey.key.into()) }
}

/// This key together with those that are held down.
pub fn pressed(key: VIRTUAL_KEY) -> Hotkey {
    let is_down = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0.into()) } < 0;
    Hotkey {
        ctrl: is_down(VK_CONTROL),
        alt: is_down(VK_MENU),
        shift: is_down(VK_SHIFT),
        win: is_down(VK_LWIN) || is_down(VK_RWIN),
        key: key.0,
    }
}

pub fn unregister(hwnd: HWND) {
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), ID);
    }
}
