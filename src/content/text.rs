//! Turns the bytes of a file into text.

use std::borrow::Cow;

use windows::Win32::Globalization::{
    CP_ACP, GetACP, MB_ERR_INVALID_CHARS, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar,
};

/// Whoever looks at this much knows whether it is text.
pub const HEAD: usize = 8 << 10;

/// Which of the two bytes of a letter comes first.
#[derive(Clone, Copy, PartialEq)]
enum Wide {
    Little,
    Big,
}

/// Nothing if it does not look like text. `head` is how a file begins.
pub fn is_text(head: &[u8]) -> bool {
    head.starts_with(&[0xff, 0xfe])
        || head.starts_with(&[0xfe, 0xff])
        || !head.contains(&0)
        || wide(head).is_some()
}

/// English and code in UTF-16, without the mark that says so: every other byte is 0.
fn wide(head: &[u8]) -> Option<Wide> {
    let (pairs, _) = head.as_chunks::<2>();
    let zeros = |place: usize| pairs.iter().filter(|pair| pair[place] == 0).count() * 10;
    let (first, second, all) = (zeros(0), zeros(1), pairs.len());
    if second > 7 * all && first < all {
        Some(Wide::Little)
    } else if first > 7 * all && second < all {
        Some(Wide::Big)
    } else {
        None
    }
}

/// Nothing if it is no text.
pub fn decode(bytes: &[u8]) -> Option<Cow<'_, str>> {
    let head = &bytes[..bytes.len().min(HEAD)];
    let (wide, rest) = match bytes {
        [0xff, 0xfe, rest @ ..] => (Some(Wide::Little), rest),
        [0xfe, 0xff, rest @ ..] => (Some(Wide::Big), rest),
        [0xef, 0xbb, 0xbf, rest @ ..] => (None, rest),
        _ if head.contains(&0) => (Some(wide(head)?), bytes),
        _ => (None, bytes),
    };
    if let Some(order) = wide {
        let read = if order == Wide::Little { u16::from_le_bytes } else { u16::from_be_bytes };
        let units: Vec<u16> = rest.as_chunks().0.iter().map(|pair| read(*pair)).collect();
        return Some(Cow::Owned(String::from_utf16_lossy(&units)));
    }
    Some(match std::str::from_utf8(rest) {
        Ok(text) => Cow::Borrowed(text),
        Err(_) => in_code_page(rest).map_or_else(|| String::from_utf8_lossy(rest), Cow::Owned),
    })
}

/// Most of what is not in Unicode here is in GBK, and everything else in what this computer uses for that.
fn in_code_page(bytes: &[u8]) -> Option<String> {
    const GB18030: u32 = 54_936;
    const UTF_8: u32 = 65_001;
    let strict = convert(bytes, GB18030, MB_ERR_INVALID_CHARS);
    strict.or_else(|| convert(bytes, CP_ACP, Default::default()).filter(|_| unsafe { GetACP() } != UTF_8))
}

fn convert(bytes: &[u8], code_page: u32, flags: MULTI_BYTE_TO_WIDE_CHAR_FLAGS) -> Option<String> {
    // no letter takes less than a byte
    let mut units = vec![0; bytes.len()];
    let length = unsafe { MultiByteToWideChar(code_page, flags, bytes, Some(&mut units)) };
    (length > 0).then(|| String::from_utf16_lossy(&units[..length as usize]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_usual_encoding_can_be_read() {
        const TEXT: &str = "fn main() { // 主函数 🎉\r\n}\r\n";
        let units = |mark: bool| mark.then_some(0xfeff).into_iter().chain(TEXT.encode_utf16());
        let ascii: Vec<u8> = "plain text, nothing else".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let little: Vec<u8> = units(true).flat_map(u16::to_le_bytes).collect();
        let big: Vec<u8> = units(true).flat_map(u16::to_be_bytes).collect();
        let marked = [&[0xef, 0xbb, 0xbf], TEXT.as_bytes()].concat();
        for bytes in [TEXT.as_bytes(), &little, &big, &marked] {
            assert!(is_text(&bytes[..bytes.len().min(HEAD)]));
            assert_eq!(decode(bytes).unwrap(), TEXT);
        }
        assert_eq!(decode(&ascii).unwrap(), "plain text, nothing else");
        let gbk = [b"// ", &[0xb6, 0xa9, 0xb5, 0xa5][..], b" order\n"].concat();
        assert_eq!(decode(&gbk).unwrap(), "// 订单 order\n");
        assert_eq!(decode(b"").unwrap(), "");
    }

    #[test]
    fn what_is_no_text_is_left_out() {
        assert!(!is_text(b"MZ\x90\0\x03\0\0\0\x04\0\0\0\xff\xff\0\0"));
        assert_eq!(decode(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x02\0"), None);
        assert_eq!(decode(&[0; 100]), None);
        // a few wrong letters do not make it useless
        let damaged = [b"needle ", &[0xff, 0xff, 0xff][..], b" needle"].concat();
        assert!(decode(&damaged).unwrap().starts_with("needle"));
    }
}
