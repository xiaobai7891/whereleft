//! The menu and the properties that File Explorer has for files. Other programs add to both, and what they load may
//! crash or never return. That is why it happens in another copy of this program.

use std::cell::RefCell;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{OleFlushClipboard, OleInitialize};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_SHIFT};
use windows::Win32::UI::Shell::{
    CMF_EXTENDEDVERBS, CMF_NORMAL, CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX,
    IContextMenu, IContextMenu2, IContextMenu3, SEE_MASK_UNICODE,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Interface, PCSTR, PCWSTR, Result, s, w};

use super::files;
use super::window::pid_of;

/// Followed by what is wanted, for the other copy. It gets the files through its standard input.
pub const TASK: &str = "--shell-menu";
const MENU: &str = "menu";
const PROPERTIES: &str = "properties";

/// The whole menu at the mouse pointer, or only the properties. The user does the rest in the other copy.
pub fn start(is_menu: bool, paths: &[PathBuf]) -> io::Result<()> {
    let what = if is_menu { MENU } else { PROPERTIES };
    let mut other =
        Command::new(std::env::current_exe()?).args([TASK, what]).stdin(Stdio::piped()).spawn()?;
    unsafe {
        // or its menu would stay open when the user clicks somewhere else
        let _ = AllowSetForegroundWindow(other.id());
    }
    other.stdin.take().map_or(Ok(()), |mut input| input.write_all(&pack(paths)))
}

/// Every name is kept as it is, even if it is no proper text.
fn pack(paths: &[PathBuf]) -> Vec<u8> {
    let units = paths.iter().flat_map(|path| path.as_os_str().encode_wide().chain([0]));
    units.flat_map(u16::to_le_bytes).collect()
}

fn unpack(bytes: &[u8]) -> Vec<PathBuf> {
    let units: Vec<u16> = bytes.as_chunks().0.iter().map(|unit| u16::from_le_bytes(*unit)).collect();
    let paths = units.split(|unit| *unit == 0).filter(|path| !path.is_empty());
    paths.map(|path| OsString::from_wide(path).into()).collect()
}

thread_local! {
    /// The menu that is open. Some of its items draw themselves.
    static OPEN: RefCell<Option<IContextMenu>> = const { RefCell::new(None) };
}

/// What the other copy does. Returns its exit code.
pub fn run(what: &str) -> i32 {
    let mut input = vec![];
    let read = io::stdin().read_to_end(&mut input).is_ok();
    let shown = read && show(what == MENU, &unpack(&input)).is_ok();
    i32::from(!shown)
}

fn show(is_menu: bool, paths: &[PathBuf]) -> Result<()> {
    unsafe {
        OleInitialize(None)?;
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        let owner = window(at)?;
        let _ = SetForegroundWindow(owner);
        if !is_menu && !files::are_together(paths.iter().map(PathBuf::as_path)) {
            let shown = files::show_properties(paths);
            wait_for_windows(owner);
            return shown;
        }
        let items = files::menu(paths)?;
        let menu = CreatePopupMenu()?;
        const FIRST: u32 = 1;
        const LAST: u32 = 0x7fff;
        let is_extended = GetKeyState(VK_SHIFT.0.into()) < 0;
        let flags = if is_extended { CMF_NORMAL | CMF_EXTENDEDVERBS } else { CMF_NORMAL };
        items.QueryContextMenu(menu, 0, FIRST, LAST, flags).ok()?;
        let verb = if is_menu {
            OPEN.set(Some(items.clone()));
            let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON;
            let chosen = TrackPopupMenuEx(menu, flags.0, at.x, at.y, owner, None).0 as u32;
            OPEN.set(None);
            if chosen < FIRST {
                return Ok(());
            }
            let place = (chosen - FIRST) as usize;
            (PCSTR(place as _), PCWSTR(place as _))
        } else {
            (s!("properties"), w!("properties"))
        };
        let order = CMINVOKECOMMANDINFOEX {
            cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
            fMask: SEE_MASK_UNICODE | CMIC_MASK_PTINVOKE,
            hwnd: owner,
            lpVerb: verb.0,
            lpVerbW: verb.1,
            nShow: SW_SHOWNORMAL.0,
            ptInvoke: at,
            ..Default::default()
        };
        let done = items.InvokeCommand((&raw const order).cast::<CMINVOKECOMMANDINFO>());
        wait_for_windows(owner);
        // what was copied is still wanted after the end of this copy
        let _ = OleFlushClipboard();
        done
    }
}

/// Goes on until the user has closed everything that was opened.
fn wait_for_windows(owner: HWND) {
    /// Some take a moment to appear.
    const PATIENCE: Duration = Duration::from_secs(2);
    let mut last = Instant::now();
    let mut message = MSG::default();
    unsafe {
        // wakes up the loop
        SetTimer(Some(owner), 1, 200, None);
        while last.elapsed() < PATIENCE && GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
            if has_windows() {
                last = Instant::now();
            }
        }
    }
}

/// Whether this program has any on the screen.
fn has_windows() -> bool {
    extern "system" fn look(hwnd: HWND, found: LPARAM) -> BOOL {
        let is_ours = pid_of(hwnd) == std::process::id() && unsafe { IsWindowVisible(hwnd) }.as_bool();
        if is_ours {
            unsafe { *(found.0 as *mut bool) = true };
        }
        (!is_ours).into()
    }
    let mut found = false;
    unsafe {
        let _ = EnumWindows(Some(look), LPARAM(&raw mut found as isize));
    }
    found
}

/// Nobody can see it, but a menu and the properties need one.
fn window(at: POINT) -> Result<HWND> {
    const CLASS: PCWSTR = w!("whereleft.shellmenu");
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        });
        let (style, name) = (WS_EX_TOOLWINDOW, w!("whereleft"));
        CreateWindowExW(style, CLASS, name, WS_POPUP, at.x, at.y, 0, 0, None, None, Some(instance), None)
    }
}

extern "system" fn wndproc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if matches!(message, WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR) {
        let open = OPEN.with_borrow(Clone::clone);
        if let Some(menu) = open.as_ref().and_then(|menu| menu.cast::<IContextMenu3>().ok()) {
            let mut result = LRESULT(0);
            if unsafe { menu.HandleMenuMsg2(message, w, l, Some(&mut result)) }.is_ok() {
                return result;
            }
        } else if let Some(menu) = open.as_ref().and_then(|menu| menu.cast::<IContextMenu2>().ok())
            && unsafe { menu.HandleMenuMsg(message, w, l) }.is_ok()
        {
            return LRESULT(0);
        }
    }
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_arrives_as_it_is() {
        let odd = OsString::from_wide(&[0x45, 0x3a, 0x5c, 0xd800, 0x20]);
        let paths = [r"E:\订单 系统\a.txt".into(), PathBuf::from(odd), r"C:\".into()];
        assert_eq!(unpack(&pack(&paths)), paths);
        assert!(unpack(&[]).is_empty() && unpack(&[0, 0, 0]).is_empty());
    }
}
