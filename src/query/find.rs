//! Goes through everything the indexes know, with several threads.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::ops::Range;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::thread;

use super::hits::{Best, DRIVE, Hit, Hits, LISTED, Order};
use super::parse::parse;
use super::plan::{Name, Plan, Which, decode};
use super::rank::{Class, Kind, Merits};
use crate::index::Volume;
use crate::index::file::{Part, What};
use crate::index::live::List;
use crate::index::names;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Scope {
    #[default]
    Everywhere,
    /// Its letter.
    Drive(char),
    /// Everything in one of these.
    Folders(Vec<PathBuf>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Column {
    Name,
    Path,
    Size,
    Time,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub text: String,
    pub kind: Kind,
    pub scope: Scope,
    /// The column and whether the largest comes first. Without one the best comes first.
    pub sort: Option<(Column, bool)>,
}

impl Query {
    /// It would find everything there is.
    pub fn is_empty(&self) -> bool {
        self.kind == Kind::All && self.scope == Scope::Everywhere && parse(&self.text).is_empty()
    }
}

/// What is known about a drive besides the files on it.
#[derive(Default)]
pub struct Known {
    /// The user's projects, and for each folder whether it is one of them, or in one.
    tops: HashSet<u32>,
    projects: Vec<bool>,
    /// What was opened before and how much that counts, by the folder it is in.
    opened: HashMap<u32, Vec<(Vec<u8>, u8)>>,
}

fn name_of(name: &OsStr) -> Vec<u8> {
    let mut bytes = vec![];
    names::push(&name.encode_wide().collect::<Vec<_>>(), &mut bytes);
    bytes
}

impl Known {
    pub fn new<'a>(
        volume: &Volume,
        projects: &[PathBuf],
        opened: impl Iterator<Item = (&'a Path, u8)>,
    ) -> Self {
        let tops = projects.iter().filter_map(|path| volume.folder_at(path)).collect();
        let mut known = Self { tops, ..Self::default() };
        known.follow(volume);
        for (path, weight) in opened {
            let folder = path.parent().and_then(|folder| volume.folder_at(folder));
            if let (Some(folder), Some(name)) = (folder, path.file_name()) {
                known.opened.entry(folder).or_default().push((name_of(name), weight));
            }
        }
        known
    }

    /// There are more folders now, or they are somewhere else.
    pub fn follow(&mut self, volume: &Volume) {
        if !self.tops.is_empty() {
            self.projects = volume.with_inner(|folder| self.tops.contains(&folder));
        }
    }

    /// 0 for what was never opened.
    fn weight(&self, folder: u32, name: &[u8]) -> u8 {
        let files = self.opened.get(&folder).into_iter().flatten();
        files.filter(|(other, _)| other == name).map(|(_, weight)| *weight).max().unwrap_or(0)
    }

    fn is_in_project(&self, folder: u32) -> bool {
        is_set(&self.projects, folder)
    }
}

/// The drives that are searched, and what else is known about each.
pub type Drives<'a> = &'a [(&'a Volume, &'a Known)];

/// A drive and what this query has to know about it.
struct Ground<'a> {
    volume: &'a Volume,
    known: &'a Known,
    parts: [Part<'a>; 2],
    /// For each part and each test the codes of all names.
    codes: [Vec<Vec<u8>>; 2],
    /// For each path the folders that it ends with, and those and all that are in them.
    inside: Vec<(Vec<bool>, Vec<bool>)>,
    /// For each test the folders that have it in their names, or are in one that has. Only worth it for many
    /// files.
    below: Vec<Vec<bool>>,
    /// The folders to look in, if not in all of them.
    scope: Option<Vec<bool>>,
    /// Folders in places of programs that were asked for by their path.
    typed: Vec<bool>,
}

fn is_set(folders: &[bool], folder: u32) -> bool {
    folders.get(folder as usize) == Some(&true)
}

impl Ground<'_> {
    /// Its place in the order, or nothing if it does not match.
    fn key(&self, plan: &Plan, query: &Query, name: &Name, folder: u32, what: What) -> Option<u64> {
        let is_dir = matches!(what, What::Folder(_));
        let is_wanted = match query.kind {
            Kind::All => true,
            Kind::Folder => is_dir,
            kind => !is_dir && name.kind == kind,
        };
        if !is_wanted || !self.scope.as_ref().is_none_or(|scope| is_set(scope, folder)) {
            return None;
        }
        let mut class = name.class;
        for (_, group) in plan.groups.iter().enumerate().filter(|(i, _)| name.open & 1 << i != 0) {
            let met = group.iter().filter_map(|term| self.meet(plan, *term, name, folder)).min()?;
            class = class.max(met);
        }
        let (size, time) = match what {
            What::File { size, time } => (size, time),
            What::Folder(folder) => (0, self.volume.folder_time(folder)),
        };
        let Some((column, is_descending)) = query.sort else {
            let weight = self.known.weight(folder, name.bytes);
            let merits = Merits {
                is_other: weight == 0 && self.volume.is_other(folder) && !is_set(&self.typed, folder),
                class,
                weight,
                is_in_project: self.known.is_in_project(folder),
                is_to_open: is_dir || name.kind == Kind::Program,
                time,
            };
            return Some(merits.key());
        };
        let key = match column {
            Column::Name => name.start(),
            // the folder comes first
            Column::Path => 0,
            Column::Size => size,
            Column::Time => time.into(),
        };
        Some(if is_descending { !key } else { key })
    }

    /// How a term is met by something in this folder.
    fn meet(&self, plan: &Plan, (not, which): (bool, Which), name: &Name, folder: u32) -> Option<Class> {
        match which {
            Which::Path(path) => {
                let (ends, inside) = &self.inside[path];
                let (is_end, is_inside) = (is_set(ends, folder), is_set(inside, folder));
                match plan.paths[path].class(self.volume, folder, name.bytes, is_end, is_inside) {
                    // with something to find in the name, only that counts
                    Some(_) if !not && plan.has_names => Some(Class::Whole),
                    Some(class) => (!not).then_some(class),
                    None => not.then_some(Class::Whole),
                }
            }
            Which::Name(test) if !not => {
                let is_below = match self.below.get(test) {
                    Some(folders) => is_set(folders, folder),
                    None => self.volume.chain(folder).any(|folder| self.is_named(plan, test, folder)),
                };
                is_below.then_some(Class::Folder)
            }
            Which::Name(_) => None,
        }
    }

    /// Whether the folder has it in its own name.
    fn is_named(&self, plan: &Plan, test: usize, folder: u32) -> bool {
        match self.volume.name_in_file(folder) {
            Some((part, name)) => self.codes[part][test].get(name).is_some_and(|code| *code != 0),
            None => plan.tests[test].class(self.volume.folder_name(folder)).is_some(),
        }
    }

    /// Whether many names match, so that it is better to look at each folder only once.
    fn has_many(&self) -> bool {
        const MANY: usize = 20_000;
        let codes = self.codes.iter().flatten().flatten();
        codes.filter(|code| **code != 0).take(MANY).count() == MANY
    }
}

/// Which folders have to be known before the files can be looked at.
#[derive(Clone, Copy, PartialEq)]
enum Wanted {
    Inside(usize),
    Below(usize),
    Scope,
    Typed,
}

/// So many threads look at once.
fn threads() -> usize {
    thread::available_parallelism().map_or(1, |count| count.get().min(12))
}

/// Does all jobs, several at a time. The answers are in any order.
fn in_parallel<J: Send, R: Send>(jobs: Vec<J>, work: impl Fn(J) -> R + Sync) -> Vec<R> {
    let count = threads().min(jobs.len());
    let jobs = Mutex::new(jobs);
    let next = || jobs.lock().unwrap_or_else(PoisonError::into_inner).pop();
    let search = || std::iter::from_fn(|| next().map(&work)).collect::<Vec<_>>();
    if count < 2 {
        return search();
    }
    thread::scope(|scope| {
        let threads: Vec<_> = (0..count).map(|_| scope.spawn(search)).collect();
        threads.into_iter().flat_map(|thread| thread.join().unwrap_or_default()).collect()
    })
}

/// So many names or folders are looked at in one go.
const AT_ONCE: usize = 50_000;

fn pieces(count: usize) -> impl Iterator<Item = Range<usize>> {
    (0..count).step_by(AT_ONCE).map(move |start| start..(start + AT_ONCE).min(count))
}

/// The best `limit` of them, and how many there are. Nothing if `is_stale` says that nobody wants to know any
/// more.
pub fn find(
    drives: Drives,
    query: &Query,
    limit: usize,
    is_stale: &(dyn Fn() -> bool + Sync),
) -> Option<Hits> {
    let plan = Plan::new(&query.text);
    if query.is_empty() {
        return Some(Hits::none(plan));
    }
    let is_in_scope = |volume: &Volume| match query.scope {
        Scope::Drive(letter) => volume.top().as_os_str().as_encoded_bytes().first() == Some(&(letter as u8)),
        _ => true,
    };
    let mut grounds: Vec<(u32, Ground)> = vec![];
    for (i, (volume, known)) in (0..).zip(drives).filter(|(_, (volume, _))| is_in_scope(volume)) {
        let parts = volume.parts();
        let codes = parts.map(|part| plan.tests.iter().map(|_| vec![0; part.names()]).collect());
        let (inside, below, typed) = Default::default();
        grounds.push((i, Ground { volume, known, parts, codes, inside, below, scope: None, typed }));
    }

    let mut jobs = vec![];
    for (part, codes) in grounds.iter_mut().flat_map(|(_, ground)| ground.parts.iter().zip(&mut ground.codes))
    {
        for (test, codes) in plan.tests.iter().zip(codes) {
            let pieces = pieces(part.names()).zip(codes.chunks_mut(AT_ONCE));
            jobs.extend(pieces.map(|(names, codes)| (part, test, names, codes)));
        }
    }
    in_parallel(jobs, |(part, test, names, codes)| {
        if !is_stale() {
            test.scan(part, names, codes);
        }
    });
    if is_stale() {
        return None;
    }
    look_at_folders(&mut grounds, &plan, query);

    let mut jobs = vec![];
    for (drive, ground) in &grounds {
        for (i, part) in ground.parts.iter().enumerate() {
            jobs.extend(pieces(part.names()).map(|names| (*drive, ground, Some((i, names)), vec![])));
        }
        let lists: Vec<(u32, &List)> = ground.volume.lists().collect();
        jobs.extend(lists.chunks(500).map(|lists| (*drive, ground, None, lists.to_vec())));
    }
    let order = Order { drives, sort: query.sort };
    let found = in_parallel(jobs, |(drive, ground, names, lists)| {
        let mut best = Best::new(order, limit);
        if is_stale() {
            return best;
        }
        if let Some((i, names)) = names {
            in_part(&plan, query, ground, i, names, |key, at| {
                best.add(Hit { key, place: drive << DRIVE | i as u32, at });
            });
        }
        for (folder, list) in lists {
            in_list(&plan, query, ground, folder, list, |key, at| {
                best.add(Hit { key, place: LISTED | drive << DRIVE | folder, at });
            });
        }
        best
    });
    (!is_stale()).then(|| Hits::new(plan, found, order, limit))
}

/// Finds out what `Ground` has to know about all folders.
fn look_at_folders(grounds: &mut [(u32, Ground)], plan: &Plan, query: &Query) {
    let mut jobs = vec![];
    for (i, (_, ground)) in grounds.iter().enumerate() {
        let mut wanted: Vec<Wanted> = (0..plan.paths.len()).map(Wanted::Inside).collect();
        if plan.groups.len() > 1 && ground.has_many() {
            wanted.extend((0..plan.tests.len()).map(Wanted::Below));
        }
        if plan.has_paths && query.sort.is_none() {
            wanted.push(Wanted::Typed);
        }
        let mut tops = vec![];
        if let Scope::Folders(folders) = &query.scope {
            wanted.push(Wanted::Scope);
            tops.extend(folders.iter().filter_map(|path| ground.volume.folder_at(path)));
        }
        jobs.extend(wanted.into_iter().map(|wanted| (i, wanted, tops.clone())));
    }
    let is_one = |i: usize, wanted: Wanted, tops: &[u32], folder: u32| {
        let (_, ground) = &grounds[i];
        match wanted {
            Wanted::Inside(path) => plan.paths[path].end_with(ground.volume, folder),
            Wanted::Below(test) => ground.is_named(plan, test, folder),
            Wanted::Scope => tops.contains(&folder),
            // where such a place begins
            Wanted::Typed => {
                let volume = ground.volume;
                volume.is_other(folder)
                    && volume.parent(folder).is_some_and(|parent| !volume.is_other(parent))
                    && plan.is_typed(volume, folder)
            }
        }
    };
    // most of the work is to look at the names, and several threads can do that for one drive
    let mut parts = vec![];
    for (job, (i, ..)) in jobs.iter().enumerate() {
        parts.extend(pieces(grounds[*i].1.volume.folders()).map(|folders| (job, folders)));
    }
    let mut parts = in_parallel(parts, |(job, folders)| {
        let (i, wanted, tops) = &jobs[job];
        let ones = folders.clone().map(|folder| is_one(*i, *wanted, tops, folder as u32));
        (job, folders.start, ones.collect::<Vec<bool>>())
    });
    parts.sort_unstable_by_key(|(job, start, _)| (*job, *start));
    let mut ones: Vec<(usize, Wanted, Vec<bool>)> =
        jobs.iter().map(|(i, wanted, _)| (*i, *wanted, vec![])).collect();
    for (job, _, mut part) in parts {
        ones[job].2.append(&mut part);
    }
    let answers = in_parallel(ones, |(i, wanted, ones)| {
        let folders = grounds[i].1.volume.with_inner(|folder| is_set(&ones, folder));
        (i, wanted, ones, folders)
    });
    for (i, wanted, ones, folders) in answers {
        let (_, ground) = &mut grounds[i];
        match wanted {
            Wanted::Inside(path) => {
                ground.inside.resize(plan.paths.len(), Default::default());
                ground.inside[path] = (ones, folders);
            }
            Wanted::Below(test) => {
                ground.below.resize(plan.tests.len(), vec![]);
                ground.below[test] = folders;
            }
            Wanted::Scope => ground.scope = Some(folders),
            Wanted::Typed => ground.typed = folders,
        }
    }
}

/// Tells the key of everything that matches, and where it is in the part.
fn in_part(
    plan: &Plan,
    query: &Query,
    ground: &Ground,
    part: usize,
    names: Range<usize>,
    mut tell: impl FnMut(u64, u32),
) {
    let codes = &ground.codes[part];
    let part = &ground.parts[part];
    for i in names {
        if plan.has_names && codes.iter().all(|codes| codes[i] == 0) {
            continue;
        }
        let Some(judged) = plan.judge(|test| decode(codes[test][i])) else { continue };
        let name = Name::new(part.name(i), judged);
        for entry in part.entries(i) {
            let Some((folder, what)) = part.entry(entry) else { break };
            if ground.volume.is_current(folder, what)
                && let Some(key) = ground.key(plan, query, &name, folder, what)
            {
                tell(key, entry as u32);
            }
        }
    }
}

/// The same for what is in a folder that has changed.
fn in_list(
    plan: &Plan,
    query: &Query,
    ground: &Ground,
    folder: u32,
    list: &List,
    mut tell: impl FnMut(u64, u32),
) {
    for (i, (name, what)) in (0..).zip(list.iter()) {
        if ground.volume.is_there(folder, what)
            && let Some(judged) = plan.judge(|test| plan.tests[test].class(name))
            && let Some(key) = ground.key(plan, query, &Name::new(name, judged), folder, what)
        {
            tell(key, i);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::Column::*;
    use super::*;
    use crate::index::tests::{index, usual, write};
    use crate::query::hits::Row;
    use crate::win::volume::Root;

    /// A drive with some files on it. The later ones were changed later.
    struct World {
        dir: tempfile::TempDir,
        volume: Volume,
        known: Known,
    }

    const FILES: [(&str, usize); 16] = [
        ("orders/config.json", 20),
        ("orders/server/app-config.ts", 30),
        ("orders/server/config.rs", 10),
        ("orders/reconfigure.txt", 5),
        ("site/config/readme.md", 5),
        ("site/node_modules/vite/config.json", 1),
        ("site/node_modules/vite/readme.md", 1),
        ("Users/me/AppData/Roaming/tool/config.ini", 7),
        ("docs/重要文档/报告 final.pdf", 900),
        ("docs/安卓开发安装包.zip", 5_000),
        ("docs/reading/notes.txt", 3),
        ("docs/readme.txt", 3),
        ("tools/安装包/setup.exe", 800),
        ("tools/run.bat", 2),
        ("tools/a.zip/inside.txt", 2),
        ("music/song.mp3", 400),
    ];

    impl World {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            for (minutes, (path, size)) in (1..).zip(FILES) {
                let path = dir.path().join(path);
                write(path.clone(), size);
                let time =
                    std::time::SystemTime::now() - std::time::Duration::from_secs(60 * (100 - minutes));
                fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
            }
            let volume = index(dir.path(), &usual());
            Self { dir, volume, known: Known::default() }
        }

        fn at(&self, path: &str) -> PathBuf {
            path.split('/').fold(self.dir.path().to_path_buf(), |dir, part| dir.join(part))
        }

        /// The same, but nothing of it comes from the file any more.
        fn listed_again(mut self) -> Self {
            let mut dirs = HashSet::new();
            let mut todo = vec![self.dir.path().to_path_buf()];
            while let Some(dir) = todo.pop() {
                dirs.insert(Root::open(&dir).unwrap().id().unwrap());
                let inner = fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path());
                todo.extend(inner.filter(|path| path.is_dir()));
            }
            self.volume.update(&Root::open(self.dir.path()).unwrap(), &usual(), dirs);
            self
        }

        fn ask(&self, query: &Query) -> (Vec<Row>, usize) {
            let drives = [(&self.volume, &self.known)];
            let hits = find(&drives, query, usize::MAX, &|| false).unwrap();
            let rows = hits.rows(&drives);
            assert_eq!(rows.len(), hits.total);
            // it does not matter how many are wanted
            for limit in 1..=rows.len() {
                let some = find(&drives, query, limit, &|| false).unwrap();
                assert_eq!((some.total, some.main), (hits.total, hits.main));
                assert_eq!(some.rows(&drives), rows[..limit]);
            }
            (rows, hits.main)
        }

        fn paths(&self, rows: Vec<Row>) -> Vec<String> {
            let short = |row: Row| {
                let path =
                    row.path.strip_prefix(self.dir.path()).unwrap().to_string_lossy().replace('\\', "/");
                assert!(path.ends_with(&row.name));
                path
            };
            rows.into_iter().map(short).collect()
        }

        fn find(&self, text: &str) -> Vec<String> {
            self.paths(self.ask(&Query { text: text.into(), ..Query::default() }).0)
        }

        fn sorted(&self, text: &str) -> Vec<String> {
            let mut found = self.find(text);
            found.sort_unstable();
            found
        }
    }

    /// Everything has to work the same for what is in the file and for what has changed since then.
    fn worlds() -> [World; 2] {
        [World::new(), World::new().listed_again()]
    }

    #[test]
    fn the_best_match_comes_first_and_files_of_programs_last() {
        for world in worlds() {
            let (rows, main) = world.ask(&Query { text: "config".into(), ..Query::default() });
            assert_eq!(main, 5);
            let expected = [
                // whole names: the folder first, then the one that was changed last
                "site/config",
                "orders/server/config.rs",
                "orders/config.json",
                // a word, then only a part
                "orders/server/app-config.ts",
                "orders/reconfigure.txt",
                "Users/me/AppData/Roaming/tool/config.ini",
                "site/node_modules/vite/config.json",
            ];
            assert_eq!(world.paths(rows), expected);
        }
    }

    #[test]
    fn what_was_opened_before_comes_forward() {
        for mut world in worlds() {
            let ini = world.at("Users/me/AppData/Roaming/tool/config.ini");
            let ts = world.at("orders/server/app-config.ts");
            let json = world.at("orders/config.json");
            let opened = [(ini.as_path(), 9), (ts.as_path(), 200), (json.as_path(), 100)];
            world.known = Known::new(&world.volume, &[], opened.into_iter());
            let (rows, main) = world.ask(&Query { text: "config".into(), ..Query::default() });
            assert_eq!(main, 6);
            let found = world.paths(rows);
            assert_eq!(found[..2], ["orders/config.json", "Users/me/AppData/Roaming/tool/config.ini"]);
            // how it matches is still more important
            assert_eq!(found[4], "orders/server/app-config.ts");
        }
    }

    #[test]
    fn files_of_programs_are_not_put_last_when_their_place_was_typed() {
        for world in worlds() {
            let main = |text: &str| {
                let (rows, main) = world.ask(&Query { text: text.into(), ..Query::default() });
                (main, rows.len())
            };
            assert_eq!(main("appdata/"), (3, 3));
            assert_eq!(main("me/appdata/roaming/ config"), (1, 1));
            assert_eq!(main("site/node_mod config"), (1, 1));
            // these do not say that such a place is wanted
            assert_eq!(main("vite/ config"), (0, 1));
            assert_eq!(main("config !docs/"), (5, 7));
            assert_eq!(main("config !appdata/"), (5, 6));
        }
    }

    #[test]
    fn projects_of_the_user_come_before_the_rest() {
        for mut world in worlds() {
            assert_eq!(world.find("readme")[..2], ["docs/readme.txt", "site/config/readme.md"]);
            let site = world.at("site");
            world.known = Known::new(&world.volume, &[site], std::iter::empty());
            assert_eq!(world.find("readme")[..2], ["site/config/readme.md", "docs/readme.txt"]);
            // what comes later belongs to it as well
            write(world.at("site/later/readme.1"), 1);
            write(world.at("later/readme.2"), 1);
            let top = Root::open(world.dir.path()).unwrap();
            let site = Root::open(&world.at("site")).unwrap();
            let dirs = [top.id().unwrap(), site.id().unwrap()].into();
            world.volume.update(&top, &usual(), dirs);
            assert_eq!(world.find("readme.")[0], "site/config/readme.md");
            world.known.follow(&world.volume);
            assert_eq!(world.find("readme.")[..2], ["site/later/readme.1", "site/config/readme.md"]);
        }
    }

    #[test]
    fn one_word_is_enough_in_the_name_and_the_others_can_be_in_the_path() {
        for world in worlds() {
            assert_eq!(
                world.sorted("orders config"),
                [
                    "orders/config.json",
                    "orders/reconfigure.txt",
                    "orders/server/app-config.ts",
                    "orders/server/config.rs",
                ]
            );
            // both are in the name of this one
            assert_eq!(world.find("app config")[0], "orders/server/app-config.ts");
            assert_eq!(world.find("orders server"), ["orders/server"]);
            assert!(world.find("orders song").is_empty());
        }
    }

    #[test]
    fn words_can_be_left_out_or_chosen() {
        for world in worlds() {
            assert_eq!(
                world.sorted("config !json !app"),
                [
                    "Users/me/AppData/Roaming/tool/config.ini",
                    "orders/reconfigure.txt",
                    "orders/server/config.rs",
                    "site/config",
                ]
            );
            assert_eq!(world.sorted("song|setup"), ["music/song.mp3", "tools/安装包/setup.exe"]);
            assert_eq!(world.sorted("*.mp3 | *.exe"), ["music/song.mp3", "tools/安装包/setup.exe"]);
            assert_eq!(
                world.sorted("read*"),
                [
                    "docs/reading",
                    "docs/readme.txt",
                    "site/config/readme.md",
                    "site/node_modules/vite/readme.md",
                ]
            );
            assert_eq!(world.sorted("\"报告 final\""), ["docs/重要文档/报告 final.pdf"]);
        }
    }

    #[test]
    fn a_path_can_be_typed() {
        for world in worlds() {
            assert_eq!(world.find(r"orders\server\")[0], "orders/server/config.rs");
            assert_eq!(
                world.sorted(r"orders\server\"),
                ["orders/server/app-config.ts", "orders/server/config.rs",]
            );
            assert_eq!(
                world.sorted(r"docs\read"),
                ["docs/reading", "docs/reading/notes.txt", "docs/readme.txt",]
            );
            assert_eq!(world.sorted(r"config !\node_modules\ !\appdata\ json"), ["orders/config.json"]);
            assert_eq!(world.sorted("ders/server/*.rs"), ["orders/server/config.rs"]);
            assert_eq!(world.sorted(r"orders\ config.json"), ["orders/config.json"]);
            assert!(world.find(r"orders\config.json\").is_empty());
            // the first part has to be the end of a name, the others whole names
            assert!(world.find(r"order\server\").is_empty() && world.find(r"orders\serv\").is_empty());
            let top = world.dir.path().file_name().unwrap().to_string_lossy().into_owned();
            assert_eq!(world.find(&format!(r"{top}\")).len(), world.find("*").len());
        }
    }

    #[test]
    fn chinese_is_found_by_how_it_is_read() {
        for world in worlds() {
            assert_eq!(world.find("azb"), ["tools/安装包", "docs/安卓开发安装包.zip"]);
            assert_eq!(world.find("zywd"), ["docs/重要文档"]);
            assert_eq!(world.sorted("zywd bg"), ["docs/重要文档/报告 final.pdf"]);
            let (rows, _) = world.ask(&Query { text: "azb".into(), ..Query::default() });
            assert_eq!(&rows[1].name[rows[1].marks[0].clone()], "安装包");
        }
    }

    #[test]
    fn programs_are_found_by_the_names_of_their_shortcuts() {
        let world = World::new();
        for path in ["wxapp.js", "awx", "menu/微信.lnk", "menu/Google Chrome.lnk", "chrome_db/1"] {
            write(world.at(path), 1);
        }
        let world = World { volume: index(world.dir.path(), &usual()), ..world };
        assert_eq!(world.find("wx")[..2], ["menu/微信.lnk", "wxapp.js"]);
        assert_eq!(world.find("chrome"), ["menu/Google Chrome.lnk", "chrome_db"]);
    }

    #[test]
    fn a_kind_does_not_include_folders_with_such_a_name() {
        for world in worlds() {
            let kind = |kind| {
                let mut found = world.paths(world.ask(&Query { kind, ..Query::default() }).0);
                found.sort_unstable();
                found
            };
            assert_eq!(kind(Kind::Archive), ["docs/安卓开发安装包.zip"]);
            assert_eq!(kind(Kind::Program), ["tools/run.bat", "tools/安装包/setup.exe"]);
            assert_eq!(kind(Kind::Audio), ["music/song.mp3"]);
            assert!(kind(Kind::Folder).contains(&"tools/a.zip".to_string()));
            let (rows, _) = world.ask(&Query { text: "zip".into(), kind: Kind::Folder, ..Query::default() });
            assert_eq!(world.paths(rows), ["tools/a.zip"]);
        }
    }

    #[test]
    fn only_some_folders_can_be_searched() {
        for world in worlds() {
            let scope = Scope::Folders(vec![world.at("orders"), world.at("site"), world.at("missing")]);
            let (rows, _) = world.ask(&Query { text: "config".into(), scope, ..Query::default() });
            assert_eq!(rows.len(), 6);
            let letter = world.dir.path().to_string_lossy().chars().next().unwrap();
            let count = |letter| {
                let scope = Scope::Drive(letter);
                world.ask(&Query { text: "config".into(), scope, ..Query::default() }).0.len()
            };
            assert_eq!((count(letter), count('?')), (7, 0));
        }
    }

    #[test]
    fn columns_are_sorted_both_ways() {
        for world in worlds() {
            for (column, first, last) in [
                (Name, "orders/server/app-config.ts", "orders/reconfigure.txt"),
                (Path, "orders/config.json", "Users/me/AppData/Roaming/tool/config.ini"),
                (Size, "site/config", "orders/server/app-config.ts"),
            ] {
                let sorted = |is_descending| {
                    let sort = Some((column, is_descending));
                    let (rows, main) = world.ask(&Query { text: "config".into(), sort, ..Query::default() });
                    assert_eq!(main, 7);
                    world.paths(rows)
                };
                let (up, mut down) = (sorted(false), sorted(true));
                assert_eq!((up[0].as_str(), up[6].as_str()), (first, last), "{column:?}");
                down.reverse();
                assert_eq!(up, down, "{column:?}");
            }
            let sort = Some((Time, true));
            let (rows, _) = world.ask(&Query { text: "*.*".into(), sort, ..Query::default() });
            assert!(rows.is_sorted_by_key(|row| std::cmp::Reverse(row.time)));
            let sort = Some((Name, false));
            let (rows, _) = world.ask(&Query { text: "*".into(), sort, ..Query::default() });
            assert!(rows.is_sorted_by_key(|row| row.name.to_ascii_lowercase()));
        }
    }

    #[test]
    fn paths_are_in_the_order_of_a_tree() {
        let world = World::new();
        for path in ["Box/a b/note", "box/A/note", "box/a/z/note", "box/a.b/note", "box/note", "boxes/note"] {
            write(world.at(path), 1);
        }
        let world = World { volume: index(world.dir.path(), &usual()), ..world };
        let check = |world: &World| {
            let sort = Some((Path, false));
            let (rows, _) = world.ask(&Query { text: "note".into(), sort, ..Query::default() });
            let folder = |row: &Row| {
                let path = row.path.to_string_lossy().to_ascii_lowercase();
                let mut parts: Vec<String> = path.split('\\').map(String::from).collect();
                (parts.pop(), parts).1
            };
            assert_eq!(rows.len(), 7);
            assert!(rows.is_sorted_by_key(folder), "{rows:?}");
        };
        check(&world);
        check(&world.listed_again());
    }

    #[test]
    fn chinese_next_to_what_was_typed_changes_nothing() {
        let world = World::new();
        write(world.at("orders/config配置.txt"), 1);
        let world = World { volume: index(world.dir.path(), &usual()), ..world };
        assert!(world.find("config").contains(&"orders/config配置.txt".into()));
    }

    #[test]
    fn what_is_gone_is_not_found() {
        let mut world = World::new().listed_again();
        fs::rename(world.at("orders/server"), world.at("docs/server")).unwrap();
        fs::remove_dir_all(world.at("music")).unwrap();
        let ids = ["orders", "docs"].map(|dir| Root::open(&world.at(dir)).unwrap().id().unwrap());
        let top = Root::open(world.dir.path()).unwrap();
        let dirs = ids.into_iter().chain([top.id().unwrap()]).collect();
        world.volume.update(&top, &usual(), dirs);
        assert_eq!(world.find("server"), ["docs/server"]);
        assert_eq!(world.find("app-config"), ["docs/server/app-config.ts"]);
        assert!(world.find("song").is_empty() && world.find("music").is_empty());
    }

    #[test]
    fn what_was_looked_for_is_pointed_out() {
        let world = World::new();
        let marks = |text: &str| {
            let (rows, _) = world.ask(&Query { text: text.into(), ..Query::default() });
            let row = rows.into_iter().next().unwrap();
            row.marks.iter().map(|mark| row.name[mark.clone()].to_string()).collect::<Vec<_>>()
        };
        assert_eq!(marks("CONFIG app"), ["app", "config"]);
        assert_eq!(marks("app- -con"), ["app-con"]);
        assert_eq!(marks("orders reconfig"), ["reconfig"]);
        assert_eq!(marks("*.mp3"), [".mp3"]);
        assert_eq!(marks(r"music\"), Vec::<String>::new());
    }

    #[test]
    fn nothing_typed_finds_nothing_and_an_old_question_is_given_up() {
        let world = World::new();
        assert!(world.find("").is_empty() && world.find(" | ").is_empty());
        let query = Query { text: "config".into(), ..Query::default() };
        assert!(find(&[(&world.volume, &world.known)], &query, 9, &|| true).is_none());
    }
}
