//! Finding a few letters in millions of names. Upper and lower case are the same.

use std::arch::x86_64::{
    __m128i, _mm_and_si128, _mm_cmpeq_epi8, _mm_loadu_si128, _mm_movemask_epi8, _mm_or_si128, _mm_set1_epi8,
};

use std::ops::Range;

/// Between two names, and before the first one and after the last. No name can contain it.
pub const GAP: u8 = 0;

/// The ways to write a text, without those that differ only in A to Z: these are compared in both cases
/// anyway.
fn ways(text: &str) -> Vec<Vec<u8>> {
    let lower = text.to_lowercase();
    let mut letters = lower.chars();
    let title: String = letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect();
    let mut ways: Vec<Vec<u8>> = vec![];
    for way in [&lower, &text.to_uppercase(), &title] {
        let way = way.to_ascii_lowercase().into_bytes();
        if !ways.contains(&way) {
            ways.push(way);
        }
    }
    ways
}

/// Something to look for, never empty.
#[derive(Clone, Debug)]
pub struct Needle(Vec<Vec<u8>>);

impl Needle {
    pub fn new(text: &str) -> Self {
        Self(ways(text))
    }

    /// Where it begins, from `from` on.
    pub fn find(&self, hay: &[u8], from: usize) -> Option<usize> {
        self.0.iter().filter_map(|way| find(hay, way, from)).min()
    }

    /// The same with the end.
    pub fn span(&self, hay: &[u8], from: usize) -> Option<Range<usize>> {
        let found = self.0.iter().filter_map(|way| find(hay, way, from).map(|at| at..at + way.len()));
        found.min_by_key(|found| found.start)
    }

    pub fn is_whole(&self, name: &[u8]) -> bool {
        self.0.iter().any(|way| name.eq_ignore_ascii_case(way))
    }

    /// Whether the name begins with it.
    pub fn is_start(&self, name: &[u8]) -> bool {
        self.0.iter().any(|way| name.get(..way.len()).is_some_and(|start| start.eq_ignore_ascii_case(way)))
    }

    /// Whether the name ends with it.
    pub fn is_end(&self, name: &[u8]) -> bool {
        let end = |way: &[u8]| name.len().checked_sub(way.len()).map(|start| &name[start..]);
        self.0.iter().any(|way| end(way).is_some_and(|end| end.eq_ignore_ascii_case(way)))
    }
}

/// Looks for the first and the last letter, 16 places at a time, before it compares the rest.
fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    const WIDTH: usize = 16;
    let (first, last) = (*needle.first()?, *needle.last()?);
    let is_at = |at: usize| hay[at..at + needle.len()].eq_ignore_ascii_case(needle);
    let mut at = from;
    // this bit is all that makes A different from a
    let case = |letter: u8| if letter.is_ascii_alphabetic() { 0x20 } else { 0 };
    while at + needle.len() - 1 + WIDTH <= hay.len() {
        // both are part of every processor this is built for, and the 16 bytes are there
        let mut places = unsafe {
            let load = |at: usize| _mm_loadu_si128(hay.as_ptr().add(at).cast());
            let is = |bytes: __m128i, letter: u8| {
                let folded = _mm_or_si128(bytes, _mm_set1_epi8(case(letter) as i8));
                _mm_cmpeq_epi8(folded, _mm_set1_epi8(letter as i8))
            };
            _mm_movemask_epi8(_mm_and_si128(is(load(at), first), is(load(at + needle.len() - 1), last)))
        };
        while places != 0 {
            let place = at + places.trailing_zeros() as usize;
            if is_at(place) {
                return Some(place);
            }
            places &= places - 1;
        }
        at += WIDTH;
    }
    (at..(hay.len() + 1).saturating_sub(needle.len())).find(|at| is_at(*at))
}

/// `*` stands for anything, `?` for one letter.
#[derive(Clone, Debug)]
pub struct Glob {
    text: String,
    ways: Vec<Vec<u8>>,
}

impl Glob {
    pub fn new(text: &str) -> Self {
        Self { text: text.into(), ways: ways(text) }
    }

    /// What every match contains, if there is anything.
    pub fn needle(&self) -> Option<Needle> {
        let longest = self.text.split(['*', '?']).max_by_key(|part| part.len())?;
        (!longest.is_empty()).then(|| Needle::new(longest))
    }

    pub fn matches(&self, name: &[u8]) -> bool {
        self.ways.iter().any(|way| glob(way, name))
    }
}

fn glob(pattern: &[u8], name: &[u8]) -> bool {
    let (mut p, mut n) = (0, 0);
    // the last star, and where in the name what follows it was tried
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some(b'*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(b'?') => {
                let rest = name[n + 1..].iter();
                n += 1 + rest.take_while(|byte| **byte & 0xc0 == 0x80).count();
                p += 1;
            }
            Some(letter) if letter.eq_ignore_ascii_case(&name[n]) => (p, n) = (p + 1, n + 1),
            _ => {
                let Some((at, tried)) = star else { return false };
                star = Some((at, tried + 1));
                (p, n) = (at + 1, tried + 1);
            }
        }
    }
    pattern[p..].iter().all(|letter| *letter == b'*')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(hay: &str, needle: &str) -> Option<usize> {
        Needle::new(needle).find(hay.as_bytes(), 0)
    }

    #[test]
    fn upper_and_lower_case_are_the_same() {
        assert_eq!(find("the README.md", "readme"), Some(4));
        assert_eq!(find("the readme.md", "ReadMe"), Some(4));
        assert_eq!(find("Привет.txt", "привет"), Some(0));
        assert_eq!(find("ПРИВЕТ.txt", "привет"), Some(0));
        assert_eq!(find("Équipe", "équipe"), Some(0));
        assert_eq!(find("[ ] {", "{"), Some(4));
        assert_eq!(find("@", "`"), None);
    }

    #[test]
    fn other_letters_are_found_as_they_are() {
        assert_eq!(find("安卓开发安装包", "安装包"), Some(12));
        assert_eq!(find("安卓开发安装包", "装"), Some(15));
        assert_eq!(find("安卓", "安装"), None);
        assert_eq!(find("a", "ab"), None);
        assert_eq!(find("", "a"), None);
    }

    #[test]
    fn it_goes_on_from_where_it_was() {
        let needle = Needle::new("ab");
        let hay = b"\0ab\0xaB\0ab\0";
        let mut found = vec![];
        let mut from = 0;
        while let Some(at) = needle.find(hay, from) {
            found.push(at);
            from = at + 1;
        }
        assert_eq!(found, [1, 5, 8]);
        assert_eq!(needle.find(hay, 99), None);
    }

    /// Numbers that look random, always the same ones.
    fn random(seed: &mut u64) -> usize {
        *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (*seed >> 33) as usize
    }

    #[test]
    fn nothing_is_missed_wherever_it_is() {
        let mut seed = 7;
        let letters = b"aAbB\0zZ@`[{";
        for _ in 0..20_000 {
            let length = random(&mut seed) % 70;
            let hay: Vec<u8> = (0..length).map(|_| letters[random(&mut seed) % letters.len()]).collect();
            let length = 1 + random(&mut seed) % 4;
            let needle: String = (0..length).map(|_| b"abz@"[random(&mut seed) % 4] as char).collect();
            let from = random(&mut seed) % 20;
            let is_at = |at: &usize| {
                let part = hay[*at..].get(..length);
                part.is_some_and(|part| part.eq_ignore_ascii_case(needle.as_bytes()))
            };
            let slow = (from..hay.len()).find(is_at);
            assert_eq!(Needle::new(&needle).find(&hay, from), slow, "{needle} in {hay:?} from {from}");
        }
    }

    #[test]
    fn wildcards_stand_for_the_rest_of_the_name() {
        let matches = |glob: &str, name: &str| Glob::new(glob).matches(name.as_bytes());
        for (glob, name) in [
            ("*.pdf", "报告.PDF"),
            ("*", ""),
            ("a*c", "abcabc"),
            ("a*b*c", "a-b-b-c"),
            ("图?.png", "图片.png"),
            ("??", "图片"),
            ("*安装*", "安卓开发安装包"),
            ("a**b", "ab"),
            ("*привет", "ПРИВЕТ"),
        ] {
            assert!(matches(glob, name), "{glob} {name}");
        }
        for (glob, name) in
            [("*.pdf", "a.pdf.txt"), ("a*c", "abcd"), ("?", ""), ("?", "图片"), ("a?", "a"), ("*a", "b")]
        {
            assert!(!matches(glob, name), "{glob} {name}");
        }
    }

    #[test]
    fn a_wildcard_knows_what_has_to_be_there() {
        let needle = |glob: &str| Glob::new(glob).needle();
        assert!(needle("*").is_none() && needle("?*?").is_none());
        assert_eq!(needle("a*.pdf").unwrap().find(b"\0a.PDF\0", 0), Some(2));
        assert_eq!(needle("a*.pdf").unwrap().find(b"\0a.txt\0", 0), None);
    }
}
