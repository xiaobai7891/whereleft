//! Starting together with Windows, through the current user's `Run` key.

use std::io;
use std::path::Path;

use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_ROUTINE_FLAGS, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW,
    RegGetValueW, RegSetKeyValueW,
};
use windows::core::{PCWSTR, w};

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
/// Where the Task Manager remembers which entries the user has switched off.
const APPROVED: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
const NAME: PCWSTR = w!("whereleft");

pub fn command_line(exe: &Path) -> String {
    format!("\"{}\" --tray", exe.display())
}

pub fn is_enabled() -> bool {
    read(RUN, RRF_RT_REG_SZ).is_some()
        && !switched_off(&read(APPROVED, RRF_RT_REG_BINARY).unwrap_or_default())
}

pub fn set_enabled(on: bool) -> io::Result<()> {
    // an earlier "off" in the Task Manager would win over the entry itself
    delete(APPROVED)?;
    if on { write(&std::env::current_exe()?) } else { delete(RUN) }
}

/// Follows the program when it has been moved.
pub fn refresh_path() -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let expected: Vec<u8> = wide(&command_line(&exe));
    match read(RUN, RRF_RT_REG_SZ) {
        Some(entry) if entry != expected => write(&exe),
        _ => Ok(()),
    }
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

fn write(exe: &Path) -> io::Result<()> {
    let data = wide(&command_line(exe));
    let code = unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, RUN, NAME, REG_SZ.0, Some(data.as_ptr().cast()), data.len() as u32)
    };
    code.ok().map_err(io::Error::from)
}

fn delete(key: PCWSTR) -> io::Result<()> {
    match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key, NAME) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        code => code.ok().map_err(io::Error::from),
    }
}

fn read(key: PCWSTR, kind: REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
    let mut data = vec![0u8; 2048];
    let mut size = data.len() as u32;
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            NAME,
            kind,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    data.truncate(size as usize);
    code.is_ok().then_some(data)
}

/// An odd first byte means switched off.
fn switched_off(approved: &[u8]) -> bool {
    approved.first().is_some_and(|state| state % 2 == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_line_is_quoted() {
        let exe = Path::new(r"C:\Program Files\whereleft\whereleft.exe");
        assert_eq!(command_line(exe), r#""C:\Program Files\whereleft\whereleft.exe" --tray"#);
    }

    #[test]
    fn task_manager_switch_is_understood() {
        assert!(switched_off(&[3, 0, 0, 0, 0x12, 0x34]));
        assert!(!switched_off(&[2, 0, 0, 0, 0, 0]));
        assert!(!switched_off(&[6, 0, 0, 0]));
        assert!(!switched_off(&[]));
    }
}
