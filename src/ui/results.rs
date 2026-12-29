//! What was found, as a list: which rows are selected, and which are in sight. The page and the small window have
//! one each. Rows are known by their paths, because others can take their places at any time.

use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};

use super::list::ListKey;
use super::scroll::Scroll;
use crate::finder::{Found, Reading};
use crate::query::hits::Row;

/// So many rows are asked for at first, and at most.
const FIRST: usize = 200;
pub const MOST: usize = 10_000;
/// The line above everything that is in other places.
pub const PART: f32 = 34.0;
/// Rows are higher by this if they show what is written in the files.
pub const LINE: f32 = 18.0;

pub struct Results {
    /// The height of a row with nothing but the file.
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

    #[cfg(test)]
    pub fn round(&self) -> u32 {
        self.round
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
        let had_none = self.rows().is_empty();
        // what comes in above must not move what the user looks at
        let first = (self.scroll.offset / self.row()).max(0.0) as usize;
        let first = self.rows().get(first).map(|row| (row.path.clone(), self.top(first)));
        self.found = Some(found);
        if std::mem::take(&mut self.is_other) {
            self.scroll.offset = 0.0;
            self.current = None;
            self.select(0);
        } else if had_none && self.reading().is_some() {
            self.select(0);
        } else {
            self.forget_gone();
            let is_read = self.reading().is_some() && self.scroll.offset > 0.0;
            if let Some((path, top)) = first.filter(|_| is_read)
                && let Some(place) = self.place_of(&path)
            {
                self.scroll.offset += self.top(place) - top;
            }
        }
        self.waiting.take()
    }

    /// Only what is in the list can be selected.
    fn forget_gone(&mut self) {
        let mut selected = std::mem::take(&mut self.selected);
        let there: HashSet<&Path> = self.rows().iter().map(|row| row.path.as_path()).collect();
        selected.retain(|path| there.contains(path.as_path()));
        self.selected = selected;
        match self.position() {
            Some(place) => self.place = place,
            // nobody has chosen what is there now
            None => self.current = None,
        }
    }

    /// These files were deleted, but the next answer that says so is still to come.
    pub fn remove(&mut self, paths: &[PathBuf]) {
        let gone: HashSet<&PathBuf> = paths.iter().collect();
        let Some(found) = &mut self.found else { return };
        let count = |rows: &[Row]| rows.iter().filter(|row| gone.contains(&row.path)).count();
        let main = count(&found.rows[..found.main.min(found.rows.len())]);
        (found.total, found.main) = (found.total - count(&found.rows), found.main - main);
        found.rows.retain(|row| !gone.contains(&row.path));
        self.forget_gone();
    }

    /// A file has another name now, but the next answer that says so is still to come.
    pub fn renamed(&mut self, from: &Path, to: &Path) {
        if self.selected.remove(from) {
            self.selected.insert(to.into());
        }
        for path in [&mut self.current, &mut self.anchor] {
            if path.as_deref() == Some(from) {
                *path = Some(to.into());
            }
        }
        let rows = self.found.iter_mut().flat_map(|found| &mut found.rows);
        rows.filter(|row| row.path == from).for_each(|row| row.rename(to));
    }

    /// An answer that is still on its way does not count any more either.
    pub fn clear(&mut self) {
        *self = Self { round: self.round + 1, ..Self::new(self.row) };
    }

    pub fn rows(&self) -> &[Row] {
        self.found.as_ref().map_or(&[], |found| &found.rows)
    }

    /// How far it has come, if files are read for this.
    pub fn reading(&self) -> Option<&Reading> {
        self.found.as_ref()?.reading.as_ref()
    }

    /// The height of a row.
    pub fn row(&self) -> f32 {
        self.row + if self.reading().is_some() { LINE } else { 0.0 }
    }

    pub fn total(&self) -> usize {
        self.found.as_ref().map_or(0, |found| found.total)
    }

    /// The place of the current row in the list.
    pub fn position(&self) -> Option<usize> {
        self.place_of(self.current.as_ref()?)
    }

    pub fn place_of(&self, path: &Path) -> Option<usize> {
        self.rows().iter().position(|row| row.path == path)
    }

    pub fn is_current(&self, row: &Row) -> bool {
        self.current.as_ref() == Some(&row.path)
    }

    pub fn is_selected(&self, row: &Row) -> bool {
        self.selected.contains(&row.path)
    }

    /// Those that are selected and still there, from top to bottom.
    pub fn selected(&self) -> impl Iterator<Item = &Row> {
        self.rows().iter().filter(|row| self.is_selected(row))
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
        let page = (view / self.row()) as usize;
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
            self.scroll.reveal(top, self.top(place) + self.row() - top, view);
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
        place as f32 * self.row() + part
    }

    pub fn height(&self) -> f32 {
        let rows = self.rows().len() as f32 * self.row();
        rows + if self.part().is_some() { PART } else { 0.0 }
    }

    /// The rows in sight.
    pub fn in_sight(&self, view: f32) -> Range<usize> {
        let first = ((self.scroll.offset - PART) / self.row()).max(0.0) as usize;
        let last = ((self.scroll.offset + view) / self.row()).ceil().max(0.0) as usize;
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
            size: Some(1),
            time: 1,
            marks: vec![],
            is_offline: false,
            line: None,
        }
    }

    fn found(round: u32, names: &[&str]) -> Found {
        let rows: Vec<Row> = names.iter().map(|name| row(name)).collect();
        Found { round, total: rows.len(), main: rows.len(), rows, reading: None }
    }

    fn many(round: u32, count: usize, total: usize) -> Found {
        let rows = (0..count).map(|i| row(&format!("{i:05}"))).collect();
        Found { round, total, main: total, rows, reading: None }
    }

    fn results(names: &[&str]) -> Results {
        let mut results = Results::new(36.0);
        results.ask(true);
        results.load(found(1, names));
        results
    }

    fn selected(results: &Results) -> Vec<String> {
        results.selected().map(|row| row.name.clone()).collect()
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
        assert_eq!(results.selected().count(), 0);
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
        assert_eq!(results.selected().count(), 0);
    }

    #[test]
    fn a_file_stays_selected_under_its_new_name() {
        let mut results = results(&["a", "b", "c"]);
        results.click(1, false, false);
        results.renamed(Path::new(r"E:\b"), Path::new(r"E:\z"));
        assert_eq!((selected(&results), results.position()), (vec!["z".to_string()], Some(1)));
        results.load(found(1, &["a", "c", "z"]));
        assert_eq!((selected(&results), results.position()), (vec!["z".to_string()], Some(2)));
        results.renamed(Path::new(r"E:\a"), Path::new(r"E:\y"));
        assert_eq!((selected(&results), results.rows()[0].name.as_str()), (vec!["z".to_string()], "y"));
    }

    #[test]
    fn deleted_files_leave_the_list_right_away() {
        let mut results = results(&["a", "b", "c", "d"]);
        results.load(Found { total: 100, main: 2, ..found(1, &["a", "b", "c", "d"]) });
        results.click(1, false, false);
        results.remove(&[r"E:\b".into(), r"E:\c".into(), r"E:\gone".into()]);
        assert_eq!((results.total(), results.others(), results.part()), (98, 97, Some(1)));
        assert_eq!(results.rows().iter().map(|row| row.name.as_str()).collect::<Vec<_>>(), ["a", "d"]);
        assert_eq!(results.selected().count(), 0);
        results.key(ListKey::Down, false, VIEW);
        assert_eq!(selected(&results), ["d"]);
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
    fn what_is_found_bit_by_bit_keeps_the_selection() {
        let read = |names: &[&str]| {
            let reading = Some(Reading { all: 9, ..Reading::default() });
            Found { reading, ..found(1, names) }
        };
        let mut results = Results::new(36.0);
        results.ask(true);
        results.load(read(&[]));
        assert!(!results.is_waiting() && results.selected().count() == 0);
        results.load(read(&["c"]));
        assert_eq!(selected(&results), ["c"]);
        results.load(read(&["a", "c", "d"]));
        assert_eq!(selected(&results), ["c"]);
        assert_eq!(results.position(), Some(1));
        // there is a line of the file in each
        assert_eq!((results.row(), results.height(), results.top(2)), (54.0, 162.0, 108.0));
        // the user looks at "d", and more is found before it
        results.scroll.offset = 120.0;
        results.load(read(&["a", "b", "b2", "c", "d"]));
        assert_eq!(results.scroll.offset, 228.0);
        results.ask(true);
        results.load(found(2, &["a"]));
        assert_eq!((results.row(), results.scroll.offset), (36.0, 0.0));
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
