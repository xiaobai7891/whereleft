//! Chinese names by how they are read: `zywd`, `zhongyao` or a mixture of both.

use std::ops::Range;

/// How each character is read, made from pinyin-data. First the number of sets, and sets of four numbers of
/// syllables. Then the number of syllables, and syllables of six letters. Then one number of a set for each
/// character. Everything is in 16 bits, and all of them set means nothing.
const TABLE: &[u8] = include_bytes!("../../assets/pinyin.bin");
const FIRST: char = '\u{4e00}';
const LAST: char = '\u{9fff}';
const NOTHING: usize = 0xffff;
const SYLLABLE: usize = 6;
/// More letters than this would not fit into the bits of a number.
const LONGEST: usize = 63;

fn number(at: usize) -> usize {
    u16::from_le_bytes([TABLE[at], TABLE[at + 1]]).into()
}

fn is_han(c: char) -> bool {
    (FIRST..=LAST).contains(&c)
}

/// Without tones, `v` for ü.
fn readings(c: char) -> impl Iterator<Item = &'static [u8]> {
    let syllables = 2 + number(0) * 8 + 2;
    let characters = syllables + number(syllables - 2) * SYLLABLE;
    let set = number(characters + (c as usize - FIRST as usize) * 2);
    let set = if set == NOTHING { 0..0 } else { 0..4 }.map(move |i| number(2 + set * 8 + i * 2));
    set.take_while(|syllable| *syllable != NOTHING).map(move |syllable| {
        let syllable = &TABLE[syllables + syllable * SYLLABLE..][..SYLLABLE];
        syllable.split(|letter| *letter == 0).next().unwrap_or_default()
    })
}

/// Whether there is a character in it that this is about.
pub fn has_han(name: &[u8]) -> bool {
    // how these characters begin in UTF-8, in which no other byte looks like that
    name.windows(2).any(|bytes| matches!(bytes, [0xe4, 0xb8..=0xff] | [0xe5..=0xe9, _]))
}

/// The part of the name that can be read like that. `letters` are in lower case. A part without any Chinese
/// does not count, it is found without this.
pub fn matches(name: &str, letters: &[u8]) -> Option<Range<usize>> {
    if letters.len() < 2 || letters.len() > LONGEST || !letters.iter().all(u8::is_ascii_alphanumeric) {
        return None;
    }
    let starts = name.char_indices().filter(|(_, c)| c.is_alphanumeric());
    starts.map(|(start, _)| start).find_map(|start| {
        let end = start + read(&name[start..], letters)?;
        Some(start..end)
    })
}

/// How much of the beginning of the name it takes to use up all letters.
fn read(name: &str, letters: &[u8]) -> Option<usize> {
    // bit n: the characters so far can be read as the first n letters
    let mut done: u64 = 1;
    let mut has_chinese = false;
    for (at, c) in name.char_indices() {
        has_chinese |= is_han(c);
        let mut next = 0;
        for n in (0..letters.len()).filter(|n| done & 1 << n != 0) {
            next |= steps(c, &letters[n..]) << n;
        }
        if next & 1 << letters.len() != 0 {
            return has_chinese.then_some(at + c.len_utf8());
        }
        if next == 0 {
            return None;
        }
        done = next;
    }
    None
}

/// Bit n: the character stands for the next n letters.
fn steps(c: char, letters: &[u8]) -> u64 {
    if !is_han(c) {
        let is_same = letters[0].eq_ignore_ascii_case(&(c as u32).try_into().unwrap_or_default());
        // spaces and the like are not typed
        return if c.is_alphanumeric() { u64::from(is_same) << 1 } else { 1 };
    }
    let mut steps = 0;
    for reading in readings(c) {
        let initial = if matches!(reading, [b'z' | b'c' | b's', b'h', ..]) { 2 } else { 1 };
        for length in [1, initial, reading.len()] {
            if letters.starts_with(&reading[..length]) {
                steps |= 1 << length;
            }
        }
        // the last one need not be finished
        if reading.starts_with(letters) {
            steps |= 1 << letters.len();
        }
    }
    steps
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    fn part<'a>(name: &'a str, letters: &str) -> Option<&'a str> {
        matches(name, letters.as_bytes()).map(|range| &name[range])
    }

    #[test]
    fn initials_syllables_and_mixtures_are_found() {
        for letters in ["zywd", "zhongyaowendang", "zhongywd", "zhywd", "zyaowdang", "zhongyaowend"] {
            assert_eq!(part("重要文档", letters), Some("重要文档"), "{letters}");
        }
        assert_eq!(part("重要文档", "zhongya"), Some("重要"));
        assert_eq!(part("安卓开发安装包", "azb"), Some("安装包"));
        assert_eq!(part("绿色软件", "lvse"), Some("绿色"));
        assert_eq!(part("重要文档", "zwd"), None);
        assert_eq!(part("重要文档", "zywdx"), None);
    }

    #[test]
    fn characters_with_several_readings_are_found_by_each() {
        assert_eq!(part("重庆", "cq"), Some("重庆"));
        assert_eq!(part("重庆", "zq"), Some("重庆"));
        assert_eq!(part("银行", "yinhang"), Some("银行"));
        assert_eq!(part("行动", "xd"), Some("行动"));
    }

    #[test]
    fn other_letters_stand_for_themselves() {
        assert_eq!(part("V2安装", "v2az"), Some("V2安装"));
        assert_eq!(part("QQ音乐设置", "qqyy"), Some("QQ音乐"));
        assert_eq!(part("重要 - 文档", "zywd"), Some("重要 - 文档"));
        assert_eq!(part("config", "config"), None);
        assert_eq!(part("我的config", "config"), None);
        assert_eq!(part("", "zy"), None);
    }

    #[test]
    fn long_names_do_not_take_long() {
        let name = "啊".repeat(255);
        let start = Instant::now();
        assert_eq!(matches(&name, &b"a".repeat(63)).map(|range| range.len()), Some(63 * 3));
        assert_eq!(matches(&name, &[b"a".repeat(62), b"b".to_vec()].concat()), None);
        assert_eq!(matches(&name, &b"a".repeat(200)), None);
        assert!(start.elapsed().as_millis() < 500);
    }

    #[test]
    fn chinese_is_noticed() {
        assert!(has_han("a文".as_bytes()) && has_han("鿿".as_bytes()) && has_han("一".as_bytes()));
        assert!(!has_han("Привет é 🎉 ひらがな".as_bytes()) && !has_han(b""));
    }
}
