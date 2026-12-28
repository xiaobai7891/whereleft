//! The icons of files that were found. Most files look like all others of their kind, so there are only a few.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use super::draw::{Canvas, TextStyle};
use super::layout::Rect;
use super::theme::Theme;
use crate::launcher::has_extension;
use crate::query::hits::Row;
use crate::win::icon::Image;

/// More are not kept.
const MOST: usize = 2_000;

/// What to look at for each kind of icon.
pub type Wanted = Vec<(String, Option<PathBuf>)>;

#[derive(Default)]
struct Known {
    /// Nothing for what has no icon.
    images: HashMap<String, Option<Image>>,
    /// What was drawn without one.
    missing: HashMap<String, Option<PathBuf>>,
    /// They are on their way.
    asked: HashSet<String>,
}

/// Can be used while drawing.
#[derive(Default)]
pub struct FileIcons(RefCell<Known>);

const FOLDER: &str = "folder";

/// Programs and shortcuts have icons of their own. All others only need one file to look at, and folders none.
fn look_up(row: &Row) -> (String, Option<PathBuf>) {
    if row.is_dir {
        return (FOLDER.into(), None);
    }
    let path = Some(row.path.clone());
    if has_extension(&row.path, &["exe", "lnk", "ico", "url", "cur", "ani", "scr", "msc"]) {
        return (row.path.to_string_lossy().into_owned(), path);
    }
    let extension = row.path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    // no name can have a colon
    (format!(":{extension}"), path)
}

impl FileIcons {
    pub fn draw(&self, c: &Canvas, theme: &Theme, row: &Row, area: Rect) {
        let mut known = self.0.borrow_mut();
        let (key, path) = look_up(row);
        match known.images.get(&key) {
            Some(Some(image)) => return c.image(image, area),
            // there is nothing to look at
            None if row.is_offline && !row.is_dir => {}
            Some(None) => {}
            None => {
                known.missing.insert(key, path);
            }
        }
        let glyph = if row.is_dir { "\u{e8b7}" } else { "\u{e8a5}" };
        c.icon(TextStyle::Icon16, glyph, area, theme.muted);
    }

    /// What is to be looked up now. Nothing as long as others are on their way.
    pub fn wanted(&self) -> Option<Wanted> {
        let mut known = self.0.borrow_mut();
        let missing = std::mem::take(&mut known.missing);
        if missing.is_empty() || !known.asked.is_empty() {
            return None;
        }
        known.asked = missing.keys().cloned().collect();
        Some(missing.into_iter().collect())
    }

    /// Some of them have come.
    pub fn load(&self, images: Vec<(String, Option<Image>)>) {
        let mut known = self.0.borrow_mut();
        if known.images.len() > MOST {
            known.images.clear();
        }
        for (key, image) in images {
            // the others were given up in the meantime
            if known.asked.remove(&key) {
                known.images.insert(key, image);
            }
        }
    }

    pub fn clear(&self) {
        *self.0.borrow_mut() = Known::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(path: &str, is_dir: bool) -> Row {
        Row {
            path: path.into(),
            name: String::new(),
            is_dir,
            size: Some(0),
            time: 0,
            marks: vec![],
            is_offline: false,
            line: None,
        }
    }

    #[test]
    fn files_of_one_kind_share_an_icon() {
        let key = |path, is_dir| look_up(&row(path, is_dir)).0;
        assert_eq!(key(r"E:\a.TXT", false), key(r"D:\x\b.txt", false));
        assert_ne!(key(r"E:\a.txt", false), key(r"E:\a.pdf", false));
        assert_ne!(key(r"E:\a.exe", false), key(r"E:\b.exe", false));
        assert_eq!(key(r"E:\a.exe", true), key(r"E:\b", true));
        assert_ne!(key(r"E:\folder", false), key(r"E:\folder", true));
        assert_eq!(key(r"E:\LICENSE", false), key(r"E:\Makefile", false));
    }

    #[test]
    fn nothing_is_asked_for_twice() {
        let icons = FileIcons::default();
        let miss = |path: &str| {
            let (key, path) = look_up(&row(path, false));
            icons.0.borrow_mut().missing.insert(key, path);
        };
        assert!(icons.wanted().is_none());
        miss(r"E:\a.txt");
        miss(r"E:\b.txt");
        assert_eq!(icons.wanted().unwrap().len(), 1);
        miss(r"E:\a.pdf");
        assert!(icons.wanted().is_none());
        icons.load(vec![(":txt".into(), None)]);
        miss(r"E:\a.pdf");
        assert_eq!(icons.wanted().unwrap()[0].0, ":pdf");
        // the window was hidden meanwhile
        icons.clear();
        icons.load(vec![(":pdf".into(), None)]);
        assert!(icons.0.borrow().images.is_empty());
    }
}
