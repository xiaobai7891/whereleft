//! Encryption with the key that Windows keeps for the user. Nobody else can read what was saved, on this
//! computer or on another one.

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, CRYPT_INTEGER_BLOB, CRYPTPROTECT_LOCAL_MACHINE,
    CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

/// As hexadecimal digits.
pub fn protect(text: &str) -> Option<String> {
    protect_with(text, 0)
}

/// For a moment, to hand it to another user of this computer. Any of them can read it.
pub fn protect_for_computer(text: &str) -> Option<String> {
    protect_with(text, CRYPTPROTECT_LOCAL_MACHINE)
}

fn protect_with(text: &str, flags: u32) -> Option<String> {
    let encrypted = convert(text.as_bytes(), |from, to| unsafe {
        CryptProtectData(from, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN | flags, to)
    })?;
    Some(encrypted.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// `None` for whatever this user has not saved on this computer.
pub fn reveal(stored: &str) -> Option<String> {
    let digits = stored.as_bytes();
    if digits.is_empty() || !digits.len().is_multiple_of(2) || !digits.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&stored[i..i + 2], 16).ok();
    let encrypted: Vec<u8> = (0..stored.len()).step_by(2).map(byte).collect::<Option<_>>()?;
    let text = convert(&encrypted, |from, to| unsafe {
        CryptUnprotectData(from, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, to)
    })?;
    String::from_utf8(text).ok()
}

/// Numbers nobody can guess.
pub fn random<const N: usize>() -> [u32; N] {
    let mut numbers = [0; N];
    let bytes = unsafe { std::slice::from_raw_parts_mut(numbers.as_mut_ptr().cast(), N * size_of::<u32>()) };
    let result = unsafe { BCryptGenRandom(None, bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    assert!(result.is_ok(), "no random numbers");
    numbers
}

fn convert(
    data: &[u8],
    work: impl FnOnce(*const CRYPT_INTEGER_BLOB, *mut CRYPT_INTEGER_BLOB) -> windows::core::Result<()>,
) -> Option<Vec<u8>> {
    let from = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr().cast_mut() };
    let mut to = CRYPT_INTEGER_BLOB::default();
    work(&from, &mut to).ok()?;
    unsafe {
        let copy = std::slice::from_raw_parts(to.pbData, to.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(to.pbData.cast())));
        Some(copy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_saved_here_can_be_read_again() {
        let stored = protect("123:密钥").unwrap();
        assert_eq!(reveal(&stored).as_deref(), Some("123:密钥"));
        assert!(!stored.contains("123:") && stored.is_ascii());
        assert_eq!(reveal(&protect_for_computer("123").unwrap()).as_deref(), Some("123"));
        // changed, cut off, or never encrypted at all
        let last = if stored.ends_with('0') { "1" } else { "0" };
        let changed = format!("{}{last}", &stored[..stored.len() - 1]);
        for other in [changed.as_str(), &stored[..40], &stored[1..], "123:密钥", "密钥", ""] {
            assert_eq!(reveal(other), None, "{other}");
        }
    }
}
