use std::collections::BTreeSet;
use std::sync::mpsc::{RecvTimeoutError, channel};

use tempfile::TempDir;

use super::*;
use crate::index::file::{Base, Stamp};
use crate::index::places::Places;
use crate::index::walk::walk;
use crate::win::volume::Root;

const DRIVE: Drive = Drive { letter: 'T', serial: 0x1234_abcd };
const PATIENCE: Duration = Duration::from_secs(20);

/// A folder that is taken for a drive, and a finder for it.
struct World {
    drive: TempDir,
    home: TempDir,
    finder: Option<Finder>,
    answers: Receiver<Answer>,
    state: IndexState,
    round: u32,
    idle_look: Duration,
    visit: Duration,
    /// The user is playing.
    is_busy: Arc<AtomicBool>,
}

impl Drop for World {
    /// The folders can only be deleted once nobody uses the indexes any more.
    fn drop(&mut self) {
        self.finder = None;
        while self.answers.recv_timeout(PATIENCE).is_ok() {}
    }
}

fn rules(other: &[&str]) -> Rules {
    Rules { other: other.iter().map(|rule| rule.to_string()).collect(), ..Rules::default() }
}

fn query(text: &str) -> Query {
    Query { text: text.into(), ..Query::default() }
}

const BOTH: [&str; 2] = ["orders/config.json", "web/node_modules/vite/config.json"];

impl World {
    /// `None` if there is no journal here.
    fn new() -> Option<Self> {
        let (drive, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        Root::open(drive.path()).unwrap().journal().ok()?;
        let answers = channel().1;
        let world = Self {
            drive,
            home,
            finder: None,
            answers,
            state: IndexState::default(),
            round: 0,
            idle_look: Duration::from_millis(100),
            visit: Duration::from_secs(3_600),
            is_busy: Arc::default(),
        };
        BOTH.iter().for_each(|path| world.write(path));
        Some(world)
    }

    fn at(&self, path: &str) -> PathBuf {
        path.split('/').fold(self.drive.path().to_path_buf(), |dir, part| dir.join(part))
    }

    fn write(&self, path: &str) {
        let path = self.at(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
    }

    fn start(&mut self) {
        let (sender, answers) = channel();
        let top = self.drive.path().to_path_buf();
        let pace = Pace {
            look: Duration::from_millis(50),
            idle_look: self.idle_look,
            release: Duration::from_millis(300),
            rest: Duration::from_secs(3_600),
            again: Duration::from_secs(3_600),
            sizes: Duration::from_millis(100),
            visit: self.visit,
            typing: Duration::from_millis(1),
            patience: Duration::from_secs(10),
            locate: Duration::from_millis(50),
        };
        let is_busy = self.is_busy.clone();
        let computer = Computer {
            drives: Box::new(move || vec![(DRIVE, top.clone())]),
            is_busy: Box::new(move || is_busy.load(Ordering::Relaxed)),
        };
        let finder = Finder::start_with(
            self.dir(),
            self.home.path().join("searched.json"),
            computer,
            pace,
            move |answer| {
                let _ = sender.send(answer);
            },
        );
        (self.finder, self.answers, self.state) = (Some(finder), answers, IndexState::default());
    }

    fn dir(&self) -> PathBuf {
        self.home.path().join("index")
    }

    fn tell(&self, order: Order) {
        self.finder.as_ref().unwrap().tell(order);
    }

    /// Starts it and waits until everything can be searched.
    fn open(&mut self) {
        self.start();
        self.tell(Order::Settings(true, rules(&["node_modules"]), vec![]));
        self.tell(Order::InUse(true));
        self.wait_until_ready();
    }

    fn wait_until_ready(&mut self) {
        self.wait_for_state(|state| state.ready == ['T'] && state.building.is_none() && !state.is_outdated);
    }

    fn next(&mut self) -> Option<Found> {
        match self.answers.recv_timeout(PATIENCE) {
            Ok(Answer::State(state)) => {
                self.state = state;
                None
            }
            Ok(Answer::Found(_, found)) => Some(found),
            Ok(Answer::Exported(_)) => None,
            Err(error) => panic!("{error}, {:?}", self.state),
        }
    }

    fn wait_for_state(&mut self, is_right: impl Fn(&IndexState) -> bool) {
        while !is_right(&self.state) {
            self.next();
        }
    }

    fn ask(&mut self, text: &str) {
        self.round += 1;
        self.tell(Order::Ask(Asker::Page, self.round, query(text), 100));
    }

    /// Waits until this is the answer to the last question.
    fn wait_for(&mut self, expected: &[&str]) -> Found {
        let mut last = vec![];
        let start = Instant::now();
        while start.elapsed() < PATIENCE {
            let Some(found) = self.next().filter(|found| found.round == self.round) else { continue };
            last = found.rows.iter().map(|row| row.path.clone()).collect();
            if last == expected.iter().map(|path| self.at(path)).collect::<Vec<_>>() {
                return found;
            }
        }
        panic!("{last:?} instead of {expected:?}");
    }

    /// The names of the files in the folder for the indexes.
    fn files(&self) -> Vec<String> {
        let files = fs::read_dir(self.dir()).into_iter().flatten().flatten();
        files.map(|file| file.file_name().to_string_lossy().into_owned()).collect()
    }

    /// The only one there is.
    fn index(&self) -> PathBuf {
        let files = self.files();
        let indexes: Vec<_> = files.iter().filter(|name| name.ends_with(".idx")).collect();
        assert_eq!(indexes.len(), 1, "{files:?}");
        self.dir().join(indexes[0])
    }

    /// Ends it, and waits until it has let go of its files.
    fn close(&mut self) {
        self.finder = None;
        while !matches!(self.answers.recv_timeout(PATIENCE), Err(RecvTimeoutError::Disconnected)) {}
    }
}

#[test]
fn what_is_done_to_files_shows_up_in_the_answer() {
    let Some(mut world) = World::new() else { return };
    world.open();
    world.ask("config");
    assert_eq!(world.wait_for(&BOTH).main, 1);
    world.write("web/app-config.ts");
    world.wait_for(&[BOTH[0], "web/app-config.ts", BOTH[1]]);
    fs::rename(world.at("orders"), world.at("bills")).unwrap();
    fs::remove_file(world.at("web/app-config.ts")).unwrap();
    world.wait_for(&["bills/config.json", BOTH[1]]);
}

#[test]
fn only_the_last_question_counts() {
    let Some(mut world) = World::new() else { return };
    world.open();
    for _ in 0..100 {
        world.ask("json");
    }
    world.ask("vite");
    let mut rounds = vec![];
    while rounds.last() != Some(&world.round) {
        rounds.extend(world.next().map(|found| found.round));
    }
    assert!(rounds.is_sorted() && rounds.len() < 50, "{rounds:?}");
    // the other window has its own
    world.tell(Order::Ask(Asker::Quick, 1, query("orders"), 10));
    let quick = loop {
        if let Answer::Found(Asker::Quick, found) = world.answers.recv_timeout(PATIENCE).unwrap() {
            break found;
        }
    };
    assert_eq!((quick.round, quick.total), (1, 1));
}

#[test]
fn as_many_rows_come_as_are_wanted() {
    let Some(mut world) = World::new() else { return };
    (0..20).for_each(|i| world.write(&format!("many/{i}.log")));
    world.open();
    world.tell(Order::Ask(Asker::Page, 1, query("*.log"), 5));
    let mut counts = vec![];
    while counts.last() != Some(&(12, 20)) {
        if let Some(found) = world.next() {
            counts.push((found.rows.len(), found.total));
            world.tell(Order::More(Asker::Page, 12));
        }
    }
    assert_eq!(counts, [(5, 20), (12, 20)]);
}

#[test]
fn an_index_is_used_again_after_the_next_start() {
    let Some(mut world) = World::new() else { return };
    world.open();
    let index = world.index();
    world.close();
    world.write("orders/later/config.yaml");
    world.open();
    world.ask("config.yaml");
    world.wait_for(&["orders/later/config.yaml"]);
    assert_eq!(world.index(), index);
    // the same after it was turned off
    world.tell(Order::Settings(false, rules(&["node_modules"]), vec![]));
    world.wait_for_state(|state| state.ready.is_empty());
    world.write("orders/config.xml");
    world.tell(Order::Settings(true, rules(&["node_modules"]), vec![]));
    world.wait_for_state(|state| state.ready == ['T']);
    world.ask("config.xml");
    world.wait_for(&["orders/config.xml"]);
    assert_eq!(world.index(), index);
}

#[test]
fn nothing_is_left_after_it_was_removed() {
    let Some(mut world) = World::new() else { return };
    world.open();
    world.tell(Order::Opened(world.at(BOTH[0])));
    world.tell(Order::Remove);
    world.wait_for_state(|state| state.ready.is_empty());
    world.close();
    assert_eq!(fs::read_dir(world.home.path()).unwrap().count(), 0);
}

#[test]
fn nothing_happens_before_the_user_wants_it() {
    let Some(mut world) = World::new() else { return };
    world.start();
    world.tell(Order::Settings(false, Rules::default(), vec![]));
    world.tell(Order::InUse(true));
    world.ask("config");
    let answer = world.answers.recv_timeout(Duration::from_millis(500));
    assert!(matches!(answer, Err(RecvTimeoutError::Timeout)));
    assert!(world.files().is_empty());
}

#[test]
fn it_is_not_written_after_it_was_cancelled_until_the_user_wants_that() {
    let Some(mut world) = World::new() else { return };
    for i in 0..3_000 {
        world.write(&format!("many/{}/{i}.txt", i % 1_000));
    }
    world.start();
    world.tell(Order::Settings(true, Rules::default(), vec![]));
    world.tell(Order::Cancel);
    world.tell(Order::InUse(true));
    let more = world.answers.recv_timeout(Duration::from_millis(500));
    assert!(matches!(more, Err(RecvTimeoutError::Timeout)));
    world.tell(Order::Build);
    world.wait_for_state(|state| state.building.is_some());
    world.tell(Order::Cancel);
    world.wait_for_state(|state| state.building.is_none());
    // it may have been quicker than we were
    let files = world.files();
    assert!(files.is_empty() || !world.state.ready.is_empty(), "{files:?}");
    world.tell(Order::Build);
    world.wait_until_ready();
    // it can be removed even while it is written
    world.tell(Order::Build);
    world.wait_for_state(|state| state.building.is_some());
    world.tell(Order::Remove);
    world.wait_for_state(|state| state.building.is_none());
    world.close();
    assert_eq!(fs::read_dir(world.home.path()).unwrap().count(), 0);
}

#[test]
fn other_rules_lead_to_another_index() {
    let Some(mut world) = World::new() else { return };
    world.open();
    world.ask("config");
    world.wait_for(&BOTH);
    let index = world.index();
    world.tell(Order::Settings(true, rules(&["node_modules", "orders"]), vec![]));
    while world.next().is_none_or(|found| found.main != 0) {}
    assert_ne!(world.index(), index);
    let skipped = vec![world.at("web")];
    world.tell(Order::Settings(true, Rules { skipped, ..Rules::default() }, vec![]));
    world.wait_for(&BOTH[..1]);
}

#[test]
fn a_skipped_folder_is_the_one_at_its_path() {
    const SECRET: &str = "orders/secret/my-config.toml";
    let Some(mut world) = World::new() else { return };
    world.write(SECRET);
    world.start();
    let skipped = vec![world.at("orders/secret")];
    world.tell(Order::Settings(true, Rules { skipped, ..rules(&["node_modules"]) }, vec![]));
    world.tell(Order::InUse(true));
    world.wait_until_ready();
    world.ask("config");
    world.wait_for(&BOTH);
    let index = world.index();
    // it is made anew
    fs::remove_dir_all(world.at("orders/secret")).unwrap();
    world.write(SECRET);
    world.write("web/my-config.1");
    world.wait_for(&[BOTH[0], "web/my-config.1", BOTH[1]]);
    // it has another name, and another one has its name
    fs::rename(world.at("orders/secret"), world.at("orders/public")).unwrap();
    world.write("orders/server/my-config.2");
    fs::rename(world.at("orders/server"), world.at("orders/secret")).unwrap();
    fs::remove_file(world.at("web/my-config.1")).unwrap();
    world.wait_for(&[BOTH[0], "orders/public/my-config.toml", BOTH[1]]);
    // so are the folders it is in
    fs::remove_dir_all(world.at("orders")).unwrap();
    world.write(SECRET);
    world.write("orders/config.json");
    world.wait_for(&BOTH);
    // there is no need to go through the whole drive for that
    assert_eq!(world.index(), index);
}

#[test]
fn the_old_index_is_used_until_there_is_a_new_one() {
    let Some(mut world) = World::new() else { return };
    let root = Root::open(world.drive.path()).unwrap();
    let journal = root.journal().unwrap();
    let places = Places::default();
    // the journal has been started anew since then
    let (serial, journal, usn) = (DRIVE.serial, journal.id + 1, journal.next);
    let tree = walk(&root, &places, 1, false, &|_| true).unwrap().unwrap();
    let old = build::new_file(&world.dir(), &Source::Drive(DRIVE), 5);
    fs::create_dir_all(world.dir()).unwrap();
    Base::write(tree, Stamp { serial, journal, usn, places: places.mark() }, &old).unwrap();
    world.write("orders/later.txt");
    world.start();
    world.tell(Order::Settings(true, Rules::default(), vec![]));
    world.ask("orders|later");
    world.wait_for(&["orders"]);
    world.wait_for(&["orders", "orders/later.txt"]);
    world.wait_until_ready();
    assert_ne!(world.index(), old);
}

#[test]
fn a_damaged_index_is_replaced() {
    let Some(mut world) = World::new() else { return };
    world.open();
    let index = world.index();
    world.close();
    fs::write(&index, "nothing that makes sense").unwrap();
    fs::write(index.with_extension("tmp"), "not finished").unwrap();
    world.open();
    assert_ne!(world.index(), index);
    assert!(world.files().iter().all(|name| !name.ends_with("tmp")), "{:?}", world.files());
}

#[test]
fn the_memory_is_given_back_when_nobody_is_searching() {
    let Some(mut world) = World::new() else { return };
    world.open();
    let index = world.index();
    // nobody can write to a file that is in use
    let is_in_use = || fs::File::options().write(true).open(&index).is_err();
    assert!(is_in_use());
    world.tell(Order::InUse(false));
    let start = Instant::now();
    while is_in_use() {
        assert!(start.elapsed() < PATIENCE);
        thread::sleep(Duration::from_millis(20));
    }
    world.write("orders/config.toml");
    // it only takes note of where something has changed
    thread::sleep(Duration::from_millis(500));
    assert!(!is_in_use());
    world.ask("config.toml");
    world.wait_for(&["orders/config.toml"]);
    assert!(is_in_use());
}

#[test]
fn what_was_opened_is_offered_and_comes_first() {
    let Some(mut world) = World::new() else { return };
    world.open();
    world.ask("");
    world.wait_for(&[]);
    world.tell(Order::Opened(world.at(BOTH[1])));
    // that is on another drive
    world.tell(Order::Opened(r"Q:\config.json".into()));
    let found = world.wait_for(&BOTH[1..]);
    assert_eq!((found.total, found.rows[0].size, found.rows[0].is_dir), (1, Some(1), false));
    world.ask("config");
    world.wait_for(&[BOTH[1], BOTH[0]]);
    let to = "web/node_modules/vite/other.json";
    fs::rename(world.at(BOTH[1]), world.at(to)).unwrap();
    world.tell(Order::Moved(world.at(BOTH[1]), Some(world.at(to))));
    world.ask("");
    world.wait_for(&[to]);
    world.ask("*.json");
    world.wait_for(&[to, BOTH[0]]);
    world.close();
    world.open();
    world.ask("");
    world.wait_for(&[to]);
}

#[test]
fn the_size_of_folders_follows_what_is_in_them() {
    let Some(mut world) = World::new() else { return };
    world.open();
    let wait_for_size = |world: &mut World, text: &str, size: u64| {
        world.ask(text);
        while world.next().is_none_or(|found| found.rows.first().is_none_or(|row| row.size != Some(size))) {}
    };
    wait_for_size(&mut world, "folder:orders", 1);
    fs::write(world.at("orders/new.txt"), "x".repeat(100)).unwrap();
    while world.next().is_none_or(|found| found.rows[0].size != Some(101)) {}
    // the same for one that was opened before
    world.tell(Order::Opened(world.at("orders")));
    wait_for_size(&mut world, "", 101);
}

#[test]
fn everything_that_is_found_can_be_written_into_a_file() {
    let Some(mut world) = World::new() else { return };
    world.open();
    for i in 0..300 {
        world.write(&format!("many/{i}.txt"));
    }
    world.ask("many .txt");
    while world.next().is_none_or(|found| found.total != 300) {}
    let export = |world: &World, file: &Path| {
        world.tell(Order::Export(query("many .txt"), Format::Text, file.into()));
        loop {
            if let Ok(Answer::Exported(result)) = world.answers.recv_timeout(PATIENCE) {
                break result;
            }
        }
    };
    let file = world.home.path().join("found.txt");
    // more than are ever shown
    assert_eq!(export(&world, &file), Ok(300));
    let text = fs::read_to_string(&file).unwrap();
    let mut paths: Vec<PathBuf> = text.lines().map(PathBuf::from).collect();
    paths.sort_unstable();
    let mut expected: Vec<PathBuf> = (0..300).map(|i| world.at(&format!("many/{i}.txt"))).collect();
    expected.sort_unstable();
    assert_eq!(paths, expected);
    assert_eq!(export(&world, &world.home.path().join("missing/found.txt")), Err(3));
}

#[test]
fn the_command_line_finds_the_same_and_changes_nothing() {
    let Some(mut world) = World::new() else { return };
    let look = |world: &World| {
        let drives = [(Source::Drive(DRIVE), world.drive.path().to_path_buf())].into_iter();
        once(&world.dir(), &Searched::default(), &rules(&["node_modules"]), &[], drives, |volumes| {
            let hits = find(volumes, &query("config"), usize::MAX, &|| false).unwrap();
            let names = hits.rows(volumes).into_iter().map(|row| row.path);
            names.collect::<Vec<_>>()
        })
    };
    assert_eq!(look(&world), None);
    world.open();
    world.close();
    let both: Vec<PathBuf> = BOTH.iter().map(|path| world.at(path)).collect();
    assert_eq!(look(&world), Some((both.clone(), true)));
    // that has happened while nobody was there
    fs::remove_file(world.at(BOTH[1])).unwrap();
    world.write("web/config.ts");
    // somebody is writing another index
    fs::write(world.dir().join(format!("{}5.tmp", Source::Drive(DRIVE).prefix())), "x").unwrap();
    let files = |world: &World| {
        let files = fs::read_dir(world.dir()).unwrap().map(|file| {
            let file = file.unwrap();
            (file.file_name(), file.metadata().unwrap().modified().unwrap())
        });
        files.collect::<std::collections::BTreeMap<_, _>>()
    };
    let before = files(&world);
    let (found, is_complete) = look(&world).unwrap();
    assert!(is_complete && found.contains(&both[0]) && found.contains(&world.at("web/config.ts")));
    assert_eq!((found.len(), files(&world)), (2, before));
}

#[test]
fn a_game_is_not_disturbed() {
    let Some(mut world) = World::new() else { return };
    world.idle_look = Duration::from_secs(3_600);
    world.open();
    world.ask("config");
    world.wait_for(&BOTH);
    world.is_busy.store(true, Ordering::Relaxed);
    thread::sleep(Duration::from_millis(200));
    while world.answers.try_recv().is_ok() {}
    world.write("web/my-config.ts");
    let heard = world.answers.recv_timeout(Duration::from_millis(500));
    assert!(matches!(heard, Err(RecvTimeoutError::Timeout)));
    // whoever asks gets an answer all the same
    world.ask("vite");
    world.wait_for(&["web/node_modules/vite"]);
    world.ask("config");
    world.is_busy.store(false, Ordering::Relaxed);
    world.wait_for(&[BOTH[0], "web/my-config.ts", BOTH[1]]);
}

#[test]
fn it_is_said_when_the_index_is_behind() {
    let Some(mut world) = World::new() else { return };
    world.idle_look = Duration::from_secs(3_600);
    world.open();
    world.ask("config");
    world.wait_for(&BOTH);
    let (here, elsewhere) = (world.drive.path().to_path_buf(), world.home.path().join("elsewhere"));
    // somebody may be looking into it
    while fs::rename(&here, &elsewhere).is_err() {
        thread::sleep(Duration::from_millis(5));
    }
    world.wait_for_state(|state| state.unread.iter().any(|(letter, _)| *letter == 'T'));
    assert!(!world.state.is_outdated);
    fs::write(elsewhere.join("my-config.ts"), "x").unwrap();
    fs::rename(&elsewhere, &here).unwrap();
    world.wait_for_state(|state| state.unread.is_empty());
    world.ask("my-config");
    world.wait_for(&["my-config.ts"]);
    // all of them are noticed at once
    world.is_busy.store(true, Ordering::Relaxed);
    for i in 0..1_500 {
        world.write(&format!("many/{i}/a.txt"));
    }
    world.is_busy.store(false, Ordering::Relaxed);
    world.wait_for_state(|state| state.is_catching_up);
    world.wait_for_state(|state| !state.is_catching_up);
    world.ask("many a.txt");
    while world.next().is_none_or(|found| found.total != 1_500) {}
}

#[test]
fn a_drive_is_tried_again_after_something_went_wrong() {
    let Some(mut world) = World::new() else { return };
    // something is in the way of the indexes
    fs::write(world.dir(), "x").unwrap();
    world.start();
    world.tell(Order::Settings(true, rules(&[]), vec![]));
    world.tell(Order::InUse(true));
    world.wait_for_state(|state| !state.failed.is_empty());
    fs::remove_file(world.dir()).unwrap();
    world.tell(Order::Retry);
    world.wait_until_ready();
}

#[test]
fn files_are_read_only_where_the_user_works() {
    let Some(mut world) = World::new() else { return };
    let write = |path: &str, text: &str| {
        let path = world.at(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write("orders/a.rs", "one\nneedle");
    write("orders/b.txt", "needle");
    write("orders/none.rs", "nothing");
    write("orders/node_modules/c.rs", "needle");
    write("web/d.rs", "needle");
    let project = world.at("orders");
    world.open();
    world.tell(Order::Projects(vec![project]));
    let read = |world: &mut World, query: Query| {
        world.round += 1;
        world.tell(Order::Ask(Asker::Page, world.round, query, 100));
        loop {
            let found = world.next().filter(|found| found.round == world.round);
            let is_over = |found: &Found| found.reading.as_ref().unwrap().is_over;
            if let Some(found) = found.filter(is_over) {
                let place = |row: &Row| row.path.strip_prefix(world.drive.path()).unwrap().to_path_buf();
                let mut paths: Vec<String> =
                    found.rows.iter().map(|row| place(row).to_string_lossy().replace('\\', "/")).collect();
                paths.sort_unstable();
                break (paths, found);
            }
        }
    };
    let (paths, found) = read(&mut world, query("content:needle"));
    assert_eq!(paths, ["orders/a.rs", "orders/b.txt"]);
    let reading = found.reading.unwrap();
    assert!(reading.is_in_projects && reading.done == reading.all && reading.all >= 3, "{reading:?}");
    let row = found.rows.iter().find(|row| row.name == "a.rs").unwrap();
    assert_eq!(row.line.as_ref().unwrap().number, Some(2));
    assert_eq!(read(&mut world, query("content:needle ext:rs")).0, ["orders/a.rs"]);
    assert_eq!(read(&mut world, query("!content:needle ext:rs")).0, ["orders/none.rs"]);
    let sorted = Query { sort: Some((crate::query::find::Column::Name, false)), ..query("content:needle") };
    assert_eq!(read(&mut world, sorted).0, ["orders/a.rs", "orders/b.txt"]);
    // the user has said where
    let within = |world: &World, dir: &str| Query {
        scope: Scope::Folders(vec![world.at(dir)]),
        ..query("content:needle")
    };
    let web = within(&world, "web");
    let (paths, found) = read(&mut world, web);
    assert_eq!(paths, ["web/d.rs"]);
    assert!(!found.reading.unwrap().is_in_projects);
    let modules = within(&world, "orders/node_modules");
    assert_eq!(read(&mut world, modules).0, ["orders/node_modules/c.rs"]);
    assert_eq!(read(&mut world, query(r"node_modules\ content:needle")).0, ["orders/node_modules/c.rs"]);
    let whole = read(&mut world, query("path:node_modules content:needle"));
    assert_eq!(whole.0, ["orders/node_modules/c.rs"]);
    assert!(!whole.1.reading.unwrap().is_in_projects);
    // one of them is where programs keep their files, but the others are not
    world.write("lib/node_modules/tmp/own.rs");
    fs::write(world.at("lib/node_modules/tmp/own.rs"), "needle").unwrap();
    world.ask("own.rs");
    while world.next().is_none_or(|found| found.total != 1) {}
    world.tell(Order::Projects(vec![world.at("lib/node_modules/tmp"), world.at("orders")]));
    assert_eq!(
        read(&mut world, query("content:needle ext:rs")).0,
        ["lib/node_modules/tmp/own.rs", "orders/a.rs"]
    );
    world.tell(Order::Projects(vec![world.at("orders")]));
    // everything on this drive, or on one that does not exist
    let on = |letter| Query { scope: Scope::Drive(letter), ..query("content:needle ext:rs") };
    let letter = world.drive.path().to_string_lossy().chars().next().unwrap();
    let (paths, found) = read(&mut world, on(letter));
    assert_eq!(paths, ["orders/a.rs", "web/d.rs"]);
    assert!(!found.reading.unwrap().is_in_projects);
    assert!(read(&mut world, on('0')).0.is_empty());
    // the answer stays as it is until somebody asks again
    world.round += 1;
    world.tell(Order::Ask(Asker::Page, world.round, query("content:needle"), 1));
    while world.next().is_none_or(|found| !found.reading.is_some_and(|reading| reading.is_over)) {}
    world.write("orders/new.txt");
    thread::sleep(Duration::from_millis(300));
    world.tell(Order::More(Asker::Page, 5));
    let more = loop {
        if let Some(found) = world.next() {
            break found;
        }
    };
    assert_eq!((more.total, more.rows.len()), (2, 2));
    // nothing is read again to show them in another order
    fs::write(world.at("orders/b.txt"), "nothing").unwrap();
    let sort = Some((crate::query::find::Column::Name, true));
    world.round += 1;
    world.tell(Order::Ask(Asker::Page, world.round, Query { sort, ..query("content:needle") }, 5));
    let sorted = loop {
        if let Some(found) = world.next() {
            break found;
        }
    };
    let names: Vec<&str> = sorted.rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!((names, sorted.round), (vec!["b.txt", "a.rs"], world.round));
    fs::write(world.at("orders/b.txt"), "needle").unwrap();
    // the page was out of sight for a while
    world.tell(Order::InUse(false));
    world.tell(Order::Moved(world.at("orders/b.txt"), Some(world.at("orders/c.txt"))));
    world.tell(Order::Moved(world.at("orders/a.rs"), None));
    let file = world.home.path().join("found.csv");
    let titles = Format::Csv(["Path", "Size", "Modified"], Some(["Line", "Text"]));
    world.tell(Order::Export(query("content:needle"), titles, file.clone()));
    while !matches!(world.answers.recv_timeout(PATIENCE).unwrap(), Answer::Exported(Ok(1))) {}
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains(r"orders\c.txt") && text.ends_with(",1,\"needle\"\r\n"), "{text}");
    // that was not asked
    world.tell(Order::Export(query("content:other"), titles, file));
    while !matches!(world.answers.recv_timeout(PATIENCE).unwrap(), Answer::Exported(Err(_))) {}
    // the user wants to have them read again
    fs::write(world.at("orders/none.rs"), "needle").unwrap();
    world.tell(Order::InUse(true));
    // what is known already is told first
    while world.next().is_none() {}
    world.tell(Order::Visit);
    let again = loop {
        if let Some(found) = world.next().filter(|found| found.reading.as_ref().is_some_and(|it| it.is_over))
        {
            break found;
        }
    };
    assert!(again.rows.iter().any(|row| row.name == "none.rs"));
}

#[test]
fn what_was_read_while_nobody_looked_is_told_afterwards() {
    let Some(mut world) = World::new() else { return };
    (0..3_000).for_each(|i| world.write(&format!("orders/{i}.txt")));
    world.open();
    world.tell(Order::Projects(vec![world.at("orders")]));
    let text = "content:x ext:txt";
    world.ask(text);
    while !world.next().is_some_and(|found| found.reading.is_some_and(|reading| reading.all > 0)) {}
    world.tell(Order::InUse(false));
    let is_over = |found: &Found| found.reading.as_ref().is_some_and(|reading| reading.is_over);
    let file = world.home.path().join("found.txt");
    let mut told: Option<Vec<Found>> = None;
    while !told.as_ref().is_some_and(|told| told.last().is_some_and(is_over)) {
        world.tell(Order::More(Asker::Page, 10));
        // everything that was told before that comes first
        world.tell(Order::Export(query(text), Format::Text, file.clone()));
        let mut now = vec![];
        loop {
            match world.answers.recv_timeout(PATIENCE).unwrap() {
                Answer::Found(_, found) => now.push(found),
                Answer::Exported(_) => break,
                Answer::State(_) => {}
            }
        }
        assert!(told.is_none() || now.len() == 1, "only what was asked for, not {}", now.len());
        told = Some(now);
    }
    let next = |world: &World| loop {
        if let Answer::Found(asker, found) = world.answers.recv_timeout(PATIENCE).unwrap() {
            break (asker, found);
        }
    };
    // the small window counts as well
    for order in [Order::InUse(true), Order::Ask(Asker::Quick, 7, query("config"), 10)] {
        world.tell(order);
        let (asker, found) = next(&world);
        assert_eq!((asker, found.round, found.total), (Asker::Page, world.round, 3_000));
        assert!(is_over(&found));
        world.tell(Order::InUse(false));
    }
}

#[test]
fn files_that_are_not_known_yet_are_waited_for() {
    let Some(mut world) = World::new() else { return };
    for i in 0..3_000 {
        fs::create_dir_all(world.at(&format!("orders/{i}"))).unwrap();
    }
    world.open();
    world.tell(Order::Projects(vec![world.at("orders")]));
    world.ask("orders");
    while world.next().is_none_or(|found| found.total == 0) {}
    for i in 0..3_000 {
        fs::write(world.at(&format!("orders/{i}/a.txt")), "needle").unwrap();
    }
    thread::sleep(Duration::from_millis(100));
    world.round += 1;
    world.tell(Order::Ask(Asker::Page, world.round, query("content:needle"), 10));
    let found = loop {
        let is_over = |found: &Found| found.reading.as_ref().is_some_and(|reading| reading.is_over);
        if let Some(found) = world.next().filter(is_over) {
            break found;
        }
    };
    assert_eq!((found.total, found.reading.unwrap().is_partial), (3_000, false));
}

#[test]
fn nobody_looks_through_a_stick_while_nobody_searches() {
    let Some(mut world) = World::new() else { return };
    let stick = world.home.path().join("stick");
    for i in 0..3_000 {
        fs::create_dir_all(stick.join(format!("{}/{i}", i % 60))).unwrap();
    }
    let outside = vec![Outside { path: stick.clone(), serial: 0 }];
    world.visit = Duration::from_millis(1);
    world.open();
    world.tell(Order::Settings(true, rules(&["node_modules"]), outside));
    world.wait_for_state(|state| state.outside.iter().any(|place| place.bytes.is_some()));
    let index = |world: &World| world.files().into_iter().find(|name| name.starts_with('_'));
    let written = |world: &mut World, patience: u64| {
        let (before, start) = (index(world), Instant::now());
        while index(world) == before && start.elapsed() < Duration::from_millis(patience) {
            thread::sleep(Duration::from_millis(10));
        }
        index(world) != before
    };
    // the first one may just have begun
    written(&mut world, 1_000);
    assert!(!written(&mut world, 1_000));
    world.is_busy.store(true, Ordering::Relaxed);
    world.ask("a");
    assert!(!written(&mut world, 1_000));
    world.is_busy.store(false, Ordering::Relaxed);
    assert!(written(&mut world, 20_000));
    // the drive does not have to wait until that is over
    world.tell(Order::Visit);
    let before = world.files().into_iter().find(|name| name.starts_with('T'));
    world.tell(Order::Build);
    while world.files().into_iter().find(|name| name.starts_with('T') && name.ends_with(".idx")) == before {
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_place_without_a_journal_can_be_searched_even_while_it_is_away() {
    let Some(mut world) = World::new() else { return };
    let (stick, elsewhere) = (world.home.path().join("stick"), world.home.path().join("elsewhere"));
    fs::create_dir_all(stick.join("photos")).unwrap();
    fs::write(stick.join("photos/holiday.jpg"), "x").unwrap();
    let settings = |outside: &[&PathBuf]| {
        let outside = outside.iter().map(|path| Outside { path: path.to_path_buf(), serial: 0 });
        Order::Settings(true, rules(&["node_modules"]), outside.collect())
    };
    let wait_for = |world: &mut World, names: &[&str], is_offline: bool| {
        world.ask("holiday");
        let expected: BTreeSet<_> =
            names.iter().map(|name| (stick.join("photos").join(name), is_offline)).collect();
        while world.next().is_none_or(|found| {
            let rows = found.rows.into_iter().map(|row| (row.path, row.is_offline));
            // which of them is the newest depends on the clock
            rows.collect::<BTreeSet<_>>() != expected
        }) {}
    };
    world.open();
    world.tell(settings(&[&stick]));
    wait_for(&mut world, &["holiday.jpg"], false);
    let move_to = |from: &Path, to: &Path| {
        // somebody may be looking into it
        while fs::rename(from, to).is_err() {
            thread::sleep(Duration::from_millis(5));
        }
    };
    move_to(&stick, &elsewhere);
    world.wait_for_state(|state| state.outside.iter().any(|place| place.is_offline));
    wait_for(&mut world, &["holiday.jpg"], true);
    fs::write(elsewhere.join("photos/holiday2.jpg"), "x").unwrap();
    // the drives go on as before
    world.write("web/config.ts");
    world.ask("config.ts");
    world.wait_for(&["web/config.ts"]);
    move_to(&elsewhere, &stick);
    wait_for(&mut world, &["holiday.jpg", "holiday2.jpg"], false);
    assert!(world.state.failed.is_empty() && !world.state.is_outdated, "{:?}", world.state);
    // the user looks for something that was just put there
    fs::write(stick.join("photos/holiday3.jpg"), "x").unwrap();
    world.tell(Order::Visit);
    wait_for(&mut world, &["holiday.jpg", "holiday2.jpg", "holiday3.jpg"], false);
    assert_eq!(world.files().iter().filter(|name| name.starts_with('_')).count(), 1);
    world.tell(settings(&[]));
    wait_for(&mut world, &[], false);
    assert!(world.files().iter().all(|name| !name.starts_with('_')), "{:?}", world.files());
}
