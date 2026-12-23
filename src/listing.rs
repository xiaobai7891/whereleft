//! What the folder list shows: search, sorting, the "recent 20" cut and time wording.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use windows::Win32::Globalization::{CompareStringEx, LINGUISTIC_IGNORECASE, SORT_DIGITSASNUMBERS};
use windows::core::PCWSTR;

use crate::history::{DirEntry, path_key};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum SortKey {
    Name,
    Path,
    LastUsed,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sort {
    pub key: SortKey,
    pub descending: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DirState {
    Unknown,
    Exists,
    Missing,
    Offline,
    NoAccess,
}

pub struct Filter<'a> {
    pub query: &'a str,
    pub sort: Sort,
    /// Applies to the most recently used folders, and only while nothing is being searched.
    pub limit: Option<usize>,
    pub hidden: &'a HashSet<String>,
    /// These come first, however long ago they were used.
    pub favorites: &'a HashSet<String>,
    /// Searched together with the paths.
    pub notes: &'a HashMap<String, String>,
}

/// Indexes into `entries` in display order. The sets and `states` use `history::path_key`.
pub fn visible_rows(entries: &[DirEntry], states: &HashMap<String, DirState>, filter: &Filter) -> Vec<usize> {
    let comparable = |text: &str| text.to_lowercase().replace('/', "\\");
    let words: Vec<String> = filter.query.split_whitespace().map(comparable).collect();
    let mut rows: Vec<usize> = (0..entries.len())
        .filter(|&i| {
            let key = path_key(&entries[i].path);
            let note = filter.notes.get(&key).map(|note| comparable(note)).unwrap_or_default();
            words.iter().all(|word| key.contains(word) || note.contains(word))
                && !filter.hidden.contains(&key)
                && states.get(&key) != Some(&DirState::Missing)
        })
        .collect();
    let favorite: Vec<bool> =
        entries.iter().map(|entry| filter.favorites.contains(&path_key(&entry.path))).collect();
    if let (Some(limit), true) = (filter.limit, words.is_empty()) {
        rows.sort_by_key(|&i| std::cmp::Reverse(entries[i].last_used_ms));
        let mut place = 0;
        rows.retain(|&i| {
            place += 1;
            place <= limit || favorite[i]
        });
    }
    rows.sort_by(|&a, &b| {
        favorite[b].cmp(&favorite[a]).then_with(|| compare(&entries[a], &entries[b], filter.sort))
    });
    rows
}

fn compare(a: &DirEntry, b: &DirEntry, sort: Sort) -> Ordering {
    let directed = |order: Ordering| {
        if sort.descending { order.reverse() } else { order }
    };
    let path = || compare_text(&a.path.to_string_lossy(), &b.path.to_string_lossy());
    match sort.key {
        SortKey::Name => directed(compare_text(&a.name, &b.name)).then_with(path),
        SortKey::Path => directed(path()),
        SortKey::LastUsed => match (a.last_used_ms, b.last_used_ms) {
            (Some(a), Some(b)) => directed(a.cmp(&b)),
            (a, b) => b.is_some().cmp(&a.is_some()),
        }
        .then_with(path),
    }
}

/// The user's own language order, so Chinese names sort by pinyin and `app2` precedes `app10`.
fn compare_text(a: &str, b: &str) -> Ordering {
    let wide = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let flags = LINGUISTIC_IGNORECASE | SORT_DIGITSASNUMBERS;
    let result = unsafe { CompareStringEx(PCWSTR::null(), flags, &wide(a), &wide(b), None, None, None) };
    match result.0 {
        1 => Ordering::Less,
        3 => Ordering::Greater,
        _ => a.cmp(b),
    }
}

/// What can be ticked with one click.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Batch {
    Favorite,
    Hour,
    Day,
    Week,
    /// Used on several of the last 30 days.
    Frequent,
    /// Everything on display.
    All,
}

pub const BATCHES: [Batch; 6] =
    [Batch::Favorite, Batch::Hour, Batch::Day, Batch::Week, Batch::Frequent, Batch::All];
/// How far back `Batch::Frequent` looks.
pub const FREQUENT_SPAN_MS: i64 = 30 * 24 * 3_600_000;

impl Batch {
    /// `days_used`: on how many different days within `FREQUENT_SPAN_MS`.
    pub fn includes(self, favorite: bool, last_used_ms: Option<i64>, days_used: usize, now_ms: i64) -> bool {
        const HOUR: i64 = 3_600_000;
        const SEVERAL_DAYS: usize = 5;
        let within = |span| last_used_ms.is_some_and(|last| now_ms.saturating_sub(last) <= span);
        match self {
            Self::Favorite => favorite,
            Self::Hour => within(HOUR),
            Self::Day => within(24 * HOUR),
            Self::Week => within(7 * 24 * HOUR),
            Self::Frequent => days_used >= SEVERAL_DAYS,
            Self::All => true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum When {
    JustNow,
    MinutesAgo(u32),
    Today(u16, u16),
    Yesterday(u16, u16),
    Date { month: u16, day: u16, hour: u16, minute: u16 },
    FullDate { year: u16, month: u16, day: u16 },
}

pub fn format_when(then: LocalTime, now: LocalTime, elapsed_ms: i64) -> When {
    let minutes = elapsed_ms / 60_000;
    let LocalTime { year, month, day, hour, minute } = then;
    match day_number(now) - day_number(then) {
        _ if minutes < 1 => When::JustNow,
        _ if minutes < 60 => When::MinutesAgo(minutes as u32),
        0 => When::Today(hour, minute),
        1 => When::Yesterday(hour, minute),
        _ if year == now.year => When::Date { month, day, hour, minute },
        _ => When::FullDate { year, month, day },
    }
}

/// Days since a fixed date in the proleptic Gregorian calendar.
pub fn day_number(t: LocalTime) -> i32 {
    let (month, day) = (i32::from(t.month), i32::from(t.day));
    // count years from March so the leap day is the last day of the year
    let year = i32::from(t.year) - i32::from(month <= 2);
    let month = (month + 9) % 12;
    365 * year + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::path_key;
    use std::path::PathBuf;

    #[test]
    fn batches_go_by_time_or_by_days() {
        const HOUR: i64 = 3_600_000;
        let now = 1_000 * HOUR;
        let picked = |hours_ago: Option<i64>, days: usize| {
            let last = hours_ago.map(|hours| now - hours * HOUR);
            BATCHES.map(|batch| batch.includes(false, last, days, now))
        };
        assert_eq!(picked(Some(1), 1), [false, true, true, true, false, true]);
        assert_eq!(picked(Some(2), 4), [false, false, true, true, false, true]);
        assert_eq!(picked(Some(24), 5), [false, false, true, true, true, true]);
        assert_eq!(picked(Some(25), 0), [false, false, false, true, false, true]);
        assert_eq!(picked(Some(7 * 24 + 1), 0), [false, false, false, false, false, true]);
        // a clock that was wrong once
        assert_eq!(picked(Some(-5), 0), [false, true, true, true, false, true]);
        // added by hand and never used
        assert_eq!(picked(None, 0), [false, false, false, false, false, true]);
        let hour = |last| Batch::Hour.includes(false, Some(last), 0, now);
        assert!(hour(i64::MAX) && !hour(i64::MIN));
        assert!(Batch::Favorite.includes(true, None, 0, now));
    }

    const NEWEST: Sort = Sort { key: SortKey::LastUsed, descending: true };

    fn entry(path: &str, time: Option<i64>) -> DirEntry {
        let path = PathBuf::from(path);
        DirEntry { name: path.file_name().unwrap().to_string_lossy().into_owned(), path, last_used_ms: time }
    }

    #[derive(Default)]
    struct Marks {
        hidden: HashSet<String>,
        favorites: HashSet<String>,
        notes: HashMap<String, String>,
    }

    impl Marks {
        fn filter<'a>(&'a self, query: &'a str, sort: Sort, limit: Option<usize>) -> Filter<'a> {
            let Self { hidden, favorites, notes } = self;
            Filter { query, sort, limit, hidden, favorites, notes }
        }
    }

    fn names(entries: &[DirEntry], filter: &Filter) -> Vec<String> {
        names_with(entries, &HashMap::new(), filter)
    }

    fn names_with(entries: &[DirEntry], states: &HashMap<String, DirState>, filter: &Filter) -> Vec<String> {
        visible_rows(entries, states, filter).into_iter().map(|i| entries[i].name.clone()).collect()
    }

    #[test]
    fn search_needs_every_word_and_ignores_limit() {
        let mut entries: Vec<_> = (0..30).map(|i| entry(&format!(r"E:\x\p{i}"), Some(1000 - i))).collect();
        entries.push(entry(r"E:\work\订单系统", Some(1)));
        entries.push(entry(r"E:\other\订单系统2", Some(2)));
        let marks = Marks::default();
        let filter = |query| marks.filter(query, NEWEST, Some(20));
        assert_eq!(names(&entries, &filter("订单 WORK")), ["订单系统"]);
        assert_eq!(names(&entries, &filter("e:/work")), ["订单系统"]);
        assert_eq!(names(&entries, &filter("  ")).len(), 20);
        assert!(names(&entries, &filter("nothing")).is_empty());
    }

    #[test]
    fn search_looks_into_notes_too() {
        let entries = [entry(r"E:\okx2", Some(2)), entry(r"E:\shop", Some(1))];
        let notes = [(r"e:\okx2", "Trading A/B 测试"), (r"e:\shop", "")];
        let notes = notes.map(|(key, note)| (key.to_string(), note.to_string())).into();
        let marks = Marks { notes, ..Marks::default() };
        for query in ["测试", "trading", "OKX 测试", "a/b"] {
            assert_eq!(names(&entries, &marks.filter(query, NEWEST, None)), ["okx2"], "{query}");
        }
        assert!(names(&entries, &marks.filter("shop 测试", NEWEST, None)).is_empty());
    }

    #[test]
    fn limit_takes_the_most_recent_then_sorts_them() {
        let entries = [entry(r"E:\old", Some(1)), entry(r"E:\b", Some(3)), entry(r"E:\a", Some(2))];
        let sort = Sort { key: SortKey::Name, descending: false };
        assert_eq!(names(&entries, &Marks::default().filter("", sort, Some(2))), ["a", "b"]);
    }

    #[test]
    fn favorites_come_first_and_are_never_cut_off() {
        let mut entries: Vec<_> = (0..5).map(|i| entry(&format!(r"E:\p{i}"), Some(10 - i))).collect();
        entries.push(entry(r"E:\Rare", None));
        let favorites = HashSet::from([r"e:\rare".to_string(), r"e:\p1".to_string()]);
        let mut marks = Marks { favorites, ..Marks::default() };
        // p1 is one of the 3 most recent anyway, so it takes nobody else's place
        assert_eq!(names(&entries, &marks.filter("", NEWEST, Some(3))), ["p1", "Rare", "p0", "p2"]);
        let by_name = Sort { key: SortKey::Name, descending: true };
        assert_eq!(names(&entries, &marks.filter("", by_name, Some(3))), ["Rare", "p1", "p2", "p0"]);
        assert_eq!(names(&entries, &marks.filter("p", NEWEST, None)), ["p1", "p0", "p2", "p3", "p4"]);
        marks.hidden.insert(r"e:\rare".into());
        assert_eq!(names(&entries, &marks.filter("", NEWEST, Some(3))), ["p1", "p0", "p2"]);
    }

    #[test]
    fn hides_missing_and_hidden_but_keeps_offline_and_unknown() {
        let entries = ["exists", "missing", "offline", "denied", "unknown", "hidden"]
            .map(|n| entry(&format!(r"E:\{n}"), None));
        let state = |n: &str, s| (path_key(&PathBuf::from(format!(r"E:\{n}"))), s);
        let states = HashMap::from([
            state("exists", DirState::Exists),
            state("missing", DirState::Missing),
            state("offline", DirState::Offline),
            state("denied", DirState::NoAccess),
        ]);
        let marks = Marks { hidden: [r"e:\hidden".to_string()].into(), ..Marks::default() };
        let mut shown = names_with(&entries, &states, &marks.filter("", NEWEST, None));
        shown.sort();
        assert_eq!(shown, ["denied", "exists", "offline", "unknown"]);
    }

    #[test]
    fn entries_without_time_sort_last_in_both_directions() {
        let entries = [entry(r"E:\none", None), entry(r"E:\one", Some(1)), entry(r"E:\two", Some(2))];
        let marks = Marks::default();
        let by = |descending| marks.filter("", Sort { key: SortKey::LastUsed, descending }, None);
        assert_eq!(names(&entries, &by(true)), ["two", "one", "none"]);
        assert_eq!(names(&entries, &by(false)), ["one", "two", "none"]);
    }

    #[test]
    fn name_and_path_sort_ignore_case_and_order_numbers_naturally() {
        let entries = [entry(r"E:\z\App10", None), entry(r"D:\y\app2", None), entry(r"C:\x\Bee", None)];
        let marks = Marks::default();
        let by = |key, descending| marks.filter("", Sort { key, descending }, None);
        assert_eq!(names(&entries, &by(SortKey::Name, false)), ["app2", "App10", "Bee"]);
        assert_eq!(names(&entries, &by(SortKey::Name, true)), ["Bee", "App10", "app2"]);
        assert_eq!(names(&entries, &by(SortKey::Path, false)), ["Bee", "app2", "App10"]);
    }

    const MINUTE: i64 = 60_000;
    const HOUR: i64 = 60 * MINUTE;

    fn at(year: u16, month: u16, day: u16, hour: u16, minute: u16) -> LocalTime {
        LocalTime { year, month, day, hour, minute }
    }

    #[test]
    fn recent_times_count_minutes() {
        let now = at(2026, 12, 23, 0, 30);
        assert_eq!(format_when(now, now, 59_999), When::JustNow);
        assert_eq!(format_when(now, now, MINUTE), When::MinutesAgo(1));
        // 59 minutes ago is still "minutes ago" even though it was yesterday
        assert_eq!(format_when(at(2026, 12, 22, 23, 31), now, 59 * MINUTE), When::MinutesAgo(59));
    }

    #[test]
    fn future_time_is_just_now() {
        assert_eq!(format_when(at(2027, 1, 5, 0, 0), at(2026, 12, 23, 0, 0), -300 * HOUR), When::JustNow);
    }

    #[test]
    fn older_times_use_the_calendar() {
        let now = at(2027, 1, 1, 12, 0);
        assert_eq!(format_when(at(2027, 1, 1, 10, 5), now, 2 * HOUR), When::Today(10, 5));
        assert_eq!(format_when(at(2026, 12, 31, 23, 59), now, 12 * HOUR), When::Yesterday(23, 59));
        assert_eq!(
            format_when(at(2026, 12, 30, 9, 0), now, 51 * HOUR),
            When::FullDate { year: 2026, month: 12, day: 30 }
        );
        let march = at(2028, 3, 1, 8, 0);
        assert_eq!(format_when(at(2028, 2, 29, 7, 0), march, 25 * HOUR), When::Yesterday(7, 0));
        assert_eq!(
            format_when(at(2028, 2, 28, 7, 30), march, 48 * HOUR),
            When::Date { month: 2, day: 28, hour: 7, minute: 30 }
        );
    }
}
