//! What was found, as a list: which rows are selected, and which are in sight. The page and the small window have
//! one each. Rows are known by their paths, because others can take their places at any time.

use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};

use super::list::ListKey;
use super::scroll::Scroll;
use crate::finder::Found;
use crate::query::hits::Row;

/// So many rows are asked for at first, and at most.
const FIRST: usize = 200;
pub const MOST: usize = 10_000;
/// The line above everything that is in other places.
pub const PART: f32 = 34.0;

pub struct Results {
    /// The height of a row.
    row: f32,
    found: Option<Found>,
    /// The number of the last question, and how many rows are wanted.
    round: u32,
    wanted: usize,
    /// The next answer is about something else than the last one.
    is_other: bool,
    /// Where the keyboard is, and the place it had when it was last seen.
    current: Option<PathBuf>,
    place: usize,
    selected: HashSet<PathBuf>,
    /// Where a range begins.
    anchor: Option<PathBuf>,
    /// This was pressed before the answer had come.
    waiting: Option<ListKey>,
    pub scroll: Scroll,
}

impl Results {
    pub fn new(row: f32) -> Self {
        Self {
            row,
            found: None,
            round: 0,
            wanted: FIRST,
            is_other: true,
            current: None,
            place: 0,
            selected: HashSet::new(),
            anchor: None,
            waiting: None,
            scroll: Scroll::default(),
        }
    }

    /// There is a new question. Returns its number and how many rows are wanted. If it is not about something
    /// `else`, the selection stays.
    pub fn ask(&mut self, is_other: bool) -> (u32, usize) {
        self.round += 1;
        self.is_other |= is_other;
        self.waiting = None;
        if self.is_other {
            self.wanted = FIRST;
        }
        (self.round, self.wanted)
    }

    /// Whether the answer to the last question is still to come.
    pub fn is_waiting(&self) -> bool {
        self.found.as_ref().is_none_or(|found| found.round != self.round)
    }

    /// Returns what was pressed while everybody was waiting for this.
    pub fn load(&mut self, found: Found) -> Option<ListKey> {
        if found.round != self.round {
            return None;
        }
        self.found = Some(found);
        if std::mem::take(&mut self.is_other) {
            self.scroll.offset = 0.0;
            self.current = None;
            self.select(0);
        } else {
            let there: HashSet<&Path> = self.rows().iter().map(|row| row.path.as_path()).collect();
            let gone: Vec<PathBuf> =
                self.selected.iter().filter(|path| !there.contains(path.as_path())).cloned().collect();
            gone.iter().for_each(|path| {
                self.selected.remove(path);
            });
            match self.position() {
                Some(place) => self.place = place,
                // nobody has chosen what is there now
                None => self.current = None,
            }
        }
        self.waiting.take()
    }

    pub fn clear(&mut self) {
        *self = Self { round: self.round, ..Self::new(self.row) };
    }

    pub fn rows(&self) -> &[Row] {
        self.found.as_ref().map_or(&[], |found| &found.rows)
    }

    pub fn total(&self) -> usize {
        self.found.as_ref().map_or(0, |found| found.total)
    }

    fn position(&self) -> Option<usize> {
        let current = self.current.as_ref()?;
        self.rows().iter().position(|row| row.path == *current)
    }

    pub fn is_current(&self, row: &Row) -> bool {
        self.current.as_ref() == Some(&row.path)
    }

    pub fn is_selected(&self, row: &Row) -> bool {
        self.selected.contains(&row.path)
    }

    /// Those that are selected and still there, from top to bottom.
    pub fn selected(&self) -> Vec<PathBuf> {
        self.rows().iter().filter(|row| self.is_selected(row)).map(|row| row.path.clone()).collect()
    }

    /// Only this one.
    pub fn select(&mut self, place: usize) {
        self.selected.clear();
        if let Some(path) = self.rows().get(place).map(|row| row.path.clone()) {
            self.selected.insert(path.clone());
            self.anchor = Some(path.clone());
            (self.current, self.place) = (Some(path), place);
        }
    }

    pub fn select_all(&mut self) {
        self.selected = self.rows().iter().map(|row| row.path.clone()).collect();
    }

    fn select_to(&mut self, place: usize) {
        let anchor = self.rows().iter().position(|row| Some(&row.path) == self.anchor.as_ref());
        let anchor = anchor.unwrap_or(place);
        let range = anchor.min(place)..anchor.max(place) + 1;
        let paths = self.rows().get(range).unwrap_or_default().iter().map(|row| row.path.clone());
        self.selected = paths.collect();
        (self.current, self.place) = (self.rows().get(place).map(|row| row.path.clone()), place);
    }

    /// The mouse has clicked on a row.
    pub fn click(&mut self, place: usize, ctrl: bool, shift: bool) {
        let Some(path) = self.rows().get(place).map(|row| row.path.clone()) else { return };
        if shift {
            self.select_to(place);
        } else if ctrl {
            if !self.selected.remove(&path) {
                self.selected.insert(path.clone());
            }
            self.anchor = Some(path.clone());
            (self.current, self.place) = (Some(path), place);
        } else {
            self.select(place);
        }
    }

    /// Moves through the list, or remembers what is to be done with what comes. `view` is as high as the list on
    /// the screen. Returns whether the key is for whoever can open something.
    pub fn key(&mut self, key: ListKey, shift: bool, view: f32) -> bool {
        if self.is_waiting() {
            self.waiting = Some(key).filter(|key| matches!(key, ListKey::Enter | ListKey::CtrlEnter));
            return false;
        }
        let last = self.rows().len().saturating_sub(1);
        let page = (view / self.row) as usize;
        let from = self.position();
        let target = match key {
            ListKey::Enter | ListKey::CtrlEnter => return true,
            ListKey::Space | ListKey::Left | ListKey::Right => return false,
            ListKey::Home => 0,
            ListKey::End => last,
            // the one that has gone has made room for another one
            ListKey::Down if from.is_none() => self.place,
            ListKey::Down => from.unwrap_or(0) + 1,
            ListKey::Up => from.unwrap_or(self.place).saturating_sub(1),
            ListKey::PageDown => from.unwrap_or(self.place) + page,
            ListKey::PageUp => from.unwrap_or(self.place).saturating_sub(page),
        };
        let target = target.min(last);
        if shift {
            self.select_to(target)
        } else {
            self.select(target)
        }
        self.reveal(view);
        false
    }

    pub fn reveal(&mut self, view: f32) {
        if let Some(place) = self.position() {
            // together with the line above it
            let top = if self.part() == Some(place) { self.top(place) - PART } else { self.top(place) };
            self.scroll.reveal(top, self.top(place) + self.row - top, view);
        }
    }

    /// The first row in another place, if the list says that.
    pub fn part(&self) -> Option<usize> {
        let found = self.found.as_ref()?;
        (found.main < found.total && found.main < found.rows.len()).then_some(found.main)
    }

    /// How many there are in other places.
    pub fn others(&self) -> usize {
        self.found.as_ref().map_or(0, |found| found.total - found.main)
    }

    /// How far down a row is.
    pub fn top(&self, place: usize) -> f32 {
        let part = if self.part().is_some_and(|part| place >= part) { PART } else { 0.0 };
        place as f32 * self.row + part
    }

    pub fn height(&self) -> f32 {
        let rows = self.rows().len() as f32 * self.row;
        rows + if self.part().is_some() { PART } else { 0.0 }
    }

    /// The rows in sight.
    pub fn in_sight(&self, view: f32) -> Range<usize> {
        let first = ((self.scroll.offset - PART) / self.row).max(0.0) as usize;
        let last = ((self.scroll.offset + view) / self.row).ceil().max(0.0) as usize;
        first.min(self.rows().len())..last.min(self.rows().len())
    }

    /// How many rows to ask for, if the end of those that are there is near.
    pub fn wants_more(&mut self, view: f32) -> Option<usize> {
        let is_near = self.scroll.offset + 3.0 * view > self.height();
        let count = self.rows().len();
        let are_all = count >= self.total().min(MOST) || count < self.wanted;
        if !is_near || are_all || self.is_waiting() {
            return None;
        }
        self.wanted = (self.wanted * 5).min(MOST);
        Some(self.wanted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: f32 = 360.0;

    fn row(name: &str) -> Row {
        Row {
            path: format!(r"E:\{name}").into(),
            name: name.into(),
            is_dir: false,
            size: 1,
            time: 1,
            marks: vec![],
        }
    }

    fn found(round: u32, names: &[&str]) -> Found {
        let rows: Vec<Row> = names.iter().map(|name| row(name)).collect();
        Found { round, total: rows.len(), main: rows.len(), rows }
    }

    fn many(round: u32, count: usize, total: usize) -> Found {
        let rows = (0..count).map(|i| row(&format!("{i:05}"))).collect();
        Found { round, total, main: total, rows }
    }

    fn results(names: &[&str]) -> Results {
        let mut results = Results::new(36.0);
        results.ask(true);
        results.load(found(1, names));
        results
    }

    fn selected(results: &Results) -> Vec<String> {
        results
            .selected()
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn the_first_one_is_ready_to_be_opened() {
        let mut results = results(&["a", "b", "c"]);
        assert_eq!(selected(&results), ["a"]);
        assert!(results.key(ListKey::Enter, false, VIEW));
        // another question begins at the top again
        results.key(ListKey::End, false, VIEW);
        assert_eq!(selected(&results), ["c"]);
        results.ask(true);
        results.load(found(2, &["c", "d"]));
        assert_eq!((selected(&results), results.scroll.offset), (vec!["c".to_string()], 0.0));
        results.ask(true);
        results.load(found(3, &["d", "c"]));
        assert_eq!(selected(&results), ["d"]);
    }

    #[test]
    fn answers_to_earlier_questions_do_not_count() {
        let mut results = results(&["a"]);
        results.ask(true);
        results.ask(true);
        assert!(results.is_waiting());
        assert_eq!(results.load(found(2, &["b"])), None);
        assert!(results.is_waiting() && results.rows()[0].name == "a");
        results.load(found(3, &["c"]));
        assert!(!results.is_waiting() && results.rows()[0].name == "c");
    }

    #[test]
    fn who_types_fast_gets_what_was_typed() {
        let mut results = results(&["a", "b"]);
        results.ask(true);
        // the rows on display are still those from before
        assert!(!results.key(ListKey::Enter, false, VIEW));
        assert!(!results.key(ListKey::Down, false, VIEW));
        assert!(!results.key(ListKey::CtrlEnter, false, VIEW));
        assert_eq!(results.load(found(2, &["c"])), Some(ListKey::CtrlEnter));
        assert_eq!(results.load(found(2, &["c", "d"])), None);
        // typing on forgets it
        results.ask(true);
        results.key(ListKey::Enter, false, VIEW);
        results.ask(true);
        assert_eq!(results.load(found(4, &["d"])), None);
    }

    #[test]
    fn the_selection_stays_with_the_files_when_the_list_changes() {
        let mut results = results(&["a", "b", "c", "d"]);
        results.click(1, false, false);
        results.click(3, true, false);
        results.load(found(1, &["new", "d", "a", "b", "c"]));
        assert_eq!(selected(&results), ["d", "b"]);
        results.load(found(1, &["new", "d", "a", "c"]));
        assert_eq!(selected(&results), ["d"]);
        // the same after the window was hidden for a while
        results.ask(false);
        results.load(found(2, &["a", "d"]));
        assert_eq!(selected(&results), ["d"]);
    }

    #[test]
    fn nothing_takes_the_place_of_a_file_that_is_gone() {
        let mut results = results(&["a", "b", "c"]);
        results.click(1, false, false);
        results.load(found(1, &["a", "c"]));
        assert!(results.selected().is_empty());
        assert!(!results.rows().iter().any(|row| results.is_current(row)));
        // the keyboard goes on from there
        results.key(ListKey::Down, false, VIEW);
        assert_eq!(selected(&results), ["c"]);
        results.load(found(1, &["a"]));
        results.key(ListKey::Up, false, VIEW);
        assert_eq!(selected(&results), ["a"]);
        results.load(found(1, &[]));
        for key in [ListKey::Down, ListKey::Up, ListKey::End, ListKey::PageDown] {
            results.key(key, false, VIEW);
        }
        assert!(results.selected().is_empty());
    }

    #[test]
    fn several_can_be_selected() {
        let mut results = results(&["a", "b", "c", "d", "e"]);
        results.click(1, false, false);
        results.click(3, false, true);
        assert_eq!(selected(&results), ["b", "c", "d"]);
        results.click(0, false, true);
        assert_eq!(selected(&results), ["a", "b"]);
        results.click(4, true, false);
        assert_eq!(selected(&results), ["a", "b", "e"]);
        results.click(0, true, false);
        assert_eq!(selected(&results), ["b", "e"]);
        results.key(ListKey::Down, false, VIEW);
        assert_eq!(selected(&results), ["b"]);
        results.key(ListKey::Down, true, VIEW);
        results.key(ListKey::Down, true, VIEW);
        assert_eq!(selected(&results), ["b", "c", "d"]);
        results.key(ListKey::Up, true, VIEW);
        assert_eq!(selected(&results), ["b", "c"]);
        results.select_all();
        assert_eq!(selected(&results).len(), 5);
        results.click(9, false, false);
        results.click(9, false, true);
        assert!(selected(&results).len() <= 5);
    }

    #[test]
    fn other_places_are_below_a_line() {
        let mut results = results(&["a", "b", "c", "d"]);
        assert_eq!((results.part(), results.height()), (None, 144.0));
        results.load(Found { total: 100, main: 2, ..found(1, &["a", "b", "c", "d"]) });
        assert_eq!((results.part(), results.others()), (Some(2), 98));
        assert_eq!([0, 1, 2, 3].map(|i| results.top(i)), [0.0, 36.0, 106.0, 142.0]);
        assert_eq!(results.height(), 178.0);
        // that line comes into sight with the first row below it
        results.click(3, false, false);
        results.scroll.offset = 142.0;
        results.key(ListKey::Up, false, 80.0);
        assert_eq!(results.scroll.offset, 72.0);
        results.load(Found { total: 9, main: 0, ..found(1, &["a"]) });
        assert_eq!((results.part(), results.top(0)), (Some(0), PART));
        // they are further down
        results.load(Found { total: 9, main: 4, ..found(1, &["a", "b", "c", "d"]) });
        assert_eq!(results.part(), None);
    }

    #[test]
    fn everything_in_sight_is_drawn() {
        let mut results = Results::new(36.0);
        results.ask(true);
        results.load(Found { main: 3, ..many(1, 100, 100) });
        for offset in 0..3_000 {
            results.scroll.offset = offset as f32;
            let drawn = results.in_sight(VIEW);
            for i in 0..100 {
                let top = results.top(i) - results.scroll.offset;
                assert!(drawn.contains(&i) || top + 36.0 <= 0.0 || top >= VIEW, "{offset} {i}");
            }
            assert!(drawn.len() <= 14);
        }
    }

    #[test]
    fn more_rows_are_asked_for_when_the_end_is_near() {
        let mut results = Results::new(36.0);
        assert_eq!(results.ask(true), (1, 200));
        assert_eq!(results.wants_more(VIEW), None);
        results.load(many(1, 200, 50_000));
        assert_eq!(results.wants_more(VIEW), None);
        results.scroll.offset = results.height() - VIEW;
        assert_eq!(results.wants_more(VIEW), Some(1_000));
        // it is on its way
        assert_eq!(results.wants_more(VIEW), None);
        results.load(many(1, 1_000, 50_000));
        assert_eq!(results.wants_more(VIEW), None);
        for (count, next) in [(1_000, Some(5_000)), (5_000, Some(10_000)), (10_000, None)] {
            results.load(many(1, count, 50_000));
            results.scroll.offset = results.height() - VIEW;
            assert_eq!(results.wants_more(VIEW), next);
        }
        // the same question again, for as many rows
        assert_eq!(results.ask(false), (2, 10_000));
        assert_eq!(results.ask(true), (3, 200));
        results.load(many(3, 150, 150));
        results.scroll.offset = results.height();
        assert_eq!(results.wants_more(VIEW), None);
    }
}
