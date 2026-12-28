//! What somebody is most likely looking for comes first.

use serde::{Deserialize, Serialize};

/// How a name matches, the best way first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    /// All of it, maybe without the extension.
    Whole,
    /// The beginning.
    Start,
    /// The beginning of a word in it.
    Word,
    Inside,
    /// Chinese that is read like that.
    Pinyin,
    /// Only a folder that it is in.
    Folder,
}

impl Class {
    pub const ALL: [Self; 6] =
        [Self::Whole, Self::Start, Self::Word, Self::Inside, Self::Pinyin, Self::Folder];

    /// For what was found in the name at this place.
    pub fn at(name: &[u8], start: usize, end: usize) -> Self {
        let stem = name.iter().rposition(|byte| *byte == b'.').filter(|dot| *dot > 0).unwrap_or(name.len());
        if start == 0 {
            return if end == stem || end == name.len() { Self::Whole } else { Self::Start };
        }
        let is_end = |place: usize| name.get(place).is_none_or(|next| !next.is_ascii_alphanumeric());
        let (before, first) = (name[start - 1], name[start]);
        let is_word = if before.is_ascii() != first.is_ascii() {
            // Chinese next to other letters
            true
        } else {
            before.is_ascii() && !before.is_ascii_alphanumeric()
                || !before.is_ascii_uppercase() && first.is_ascii_uppercase()
        };
        match is_word {
            // whoever looks for "Chrome" means the shortcut "Google Chrome"
            true if is_shortcut(name) => {
                if is_end(end) {
                    Self::Whole
                } else {
                    Self::Start
                }
            }
            true => Self::Word,
            false => Self::Inside,
        }
    }
}

/// Most of them are for programs.
pub fn is_shortcut(name: &[u8]) -> bool {
    name.last_chunk().is_some_and(|end: &[u8; 4]| end.eq_ignore_ascii_case(b".lnk"))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    All,
    Folder,
    Document,
    Picture,
    Video,
    Audio,
    Archive,
    Program,
}

impl Kind {
    pub const ALL: [Self; 8] = [
        Self::All,
        Self::Folder,
        Self::Document,
        Self::Picture,
        Self::Video,
        Self::Audio,
        Self::Archive,
        Self::Program,
    ];

    /// Of a file with this name; `All` for any other kind.
    pub fn of(name: &[u8]) -> Self {
        const LONGEST: usize = 5;
        let Some(dot) = name.iter().rposition(|byte| *byte == b'.') else { return Self::All };
        let extension = &name[dot + 1..];
        let mut lower = [0; LONGEST];
        let Some(lower) = lower.get_mut(..extension.len()) else { return Self::All };
        lower.copy_from_slice(extension);
        lower.make_ascii_lowercase();
        match &*lower {
            b"pdf" | b"doc" | b"docx" | b"docm" | b"xls" | b"xlsx" | b"xlsm" | b"xlsb" | b"ppt" | b"pptx"
            | b"pps" | b"ppsx" | b"csv" | b"txt" | b"md" | b"rtf" | b"odt" | b"ods" | b"odp" | b"wps"
            | b"et" | b"dps" | b"ofd" | b"epub" | b"mobi" | b"azw3" | b"chm" | b"htm" | b"html" | b"mht"
            | b"mhtml" | b"vsd" | b"vsdx" | b"xmind" | b"tex" | b"log" => Self::Document,
            b"jpg" | b"jpeg" | b"jpe" | b"png" | b"gif" | b"bmp" | b"webp" | b"tif" | b"tiff" | b"ico"
            | b"svg" | b"psd" | b"ai" | b"heic" | b"heif" | b"avif" | b"raw" | b"cr2" | b"nef" | b"arw"
            | b"dng" | b"tga" => Self::Picture,
            b"mp4" | b"mkv" | b"avi" | b"mov" | b"wmv" | b"flv" | b"webm" | b"m4v" | b"mpg" | b"mpeg"
            | b"ts" | b"m2ts" | b"mts" | b"rm" | b"rmvb" | b"3gp" | b"vob" | b"asf" => Self::Video,
            b"mp3" | b"flac" | b"wav" | b"m4a" | b"aac" | b"ogg" | b"opus" | b"wma" | b"ape" | b"aiff"
            | b"aif" | b"mid" | b"midi" | b"amr" => Self::Audio,
            b"zip" | b"7z" | b"rar" | b"tar" | b"gz" | b"tgz" | b"bz2" | b"xz" | b"zst" | b"cab" | b"iso"
            | b"jar" => Self::Archive,
            b"exe" | b"lnk" | b"bat" | b"cmd" | b"com" | b"msi" | b"msix" | b"appx" | b"ps1" | b"scr" => {
                Self::Program
            }
            _ => Self::All,
        }
    }
}

/// What the order depends on, the most important first.
#[derive(Clone, Copy, Debug)]
pub struct Merits {
    /// In a place where programs keep their files.
    pub is_other: bool,
    pub class: Class,
    /// How much it was used, from `Searched::weights`.
    pub weight: u8,
    pub is_in_project: bool,
    /// A folder or a program.
    pub is_to_open: bool,
    pub time: u32,
}

impl Merits {
    /// The smallest number comes first.
    pub fn key(self) -> u64 {
        let first = |is_first: bool| u64::from(!is_first);
        let key = u64::from(self.is_other) << 3 | self.class as u64;
        let key = key << 8 | u64::from(u8::MAX - self.weight);
        let key = key << 2 | first(self.is_in_project) << 1 | first(self.is_to_open);
        key << 32 | u64::from(u32::MAX - self.time)
    }

    /// Whether something with this key is in a main place.
    pub fn is_main(key: u64) -> bool {
        key >> 45 == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn class(name: &str, part: &str) -> Class {
        let start = name.find(part).unwrap();
        Class::at(name.as_bytes(), start, start + part.len())
    }

    #[test]
    fn the_beginning_is_better_than_the_middle() {
        assert_eq!(class("config", "config"), Class::Whole);
        assert_eq!(class("config.json", "config"), Class::Whole);
        assert_eq!(class("config.json", "config.json"), Class::Whole);
        assert_eq!(class(".config", ".config"), Class::Whole);
        assert_eq!(class("config.test.json", "config"), Class::Start);
        assert_eq!(class("configure", "config"), Class::Start);
        for name in ["app-config.ts", "app.config", "appConfig.ts".replace('C', "c").as_str()] {
            let expected = if name.starts_with("appc") { Class::Inside } else { Class::Word };
            assert_eq!(class(name, "config"), expected, "{name}");
        }
        assert_eq!(class("appConfig.ts", "Config"), Class::Word);
        assert_eq!(class("我的config", "config"), Class::Word);
        assert_eq!(class("app安装包", "安装包"), Class::Word);
        assert_eq!(class("安卓开发安装包", "安装包"), Class::Inside);
    }

    #[test]
    fn a_word_is_enough_for_a_shortcut() {
        assert_eq!(class("Google Chrome.lnk", "Chrome"), Class::Whole);
        assert_eq!(class("Visual Studio Code.LNK", "Studio"), Class::Whole);
        assert_eq!(class("Visual Studio Code.lnk", "Stud"), Class::Start);
        assert_eq!(class("Visual Studio Code.lnk", "udio"), Class::Inside);
        assert_eq!(class("Google Chrome.txt", "Chrome"), Class::Word);
        assert!(is_shortcut(b".lnk") && !is_shortcut(b"lnk") && !is_shortcut("图.lnk.txt".as_bytes()));
    }

    #[test]
    fn files_are_sorted_by_their_extension() {
        for (name, kind) in [
            ("报告.PDF", Kind::Document),
            ("a.b.jpeg", Kind::Picture),
            ("电影.mkv", Kind::Video),
            ("a.flac", Kind::Audio),
            ("a.tar.gz", Kind::Archive),
            ("Setup.EXE", Kind::Program),
            ("main.rs", Kind::All),
            ("noextension", Kind::All),
            ("a.averylongone", Kind::All),
            ("a.", Kind::All),
        ] {
            assert_eq!(Kind::of(name.as_bytes()), kind, "{name}");
        }
    }

    #[test]
    fn each_merit_counts_more_than_all_that_follow() {
        let worst = Merits {
            is_other: true,
            class: Class::Folder,
            weight: 0,
            is_in_project: false,
            is_to_open: false,
            time: 0,
        };
        let best = Merits {
            is_other: false,
            class: Class::Whole,
            weight: 255,
            is_in_project: true,
            is_to_open: true,
            time: u32::MAX,
        };
        let better = [
            Merits { is_other: false, ..worst },
            Merits { class: Class::Pinyin, ..worst },
            Merits { weight: 1, ..worst },
            Merits { is_in_project: true, ..worst },
            Merits { is_to_open: true, ..worst },
            Merits { time: 1, ..worst },
        ];
        assert!(better.is_sorted_by_key(|merits| merits.key()));
        assert!(better.iter().all(|merits| merits.key() < worst.key()));
        assert!(best.key() < better[0].key());
        // the best of what is less important does not make up for it
        assert!(Merits { is_other: false, ..worst }.key() < Merits { is_other: true, ..best }.key());
        let start = Merits { is_other: false, class: Class::Start, ..worst };
        assert!(start.key() < Merits { class: Class::Word, ..best }.key());
        assert!(Merits::is_main(Merits { is_other: false, ..worst }.key()));
        assert!(!Merits::is_main(Merits { is_other: true, ..best }.key()));
    }
}
