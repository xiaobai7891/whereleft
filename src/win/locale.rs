//! Languages and regions, by names such as `en-US`.

use std::io;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::Globalization::{
    GetLocaleInfoEx, GetUserDefaultLocaleName, IsValidLocaleName, LOCALE_ALLOW_NEUTRAL_NAMES,
    LOCALE_SNATIVEDISPLAYNAME, LocaleNameToLCID,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_ALL_ACCESS, REG_MULTI_SZ, REG_SZ, REG_VALUE_TYPE, RegCloseKey,
    RegDeleteKeyValueW, RegEnumValueW, RegOpenKeyExW, RegSetKeyValueW,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

const REGION: PCWSTR = w!(r"Control Panel\International");
const DESKTOP: PCWSTR = w!(r"Control Panel\Desktop");
/// The languages of windows and messages, the first one that is installed.
const LANGUAGES: &str = "PreferredUILanguages";

/// That of the user, whatever language Windows itself speaks.
pub fn current() -> String {
    let mut name = [0u16; 85];
    let length = unsafe { GetUserDefaultLocaleName(&mut name) } as usize;
    String::from_utf16_lossy(&name[..length.saturating_sub(1)])
}

pub fn is_known(name: &str) -> bool {
    // an underscore would stand for another order of words
    let is_plain = name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    is_plain && !name.is_empty() && unsafe { IsValidLocaleName(&HSTRING::from(name)) }.as_bool()
}

/// What the people there call it themselves.
pub fn display_name(name: &str) -> String {
    let mut text = [0u16; 256];
    let length = unsafe { GetLocaleInfoEx(&HSTRING::from(name), LOCALE_SNATIVEDISPLAYNAME, Some(&mut text)) };
    let length = (length as usize).saturating_sub(1);
    if length == 0 { name.into() } else { String::from_utf16_lossy(&text[..length]) }
}

/// For the account this runs under, for programs that start from now on. With `with_language` they speak the
/// language too, if it is installed.
pub fn set(name: &str, with_language: bool) -> io::Result<()> {
    // formats that were set on their own would stay otherwise
    for value in values(REGION)? {
        delete(REGION, &value)?;
    }
    let number = unsafe { LocaleNameToLCID(&HSTRING::from(name), LOCALE_ALLOW_NEUTRAL_NAMES) };
    write(REGION, "Locale", REG_SZ, &format!("{number:08x}\0"))?;
    write(REGION, "LocaleName", REG_SZ, &format!("{name}\0"))?;
    if with_language {
        write(DESKTOP, LANGUAGES, REG_MULTI_SZ, &format!("{name}\0\0"))
    } else {
        delete(DESKTOP, &HSTRING::from(LANGUAGES))
    }
}

fn write(key: PCWSTR, name: &str, kind: REG_VALUE_TYPE, text: &str) -> io::Result<()> {
    let data: Vec<u16> = text.encode_utf16().collect();
    let size = size_of_val(data.as_slice()) as u32;
    let data = Some(data.as_ptr().cast());
    let code = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key, &HSTRING::from(name), kind.0, data, size) };
    code.ok().map_err(io::Error::from)
}

fn delete(key: PCWSTR, name: &HSTRING) -> io::Result<()> {
    match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key, name) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        code => code.ok().map_err(io::Error::from),
    }
}

fn values(key: PCWSTR) -> io::Result<Vec<HSTRING>> {
    let mut opened = HKEY::default();
    let mut names = vec![];
    unsafe {
        RegOpenKeyExW(HKEY_CURRENT_USER, key, None, KEY_ALL_ACCESS, &mut opened).ok()?;
        loop {
            let mut name = [0u16; 256];
            let mut length = name.len() as u32;
            let buffer = Some(PWSTR(name.as_mut_ptr()));
            let code = RegEnumValueW(opened, names.len() as u32, buffer, &mut length, None, None, None, None);
            if code != ERROR_SUCCESS {
                break;
            }
            names.push(HSTRING::from_wide(&name[..length as usize]));
        }
        let _ = RegCloseKey(opened);
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_places_are_known() {
        assert!(is_known(&current()));
        assert!(is_known("en-US") && is_known("pt-BR"));
        for wrong in ["", "english", "en_US", "12345678901234567890"] {
            assert!(!is_known(wrong), "{wrong}");
        }
        assert_eq!(display_name("en-US"), "English (United States)");
        assert_eq!(display_name("nonsense"), "nonsense");
    }
}
