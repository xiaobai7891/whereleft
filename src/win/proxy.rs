//! The proxy server from the settings of Windows.

use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW};
use windows::core::{PCWSTR, w};

const KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings");

/// As it is written there; `None` when it is turned off.
pub fn system() -> Option<String> {
    let mut on = 0u32;
    let mut text = [0u16; 1024];
    let (mut on_size, mut text_size) = (size_of::<u32>() as u32, size_of_val(&text) as u32);
    unsafe {
        let (on, on_size) = (Some((&raw mut on).cast()), Some(&raw mut on_size));
        RegGetValueW(HKEY_CURRENT_USER, KEY, w!("ProxyEnable"), RRF_RT_REG_DWORD, None, on, on_size)
            .ok()
            .ok()?;
        let (text, text_size) = (Some((&raw mut text).cast()), Some(&raw mut text_size));
        RegGetValueW(HKEY_CURRENT_USER, KEY, w!("ProxyServer"), RRF_RT_REG_SZ, None, text, text_size)
            .ok()
            .ok()?;
    }
    let length = text.iter().position(|unit| *unit == 0).unwrap_or(text.len());
    (on != 0 && length > 0).then(|| String::from_utf16_lossy(&text[..length]))
}
