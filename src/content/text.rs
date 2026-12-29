//! Turns the bytes of a file into text.

use std::char::{REPLACEMENT_CHARACTER, decode_utf16};

use windows::Win32::Globalization::{
    CP_ACP, GetACP, MB_ERR_INVALID_CHARS, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar,
};

/// Whoever looks at this much knows whether it is text.
pub const HEAD: usize = 8 << 10;

#[derive(Clone, Copy, PartialEq)]
enum Encoding {
    /// UTF-16, and which of the two bytes of a letter comes first.
    Little,
    Big,
    /// UTF-8 with the mark that says so.
    Marked,
    /// UTF-8 or something older.
    Bytes,
}

/// Nothing if it does not look like text. `head` is how a file begins.
fn encoding(head: &[u8]) -> Option<Encoding> {
    let zeros = head.iter().filter(|byte| **byte == 0).count();
    match head {
        [0xff, 0xfe, ..] => Some(Encoding::Little),
        [0xfe, 0xff, ..] => Some(Encoding::Big),
        [0xef, 0xbb, 0xbf, ..] => Some(Encoding::Marked),
        _ if zeros == 0 => Some(Encoding::Bytes),
        _ => wide(head).or_else(|| {
            // a program has crashed while it wrote this, for example
            let has_few = zeros <= 1 + head.len() / 1_024;
            let is_utf8 =
                std::str::from_utf8(head).map_or_else(|error| error.error_len().is_none(), |_| true);
            (has_few && is_utf8).then_some(Encoding::Bytes)
        }),
    }
}

pub fn is_text(head: &[u8]) -> bool {
    encoding(head).is_some()
}

/// UTF-16 without a mark: nearly everything is a usual letter.
fn wide(head: &[u8]) -> Option<Encoding> {
    let (pairs, _) = head.as_chunks::<2>();
    let judge = |encoding: Encoding| {
        let units = || pairs.iter().map(|pair| unit(encoding, *pair));
        let is_ascii = |unit: &u16| matches!(unit, 0x09..=0x0d | 0x20..=0x7e);
        let is_other = |unit: &u16| matches!(unit, 0xa1..=0x17f | 0x2010..=0x203b | 0x3000..=0x30ff | 0x4e00..=0x9fff | 0xff01..=0xff5e);
        let ascii = units().filter(is_ascii).count();
        let usual = ascii + units().filter(is_other).count();
        (usual * 20 >= pairs.len() * 19).then_some((ascii, encoding))
    };
    // English the wrong way round looks like Chinese
    let orders = [Encoding::Little, Encoding::Big].into_iter().filter_map(judge);
    orders.max_by_key(|(ascii, _)| *ascii).map(|(_, encoding)| encoding)
}

fn unit(encoding: Encoding, pair: [u8; 2]) -> u16 {
    if encoding == Encoding::Big { u16::from_be_bytes(pair) } else { u16::from_le_bytes(pair) }
}

fn letters(units: impl Iterator<Item = u16>) -> impl Iterator<Item = char> {
    decode_utf16(units).map(|letter| letter.unwrap_or(REPLACEMENT_CHARACTER))
}

/// Nothing if it is no text.
pub fn decode(bytes: Vec<u8>) -> Option<String> {
    let encoding = encoding(&bytes[..bytes.len().min(HEAD)])?;
    if matches!(encoding, Encoding::Little | Encoding::Big) {
        let units = bytes.as_chunks().0.iter().map(|pair| unit(encoding, *pair));
        const MARK: u16 = 0xfeff;
        return Some(letters(units.skip_while(|unit| *unit == MARK)).collect());
    }
    let mut text = String::from_utf8(bytes).unwrap_or_else(|error| {
        let bytes = error.into_bytes();
        let is_utf8 = encoding == Encoding::Marked || is_mostly_utf8(&bytes);
        let other = if is_utf8 { None } else { in_code_page(&bytes) };
        other.unwrap_or_else(|| String::from_utf8_lossy(&bytes).into_owned())
    });
    if encoding == Encoding::Marked {
        text.remove(0);
    }
    Some(text)
}

/// A few bytes are wrong, because a letter was cut in two for example. Text in another encoding has hardly any
/// letters that make sense.
fn is_mostly_utf8(bytes: &[u8]) -> bool {
    let (mut good, mut bad) = (0, 0);
    for chunk in bytes.utf8_chunks() {
        good += chunk.valid().chars().filter(|letter| !letter.is_ascii()).count();
        bad += usize::from(!chunk.invalid().is_empty());
    }
    good >= 2 * bad
}

/// Most of what is not in Unicode here is in GBK, and everything else in what this computer uses for that.
fn in_code_page(bytes: &[u8]) -> Option<String> {
    const GB18030: u32 = 54_936;
    const UTF_8: u32 = 65_001;
    let strict = convert(bytes, GB18030, MB_ERR_INVALID_CHARS);
    strict.or_else(|| convert(bytes, CP_ACP, Default::default()).filter(|_| unsafe { GetACP() } != UTF_8))
}

/// Piece by piece, because all of it can take a lot of memory.
fn convert(bytes: &[u8], code_page: u32, flags: MULTI_BYTE_TO_WIDE_CHAR_FLAGS) -> Option<String> {
    const PIECE: usize = 64 << 10;
    let (mut text, mut units, mut rest) = (String::with_capacity(bytes.len()), vec![], bytes);
    while !rest.is_empty() {
        // no letter has a line break in it
        let end = rest.iter().skip(PIECE).position(|byte| *byte == b'\n');
        let (piece, others) = rest.split_at(end.map_or(rest.len(), |at| PIECE + at + 1));
        // no letter takes less than a byte
        units.resize(piece.len(), 0);
        let length = unsafe { MultiByteToWideChar(code_page, flags, piece, Some(&mut units)) };
        if length <= 0 {
            return None;
        }
        text.extend(letters(units[..length as usize].iter().copied()));
        rest = others;
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(text: &str, order: fn(u16) -> [u8; 2]) -> Vec<u8> {
        text.encode_utf16().flat_map(order).collect()
    }

    #[test]
    fn every_usual_encoding_can_be_read() {
        const TEXT: &str = "fn main() { // 主函数 🎉\r\n}\r\n";
        let marked = |order| wide(&format!("\u{feff}{TEXT}"), order);
        let utf8 = [&[0xef, 0xbb, 0xbf], TEXT.as_bytes()].concat();
        for bytes in [TEXT.as_bytes().to_vec(), marked(u16::to_le_bytes), marked(u16::to_be_bytes), utf8] {
            assert!(is_text(&bytes[..bytes.len().min(HEAD)]));
            assert_eq!(decode(bytes).unwrap(), TEXT);
        }
        for text in ["plain text, nothing else\r\n1234567890", "第一行：订单 A-12。\r\n第二行 timeout\r\n"]
        {
            assert_eq!(decode(wide(text, u16::to_le_bytes)).unwrap(), text);
            assert_eq!(decode(wide(text, u16::to_be_bytes)).unwrap(), text);
        }
        let gbk = [b"// ", &[0xb6, 0xa9, 0xb5, 0xa5][..], b" order\n"].concat();
        assert_eq!(decode(gbk.clone()).unwrap(), "// 订单 order\n");
        // it is converted piece by piece
        assert_eq!(decode(gbk.repeat(30_000)).unwrap(), "// 订单 order\n".repeat(30_000));
        assert_eq!(decode(vec![]).unwrap(), "");
    }

    #[test]
    fn a_few_wrong_bytes_change_nothing_else() {
        const TEXT: &str = "数据库 timeout\n连接已断开\n";
        for bad in [&[0xff][..], &[0xb0, 0xae], &[0xe6, 0x95]] {
            let (cut, late) = ([bad, TEXT.as_bytes()].concat(), [TEXT.as_bytes(), bad].concat());
            assert!(decode(cut).unwrap().ends_with(TEXT), "{bad:?}");
            assert!(decode(late.clone()).unwrap().starts_with(TEXT), "{bad:?}");
            let marked = [&[0xef, 0xbb, 0xbf], &late[..]].concat();
            assert!(decode(marked).unwrap().starts_with(TEXT), "{bad:?}");
        }
        assert!(
            decode([b"needle ", &[0xff, 0xff, 0xff][..], b" needle"].concat()).unwrap().starts_with("needle")
        );
        // a log with a hole in it
        let hole = [TEXT.repeat(200).as_bytes(), &[0], TEXT.as_bytes()].concat();
        assert!(is_text(&hole[..HEAD.min(hole.len())]) && decode(hole).unwrap().contains(TEXT));
    }

    #[test]
    fn what_is_no_text_is_left_out() {
        assert!(!is_text(b"MZ\x90\0\x03\0\0\0\x04\0\0\0\xff\xff\0\0"));
        assert_eq!(decode(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x02\0".to_vec()), None);
        assert_eq!(decode(vec![0; 100]), None);
    }
}
