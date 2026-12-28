//! An entry in the menu that File Explorer has for folders and drives. Only for the current user.

use std::io;
use std::path::Path;

use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteTreeW, RegSetKeyValueW};
use windows::core::{HSTRING, PCWSTR};

/// What the program is started with. The folder follows.
pub const FIND_IN: &str = "--find-in";

const CLASSES: &str = r"Software\Classes";
/// A folder, the empty space in one, and a drive.
const PLACES: [&str; 3] = ["Directory", r"Directory\Background", "Drive"];

/// There is one with this name, or none.
pub fn set(label: Option<&str>) -> io::Result<()> {
    set_below(CLASSES, label, &std::env::current_exe()?)
}

fn set_below(classes: &str, label: Option<&str>, exe: &Path) -> io::Result<()> {
    for place in PLACES {
        let key = format!(r"{classes}\{place}\shell\whereleft");
        match label {
            Some(label) => {
                let exe = exe.display();
                write(&key, None, label)?;
                write(&key, Some("Icon"), &format!("\"{exe}\""))?;
                write(&format!(r"{key}\command"), None, &format!("\"{exe}\" {FIND_IN} \"%V\""))?;
            }
            None => match unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key)) } {
                ERROR_FILE_NOT_FOUND => {}
                code => code.ok()?,
            },
        }
    }
    Ok(())
}

fn write(key: &str, name: Option<&str>, text: &str) -> io::Result<()> {
    let data: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let name = name.map(HSTRING::from);
    let name = name.as_ref().map_or(PCWSTR::null(), |name| PCWSTR(name.as_ptr()));
    let size = size_of_val(&data[..]) as u32;
    let code = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            name,
            REG_SZ.0,
            Some(data.as_ptr().cast()),
            size,
        )
    };
    code.ok().map_err(io::Error::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};

    fn read(key: &str, name: &str) -> Option<String> {
        let mut data = [0u16; 500];
        let mut size = size_of_val(&data) as u32;
        let (key, name) = (HSTRING::from(key), HSTRING::from(name));
        let out = Some(data.as_mut_ptr().cast());
        let code = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, &key, &name, RRF_RT_REG_SZ, None, out, Some(&mut size))
        };
        code.is_ok().then(|| String::from_utf16_lossy(&data[..size as usize / 2 - 1]))
    }

    #[test]
    fn it_is_there_for_folders_and_drives_and_leaves_nothing_behind() {
        let test = format!(r"Software\whereleft-test-{}", std::process::id());
        let exe = Path::new(r"D:\my tools\whereleft.exe");
        set_below(&test, None, exe).unwrap();
        for label in ["Search", "在 WhereLeft 中搜索"] {
            set_below(&test, Some(label), exe).unwrap();
            for place in ["Directory", r"Directory\Background", "Drive"] {
                let key = format!(r"{test}\{place}\shell\whereleft");
                assert_eq!(read(&key, "").as_deref(), Some(label));
                assert_eq!(read(&key, "Icon").as_deref(), Some(r#""D:\my tools\whereleft.exe""#));
                let command = r#""D:\my tools\whereleft.exe" --find-in "%V""#;
                assert_eq!(read(&format!(r"{key}\command"), "").as_deref(), Some(command));
            }
        }
        // somebody else's entry stays
        write(&format!(r"{test}\Drive\shell\other"), None, "keep me").unwrap();
        set_below(&test, None, exe).unwrap();
        assert_eq!(read(&format!(r"{test}\Drive\shell\whereleft\command"), ""), None);
        assert_eq!(read(&format!(r"{test}\Drive\shell\other"), "").as_deref(), Some("keep me"));
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(test)) }.ok().unwrap();
    }
}
