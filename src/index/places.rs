//! Where the user's own files are, and where programs keep millions of theirs.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

/// What is in these comes last. A name with a backslash in front is only meant for the top of a drive. `target`
/// is only meant next to a `Cargo.toml`: other programs use that name for something else.
pub const USUAL: [&str; 13] = [
    r"\Windows",
    r"\Program Files",
    r"\Program Files (x86)",
    r"\ProgramData",
    r"\$Recycle.Bin",
    "AppData",
    "node_modules",
    ".git",
    "site-packages",
    "__pycache__",
    ".pnpm-store",
    ".cargo",
    TARGET,
];
pub const TARGET: &str = "target";

/// What a folder is by itself, whatever it is in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Own {
    /// The same as the folder it is in.
    Nothing,
    Main,
    Other,
    /// It is left out.
    Skipped,
}

#[derive(Default)]
pub struct Places {
    /// In lower case.
    names: HashSet<String>,
    tops: HashSet<String>,
    /// The numbers of folders on this drive.
    other: HashSet<u64>,
    main: HashSet<u64>,
    skipped: HashSet<u64>,
}

impl Places {
    /// `number` is the one of a folder, if it is on this drive.
    pub fn new(
        rules: &[String],
        main: &[PathBuf],
        skipped: &[PathBuf],
        number: impl Fn(&Path) -> Option<u64>,
    ) -> Self {
        let numbers = |paths: &[PathBuf]| paths.iter().filter_map(|path| number(path)).collect();
        let mut places = Self { main: numbers(main), skipped: numbers(skipped), ..Self::default() };
        for rule in rules {
            if Path::new(rule).is_absolute() {
                places.other.extend(number(Path::new(rule)));
            } else if let Some(name) = rule.strip_prefix('\\') {
                places.tops.insert(name.to_lowercase());
            } else {
                places.names.insert(rule.to_lowercase());
            }
        }
        places
    }

    /// `is_top`: it is not in any other folder. `is_beside_cargo`: there is a `Cargo.toml` next to it.
    pub fn judge(&self, name: &[u8], id: u64, is_top: bool, is_beside_cargo: bool) -> Own {
        if self.skipped.contains(&id) {
            return Own::Skipped;
        }
        if self.main.contains(&id) {
            return Own::Main;
        }
        let name = String::from_utf8_lossy(name).to_lowercase();
        let is_other = self.names.contains(&name) && (name != TARGET || is_beside_cargo)
            || is_top && self.tops.contains(&name)
            || self.other.contains(&id);
        if is_other { Own::Other } else { Own::Nothing }
    }

    /// Another one when anything about it is different.
    pub fn mark(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        for names in [&self.names, &self.tops] {
            let mut names: Vec<_> = names.iter().collect();
            names.sort_unstable();
            names.hash(&mut hasher);
        }
        for numbers in [&self.other, &self.main, &self.skipped] {
            let mut numbers: Vec<_> = numbers.iter().collect();
            numbers.sort_unstable();
            numbers.hash(&mut hasher);
        }
        hasher.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(path: &Path) -> Option<u64> {
        let known = [(r"C:\Users\me\Desktop", 10), (r"E:\archive", 11), (r"E:\secret", 12)];
        known.iter().find(|(known, _)| path == Path::new(known)).map(|(_, number)| *number)
    }

    fn places() -> Places {
        let rules: Vec<String> = USUAL.iter().chain(&[r"E:\archive"]).map(|r| r.to_string()).collect();
        Places::new(&rules, &[r"C:\Users\me\Desktop".into()], &[r"E:\secret".into()], number)
    }

    #[test]
    fn folders_of_programs_are_other_places() {
        let judge = |name: &str, is_top| places().judge(name.as_bytes(), 1, is_top, false);
        assert_eq!(judge("node_modules", false), Own::Other);
        assert_eq!(judge("Node_Modules", true), Own::Other);
        assert_eq!(judge("appdata", false), Own::Other);
        assert_eq!(judge("订单系统", false), Own::Nothing);
        assert_eq!(judge("windows", true), Own::Other);
        assert_eq!(judge("windows", false), Own::Nothing);
    }

    #[test]
    fn a_folder_with_what_rust_has_built_is_next_to_its_project() {
        let judge = |is_beside_cargo| places().judge(b"target", 1, false, is_beside_cargo);
        assert_eq!((judge(true), judge(false)), (Own::Other, Own::Nothing));
    }

    #[test]
    fn folders_given_by_their_path_are_known_by_their_number() {
        let judge = |name: &str, id| places().judge(name.as_bytes(), id, false, false);
        assert_eq!(judge("Desktop", 10), Own::Main);
        assert_eq!(judge("archive", 11), Own::Other);
        assert_eq!(judge("archive", 99), Own::Nothing);
        assert_eq!(judge("secret", 12), Own::Skipped);
        // the user wants to see these, whatever they are called
        assert_eq!(judge("node_modules", 10), Own::Main);
    }

    #[test]
    fn a_change_of_the_rules_is_noticed() {
        let rules = |rules: &[&str]| rules.iter().map(|rule| rule.to_string()).collect::<Vec<_>>();
        let mark = |list: &[&str]| Places::new(&rules(list), &[], &[], number).mark();
        assert_eq!(mark(&["a", "b"]), mark(&["B", "a"]));
        assert_ne!(mark(&["a"]), mark(&["a", "b"]));
        assert_ne!(mark(&["a"]), mark(&[r"\a"]));
        assert_ne!(mark(&[]), mark(&[r"E:\archive"]));
        assert_eq!(mark(&[]), mark(&[r"X:\elsewhere"]));
    }
}
