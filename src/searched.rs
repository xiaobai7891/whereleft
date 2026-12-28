//! The files that were opened from the search. They come first the next time.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::history::path_key;

/// So many are remembered.
const MOST: usize = 1_000;
const DAY_MS: i64 = 86_400_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Use {
    path: PathBuf,
    count: u32,
    last_ms: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Searched {
    /// By `history::path_key`.
    #[serde(default, deserialize_with = "crate::config::or_default")]
    files: HashMap<String, Use>,
}

impl Searched {
    pub fn opened(&mut self, path: &Path, now_ms: i64) {
        // others could not be saved
        if path.to_str().is_none() {
            return;
        }
        let known =
            self.files.entry(path_key(path)).or_insert(Use { path: path.into(), count: 0, last_ms: 0 });
        known.count = known.count.saturating_add(1);
        known.last_ms = now_ms;
        if self.files.len() > MOST {
            let oldest = self.files.iter().min_by_key(|(_, file)| file.last_ms).map(|(key, _)| key.clone());
            self.files.remove(&oldest.unwrap_or_default());
        }
    }

    /// It has another name now, or none.
    pub fn moved(&mut self, from: &Path, to: Option<&Path>) {
        let Some(known) = self.files.remove(&path_key(from)) else { return };
        if let Some(to) = to.filter(|to| to.to_str().is_some()) {
            self.files.insert(path_key(to), Use { path: to.into(), ..known });
        }
    }

    /// The last ones first.
    pub fn recent(&self, count: usize) -> Vec<PathBuf> {
        let mut files: Vec<&Use> = self.files.values().collect();
        files.sort_by_key(|file| (-file.last_ms, &file.path));
        files.into_iter().take(count).map(|file| file.path.clone()).collect()
    }

    /// All of them, and how much each counts: from 1 to 255, more for often and for lately.
    pub fn weights(&self, now_ms: i64) -> impl Iterator<Item = (&Path, u8)> {
        self.files.values().map(move |file| (file.path.as_path(), weight(file.count, now_ms - file.last_ms)))
    }
}

fn weight(count: u32, age_ms: i64) -> u8 {
    let once = match age_ms / DAY_MS {
        ..1 => 100,
        1..7 => 70,
        7..30 => 40,
        30..90 => 15,
        _ => 5,
    };
    // ten times as often is not ten times as much
    let points = f64::from(count) * f64::from(once);
    (points.log2() * 12.0).clamp(1.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn often_and_lately_count_more() {
        assert!(weight(2, 0) > weight(1, 0));
        assert!(weight(1, 0) > weight(1, 3 * DAY_MS));
        assert!(weight(1, 3 * DAY_MS) > weight(1, 60 * DAY_MS));
        // an old habit loses to what is in use now
        assert!(weight(5, 0) > weight(20, 200 * DAY_MS));
        assert!(weight(u32::MAX, -5) > 0 && weight(1, i64::MAX) > 0);
    }

    #[test]
    fn the_last_ones_come_first_and_the_oldest_are_forgotten() {
        let mut searched = Searched::default();
        for i in 0..1_005 {
            searched.opened(Path::new(&format!(r"E:\{i}")), i);
        }
        searched.opened(Path::new(r"e:\500"), 9_999);
        assert_eq!(searched.recent(2), [Path::new(r"E:\500"), Path::new(r"E:\1004")]);
        assert_eq!(searched.recent(5_000).len(), MOST);
    }

    #[test]
    fn a_file_keeps_its_uses_under_another_name() {
        let mut searched = Searched::default();
        for now in 0..3 {
            searched.opened(Path::new(r"E:\a"), now);
        }
        searched.moved(Path::new(r"E:\a"), Some(Path::new(r"E:\b")));
        assert_eq!(searched.recent(9), [Path::new(r"E:\b")]);
        searched.moved(Path::new(r"E:\b"), None);
        searched.moved(Path::new(r"E:\unknown"), None);
        assert!(searched.recent(9).is_empty());
    }

    #[test]
    fn it_can_be_saved_whatever_the_names_are() {
        use std::os::windows::ffi::OsStringExt;
        let mut searched = Searched::default();
        searched.opened(Path::new(r"E:\订单 🎉"), 1);
        searched.opened(Path::new(&std::ffi::OsString::from_wide(&[0x45, 0x3a, 0x5c, 0xd800])), 1);
        let saved = serde_json::to_string(&searched).unwrap();
        assert_eq!(serde_json::from_str::<Searched>(&saved).unwrap(), searched);
        assert_eq!(serde_json::from_str::<Searched>(r#"{"files": 3}"#).unwrap(), Searched::default());
    }
}
