//! Opening a workspace: which of its windows are there already, what has to be started, and when everything is in
//! its place. Windows are known by their IDs, times are in milliseconds. No Win32 here.

use std::collections::HashSet;
use std::path::PathBuf;

use crate::history::path_key;
use crate::terminal::LaunchError;
use crate::workspace::{Item, Kind, Place, Shape, Window};

/// So long a program may take to show its window. One that shows a picture first is given another chance.
const PATIENCE: i64 = 20_000;
/// So long a new window is put back when its program moves it.
const SETTLING: i64 = 2_000;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Start what this item needs. These are the paths that are not open yet.
    Start(usize, Vec<PathBuf>),
    /// Put this window where this item wants it.
    Put(usize, isize),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Started(usize, Result<(), LaunchError>),
    /// This window of the item, as far as that was possible.
    Placed(usize, isize),
    /// Windows does not let us move it.
    Refused(usize, isize),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    NotStarted(LaunchError),
    NoWindow,
    /// It runs as administrator and we do not.
    NotMoved,
}

#[derive(Clone, Debug, PartialEq)]
enum Step {
    Missing(Vec<PathBuf>),
    /// Windows may be asking the user whether that is all right.
    Starting(Vec<PathBuf>),
    /// Started. Its window has these paths.
    Awaited(Vec<PathBuf>),
    Found(isize),
    /// On its way to its place.
    Moving(isize),
    /// It has been put there. Where that is exactly is known as soon as somebody has looked.
    Settling(isize, Option<Place>),
    /// 0 for something without a window.
    Done(isize),
    Failed(Problem),
}

struct Part {
    item: Item,
    step: Step,
    /// Windows with the rest of its tabs. They stay where they are.
    others: Vec<isize>,
    /// When it was started, unless it was open already.
    started: Option<i64>,
    /// When its window was found.
    found: i64,
    /// When it was last sent to its place.
    sent: i64,
    /// Its window could not be moved yet, like one that only shows a picture.
    is_unplaced: bool,
    /// Where its window was after it had been put somewhere else.
    refused: Option<Place>,
    /// It has been done before. Whatever happens now, there is nothing to complain about.
    was_done: bool,
}

/// The windows that stand for these items, in the same order. The tabs of a terminal can be in several.
pub fn windows_of(items: &[Item], open: &[Window]) -> Vec<Vec<isize>> {
    let run = Run::new(items.to_vec(), open, &HashSet::new(), true);
    run.parts
        .iter()
        .map(|part| part.window().into_iter().chain(part.others.iter().copied()).collect())
        .collect()
}

/// The opening of one workspace.
pub struct Run {
    /// In the order of the workspace.
    parts: Vec<Part>,
    /// Windows that belong to one of them, even if it does not move them.
    taken: HashSet<isize>,
    /// The terminals open all folders in one window.
    has_tabs: bool,
}

fn keys(paths: &[PathBuf]) -> HashSet<String> {
    paths.iter().map(|path| path_key(path)).collect()
}

/// From middle to middle. What cannot be moved is farther away than anything else.
fn distance(from: Option<&Place>, to: Option<&Place>) -> i64 {
    let (Some(from), Some(to)) = (from, to) else { return i64::MAX };
    let along = |i: usize| {
        let middle = |place: &Place| i64::from(place.area[i]) * 2 + i64::from(place.area[i + 2]);
        (middle(from) - middle(to)).pow(2)
    };
    along(0) + along(1)
}

impl Part {
    fn window(&self) -> Option<isize> {
        match self.step {
            Step::Found(id) | Step::Moving(id) | Step::Settling(id, _) | Step::Done(id) => {
                Some(id).filter(|id| *id != 0)
            }
            _ => None,
        }
    }

    /// It was started a moment ago, so another window may take the place of this one.
    fn is_young(&self, now: i64) -> bool {
        self.started.is_some_and(|started| now - started < PATIENCE)
    }

    /// Only runs in the background.
    fn is_hidden(&self) -> bool {
        self.item.kind == Kind::Program && self.item.place.is_none()
    }

    /// The window it had has been closed.
    fn is_closed(&mut self, now: i64) {
        self.was_done |= matches!(self.step, Step::Done(_));
        self.step = if self.is_young(now) { Step::Awaited(self.item.paths.clone()) } else { Step::Done(0) };
    }

    fn done(&mut self) {
        self.step = Step::Done(self.window().unwrap_or(0));
    }

    fn send(&mut self, id: isize, now: i64) -> bool {
        (self.step, self.sent) = (Step::Moving(id), now);
        true
    }

    /// Follows the window it has. Returns whether it has to be put into its place.
    fn follow(&mut self, id: isize, place: Option<Place>, now: i64) -> bool {
        let is_settled = now - self.found > SETTLING;
        if self.is_unplaced && place.is_some() && self.is_young(now) {
            (self.step, self.found, self.is_unplaced, self.was_done) = (Step::Found(id), now, false, true);
        }
        match &self.step {
            // it does not matter where it is, or nobody can move it
            _ if self.item.place.is_none() => self.done(),
            _ if place.is_none() => {
                self.is_unplaced = true;
                self.done();
            }
            Step::Found(_) if place != self.item.place => return self.send(id, now),
            Step::Found(_) if self.started.is_none() => self.done(),
            // perhaps it was not ready yet; twice the same means that it does not want to be anywhere else
            Step::Settling(_, None) if place != self.item.place && place != self.refused => {
                self.refused = place;
                return self.send(id, now);
            }
            Step::Found(_) | Step::Settling(_, None) => self.step = Step::Settling(id, place),
            Step::Settling(..) if is_settled => self.done(),
            Step::Settling(_, before) if *before != place => return self.send(id, now),
            // its program does not respond
            Step::Moving(_) if now - self.sent > PATIENCE => self.done(),
            _ => {}
        }
        false
    }
}

impl Run {
    /// `open` are the windows there are now, `running` all programs by `history::path_key`.
    pub fn new(items: Vec<Item>, open: &[Window], running: &HashSet<String>, has_tabs: bool) -> Self {
        let part = |item: Item| {
            let step = Step::Missing(item.paths.clone());
            Part {
                item,
                step,
                others: vec![],
                started: None,
                found: 0,
                sent: 0,
                is_unplaced: false,
                refused: None,
                was_done: false,
            }
        };
        let mut run = Self { parts: items.into_iter().map(part).collect(), taken: HashSet::new(), has_tabs };
        run.pair(open, |item, other| item.key() == other.key());
        // a terminal in which more has been opened since then
        run.pair(open, |item, other| {
            item.kind == Kind::Terminal
                && other.kind == Kind::Terminal
                && keys(&item.paths).is_subset(&keys(&other.paths))
        });
        for i in 0..run.parts.len() {
            run.use_parts_of(i, open);
            let part = &mut run.parts[i];
            if part.is_hidden()
                && matches!(part.step, Step::Missing(_))
                && running.contains(&path_key(&part.item.paths[0]))
            {
                part.step = Step::Done(0);
            }
        }
        run
    }

    /// Leaves out what is not open.
    pub fn without_starting(mut self) -> Self {
        for part in &mut self.parts {
            if matches!(part.step, Step::Missing(_)) {
                part.step = Step::Done(0);
            }
        }
        self
    }

    /// Gives every item that lacks one the nearest window that fits.
    fn pair(&mut self, open: &[Window], fits: impl Fn(&Item, &Item) -> bool) {
        let mut pairs = vec![];
        for (i, part) in
            self.parts.iter().enumerate().filter(|(_, part)| matches!(part.step, Step::Missing(_)))
        {
            for window in open.iter().filter(|window| fits(&part.item, &window.item)) {
                pairs.push((distance(part.item.place.as_ref(), window.item.place.as_ref()), i, window.id));
            }
        }
        // the uppermost one if it does not matter
        pairs.sort_by_key(|(distance, i, _)| (*distance, *i));
        for (_, i, id) in pairs {
            if matches!(self.parts[i].step, Step::Missing(_)) && self.taken.insert(id) {
                self.parts[i].step = Step::Found(id);
            }
        }
    }

    /// The tabs of a terminal may be spread over several windows by now. Only what is in none of them is missing.
    fn use_parts_of(&mut self, i: usize, open: &[Window]) {
        let part = &mut self.parts[i];
        let Step::Missing(missing) = &mut part.step else { return };
        if part.item.kind != Kind::Terminal {
            return;
        }
        let wanted = keys(missing);
        let is_piece = |window: &&Window| {
            window.item.kind == Kind::Terminal
                && !self.taken.contains(&window.id)
                && keys(&window.item.paths).is_subset(&wanted)
        };
        let mut pieces: Vec<&Window> = open.iter().filter(is_piece).collect();
        pieces.sort_by_key(|window| std::cmp::Reverse(window.item.paths.len()));
        let mut used = vec![];
        for piece in pieces {
            let there = keys(&piece.item.paths);
            let before = missing.len();
            missing.retain(|path| !there.contains(&path_key(path)));
            if missing.len() < before {
                self.taken.insert(piece.id);
                used.push(piece.id);
            }
        }
        if missing.is_empty() && !used.is_empty() {
            part.step = Step::Found(used.remove(0));
            part.others = used;
        }
    }

    pub fn on(&mut self, event: Event, now: i64) {
        match event {
            Event::Started(i, result) => {
                let part = &mut self.parts[i];
                let Step::Starting(paths) = &part.step else { return };
                part.started = Some(now);
                part.step = match result {
                    Err(error) => Step::Failed(Problem::NotStarted(error)),
                    Ok(()) if part.is_hidden() => Step::Done(0),
                    Ok(()) => Step::Awaited(paths.clone()),
                }
            }
            // unless it is about a window that has been closed or taken by the user since then
            Event::Placed(i, id) | Event::Refused(i, id) if self.parts[i].step == Step::Moving(id) => {
                let part = &mut self.parts[i];
                part.step = match event {
                    Event::Refused(..) => Step::Failed(Problem::NotMoved),
                    _ if part.started.is_some() => Step::Settling(id, None),
                    _ => Step::Done(id),
                }
            }
            Event::Placed(..) | Event::Refused(..) => {}
        }
    }

    /// Looks at the windows there are now. The user has `held` in their hands: that one is theirs from now on, and
    /// the others stay where they are until it is let go of.
    pub fn step(&mut self, open: &[Window], held: Option<isize>, now: i64) -> Vec<Action> {
        let mut actions = vec![];
        for (i, part) in self.parts.iter_mut().enumerate() {
            let Some(id) = part.window() else { continue };
            let Some(window) = open.iter().find(|window| window.id == id) else {
                part.is_closed(now);
                continue;
            };
            if held == Some(id) {
                part.done();
            } else if held.is_none() && part.follow(id, window.item.place, now) {
                actions.push(Action::Put(i, id));
            }
        }
        for i in 0..self.parts.len() {
            let part = &self.parts[i];
            let Step::Awaited(paths) = &part.step else { continue };
            let has_tabs = self.has_tabs || part.item.kind != Kind::Terminal;
            let wanted = keys(if has_tabs { paths } else { &paths[..1] });
            let fits = |window: &&Window| {
                window.item.kind == part.item.kind
                    && !self.taken.contains(&window.id)
                    && wanted.is_subset(&keys(&window.item.paths))
            };
            let place = part.item.place.as_ref();
            let nearest =
                open.iter().filter(fits).min_by_key(|window| distance(place, window.item.place.as_ref()));
            let part = &mut self.parts[i];
            if let Some(window) = nearest {
                self.taken.insert(window.id);
                part.step = Step::Found(window.id);
                part.found = now;
                if held.is_none() && part.follow(window.id, window.item.place, now) {
                    actions.push(Action::Put(i, window.id));
                }
            } else if !part.is_young(now) {
                part.step = if part.was_done { Step::Done(0) } else { Step::Failed(Problem::NoWindow) };
            }
        }
        // one after the other, so that the uppermost one is likely to come last
        if let Some((i, part)) =
            self.parts.iter_mut().enumerate().rfind(|(_, part)| matches!(part.step, Step::Missing(_)))
            && let Step::Missing(paths) = &part.step
        {
            actions.push(Action::Start(i, paths.clone()));
            part.step = Step::Starting(paths.clone());
        }
        actions
    }

    /// How many items there is nothing left to do for, and how many there are.
    pub fn progress(&self) -> (usize, usize) {
        let is_done = |part: &&Part| part.was_done || matches!(part.step, Step::Done(_) | Step::Failed(_));
        (self.parts.iter().filter(is_done).count(), self.parts.len())
    }

    /// There is nothing to do before another window appears.
    pub fn is_quiet(&self) -> bool {
        let is_waiting =
            |part: &Part| matches!(part.step, Step::Awaited(_) | Step::Done(_) | Step::Failed(_));
        self.parts.iter().all(is_waiting)
    }

    /// No window can be replaced by another one any more.
    pub fn is_over(&self, now: i64) -> bool {
        let (done, all) = self.progress();
        done == all
            && !self.parts.iter().any(|part| part.is_young(now) && !matches!(part.step, Step::Failed(_)))
    }

    /// With the names of the items. The user knows about those they have cancelled.
    pub fn problems(&self) -> Vec<(String, Problem)> {
        let problem = |part: &Part| match &part.step {
            Step::Failed(Problem::NotStarted(LaunchError::Cancelled)) => None,
            Step::Failed(problem) => Some((part.item.name.clone(), problem.clone())),
            _ => None,
        };
        self.parts.iter().filter_map(problem).collect()
    }

    /// The windows that can be seen, the uppermost first.
    pub fn visible(&self, open: &[Window]) -> Vec<isize> {
        let is_visible = |id: &isize| {
            let place = open.iter().find(|window| window.id == *id).and_then(|window| window.item.place);
            place.is_some_and(|place| place.shape != Shape::Minimized)
        };
        self.parts.iter().filter_map(Part::window).filter(is_visible).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(x: i32, y: i32) -> Place {
        Place { shape: Shape::Normal, area: [x, y, 100, 100], screen: [0, 0, 1000, 1000] }
    }

    fn item(kind: Kind, paths: &[&str], x: i32) -> Item {
        Item { place: Some(place(x, 0)), ..Item::new(kind, paths.iter().map(PathBuf::from).collect()) }
    }

    fn terminal(paths: &[&str], x: i32) -> Item {
        item(Kind::Terminal, paths, x)
    }

    fn app(x: i32) -> Item {
        item(Kind::Program, &[r"D:\app.exe"], x)
    }

    fn window(id: isize, item: Item) -> Window {
        Window { id, item }
    }

    fn opening(items: &[Item], open: &[Window]) -> Run {
        Run::new(items.to_vec(), open, &HashSet::new(), true)
    }

    fn paths(list: &[&str]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn what_is_open_already_is_moved_and_not_started() {
        let items = [terminal(&[r"E:\a"], 0), terminal(&[r"E:\b"], 200), app(400)];
        let open = [
            window(1, app(400)),
            window(2, terminal(&[r"e:\A\"], 700)),
            window(3, terminal(&[r"E:\b"], 200)),
        ];
        let mut opening = opening(&items, &open);
        assert_eq!(opening.step(&open, None, 0), [Action::Put(0, 2)]);
        assert_eq!(opening.progress(), (2, 3));
        opening.on(Event::Placed(0, 2), 5);
        assert_eq!((opening.progress(), opening.is_over(5)), ((3, 3), true));
        assert_eq!(opening.visible(&open), [2, 3, 1]);
        assert!(opening.problems().is_empty());
    }

    #[test]
    fn of_several_that_fit_the_nearest_one_is_used() {
        let items = [terminal(&[r"E:\a"], 0), terminal(&[r"E:\a"], 500)];
        let mut elsewhere = terminal(&[r"E:\a"], 0);
        elsewhere.place = None;
        let open = [
            window(9, elsewhere),
            window(1, terminal(&[r"E:\a"], 480)),
            window(2, terminal(&[r"E:\a"], 30)),
            window(3, terminal(&[r"E:\a"], 900)),
        ];
        let mut first = opening(&items, &open);
        assert_eq!(first.step(&open, None, 0), [Action::Put(0, 2), Action::Put(1, 1)]);
        assert_eq!(windows_of(&items, &open), [[2], [1]]);
        // the one on another desktop is better than a second one
        let mut second = opening(&items[..1], &open[..1]);
        assert_eq!((second.step(&open[..1], None, 0), second.progress()), (vec![], (1, 1)));
    }

    #[test]
    fn missing_ones_are_started_from_the_bottom_up_and_put_into_their_places() {
        let items = [terminal(&[r"E:\a"], 0), app(200)];
        let mut opening = opening(&items, &[]);
        assert_eq!(opening.step(&[], None, 0), [Action::Start(1, paths(&[r"D:\app.exe"]))]);
        assert_eq!(opening.step(&[], None, 100), [Action::Start(0, paths(&[r"E:\a"]))]);
        for i in [0, 1] {
            opening.on(Event::Started(i, Ok(())), 150);
        }
        assert_eq!(opening.step(&[], None, 200), []);
        let mut open = vec![window(5, app(900))];
        assert_eq!(opening.step(&open, None, 300), [Action::Put(1, 5)]);
        assert_eq!(opening.step(&open, None, 400), []);
        opening.on(Event::Placed(1, 5), 450);
        // it does not get any smaller, and that is that
        let mut there = app(200);
        there.place.as_mut().unwrap().area[2] = 130;
        open[0] = window(5, there);
        assert_eq!(opening.step(&open, None, 470), [Action::Put(1, 5)]);
        opening.on(Event::Placed(1, 5), 480);
        assert_eq!(opening.step(&open, None, 500), []);
        // but its program moves it once more
        open[0] = window(5, app(900));
        assert_eq!(opening.step(&open, None, 600), [Action::Put(1, 5)]);
        opening.on(Event::Placed(1, 5), 650);
        open[0] = window(5, app(200));
        assert_eq!((opening.step(&open, None, 700), opening.progress()), (vec![], (0, 2)));
        assert_eq!((opening.step(&open, None, 2_400), opening.progress()), (vec![], (1, 2)));
        // later it is up to the user
        open[0] = window(5, app(700));
        assert_eq!(opening.step(&open, None, 2_500), []);
    }

    #[test]
    fn a_picture_shown_first_is_not_the_window() {
        for lasts in [1_500, 6_000] {
            let mut opening = opening(&[app(0)], &[]);
            opening.step(&[], None, 0);
            opening.on(Event::Started(0, Ok(())), 0);
            let picture = [window(5, app(300))];
            assert_eq!(opening.step(&picture, None, 100), [Action::Put(0, 5)]);
            opening.on(Event::Placed(0, 5), 110);
            let picture = [window(5, app(0))];
            for time in [120, lasts - 100, lasts - 50] {
                assert_eq!(opening.step(&picture, None, time), []);
            }
            assert_eq!(opening.step(&[], None, lasts), []);
            assert!(!opening.is_over(lasts));
            assert_eq!(opening.step(&[window(6, app(300))], None, lasts + 100), [Action::Put(0, 6)]);
            opening.on(Event::Placed(0, 6), lasts + 110);
            assert!(opening.problems().is_empty());
        }
    }

    #[test]
    fn what_cannot_be_moved_yet_is_moved_later() {
        let mut unplaced = app(0);
        unplaced.place = None;
        let started = || {
            let mut opening = opening(&[app(0)], &[]);
            opening.step(&[], None, 0);
            opening.on(Event::Started(0, Ok(())), 0);
            assert_eq!(opening.step(&[window(5, unplaced.clone())], None, 100), []);
            assert_eq!((opening.progress(), opening.is_quiet()), ((1, 1), true));
            opening
        };
        // a picture, and then the window
        let mut first = started();
        first.step(&[], None, 5_000);
        assert_eq!(first.step(&[window(6, app(300))], None, 5_100), [Action::Put(0, 6)]);
        // that was no picture
        let mut second = started();
        assert_eq!(second.step(&[window(5, app(300))], None, 8_100), [Action::Put(0, 5)]);
        assert_eq!(second.progress(), (1, 1));
        // too late, or it was there from the beginning
        assert_eq!(started().step(&[window(5, app(300))], None, 20_100), []);
        let mut third = opening(&[app(0)], &[window(5, unplaced.clone())]);
        third.step(&[window(5, unplaced.clone())], None, 0);
        assert_eq!(third.step(&[window(5, app(300))], None, 100), []);
    }

    #[test]
    fn nobody_waits_forever_for_a_program_that_does_not_respond() {
        let open = [window(5, app(300))];
        let mut opening = opening(&[app(0)], &open);
        assert_eq!(opening.step(&open, None, 0), [Action::Put(0, 5)]);
        opening.step(&open, None, 20_000);
        assert!(!opening.is_quiet());
        opening.step(&open, None, 20_100);
        assert!(opening.is_quiet() && opening.is_over(20_100));
        // it says so when nobody asks any more
        opening.on(Event::Refused(0, 5), 30_000);
        assert!(opening.problems().is_empty());
    }

    #[test]
    fn one_that_never_shows_a_window_is_told_about() {
        let mut opening = opening(&[app(0), terminal(&[r"E:\gone"], 0), terminal(&[r"E:\b"], 0)], &[]);
        for time in [0, 1, 2] {
            opening.step(&[], None, time);
        }
        assert!(!opening.is_quiet());
        opening.on(Event::Started(0, Ok(())), 10);
        let gone = LaunchError::DirMissing(r"E:\gone".into());
        opening.on(Event::Started(1, Err(gone.clone())), 10);
        opening.on(Event::Started(2, Err(LaunchError::Cancelled)), 10);
        opening.step(&[], None, 19_000);
        assert_eq!((opening.progress(), opening.is_quiet()), ((2, 3), true));
        opening.step(&[], None, 20_100);
        assert!(opening.is_over(20_100));
        let expected = [("app", Problem::NoWindow), ("gone", Problem::NotStarted(gone))];
        assert_eq!(opening.problems(), expected.map(|(name, problem)| (name.to_string(), problem)));
        let mut admin = Run::new(vec![app(0)], &[window(5, app(300))], &HashSet::new(), true);
        admin.step(&[window(5, app(300))], None, 0);
        admin.on(Event::Refused(0, 5), 10);
        assert_eq!(admin.problems(), [("app".to_string(), Problem::NotMoved)]);
        assert!(admin.is_over(10));
        // closed again by the user after it was in its place
        let mut second = Run::new(vec![app(0)], &[], &HashSet::new(), true);
        second.step(&[], None, 0);
        second.on(Event::Started(0, Ok(())), 0);
        second.step(&[window(5, app(0))], None, 100);
        second.step(&[window(5, app(0))], None, 3_000);
        assert_eq!(second.progress(), (1, 1));
        second.step(&[], None, 4_000);
        assert_eq!(second.progress(), (1, 1));
        second.step(&[], None, 20_001);
        assert!(second.is_over(20_001) && second.problems().is_empty());
    }

    #[test]
    fn tabs_are_looked_for_in_all_windows() {
        let items = [terminal(&[r"E:\a", r"E:\b"], 0)];
        // more has been opened in it
        let more = [window(1, terminal(&[r"E:\b", r"E:\c", r"E:\a"], 300))];
        assert_eq!(opening(&items, &more).step(&more, None, 0), [Action::Put(0, 1)]);
        // one of them has been closed: only that one is opened, and its window is the one that is moved
        let less = [window(1, terminal(&[r"E:\a"], 300))];
        let mut first = opening(&items, &less);
        assert_eq!(first.step(&less, None, 0), [Action::Start(0, paths(&[r"E:\b"]))]);
        first.on(Event::Started(0, Ok(())), 0);
        let both = [window(2, terminal(&[r"E:\b"], 600)), window(1, terminal(&[r"E:\a"], 300))];
        assert_eq!(first.step(&both, None, 100), [Action::Put(0, 2)]);
        // and the next time there is nothing to start
        let mut second = opening(&items, &both);
        assert!(matches!(second.step(&both, None, 0)[..], [Action::Put(0, _)]));
        // another item needs that window for itself
        let items = [terminal(&[r"E:\a", r"E:\b"], 0), terminal(&[r"E:\a"], 300)];
        let mut third = opening(&items, &less);
        assert_eq!(third.step(&less, None, 0), [Action::Start(0, paths(&[r"E:\a", r"E:\b"]))]);
    }

    #[test]
    fn a_window_with_tabs_is_found_once_all_of_them_are_there() {
        let items = [terminal(&[r"E:\a", r"E:\b"], 0)];
        for (has_tabs, expected) in [(true, vec![]), (false, vec![Action::Put(0, 1)])] {
            let mut opening = Run::new(items.to_vec(), &[], &HashSet::new(), has_tabs);
            opening.step(&[], None, 0);
            opening.on(Event::Started(0, Ok(())), 0);
            assert_eq!(opening.step(&[window(1, terminal(&[r"E:\a"], 300))], None, 100), expected);
        }
    }

    #[test]
    fn nothing_is_moved_while_the_user_moves_something() {
        let items = [terminal(&[r"E:\a"], 0), terminal(&[r"E:\b"], 200)];
        let open = [window(1, terminal(&[r"E:\a"], 700)), window(2, terminal(&[r"E:\b"], 700))];
        let mut opening = opening(&items, &open);
        assert_eq!(opening.step(&open, Some(1), 0), []);
        assert_eq!(opening.step(&open, Some(1), 100), []);
        assert_eq!(opening.step(&open, None, 200), [Action::Put(1, 2)]);
    }

    #[test]
    fn programs_without_a_window_only_have_to_run() {
        let hidden = Item { place: None, ..app(0) };
        let running = HashSet::from([r"d:\app.exe".to_string()]);
        let mut there = Run::new(vec![hidden.clone()], &[], &running, true);
        assert_eq!((there.step(&[], None, 0), there.progress()), (vec![], (1, 1)));
        let mut missing = opening(&[hidden], &[]);
        assert_eq!(missing.step(&[], None, 0).len(), 1);
        missing.on(Event::Started(0, Ok(())), 0);
        assert_eq!(missing.progress(), (1, 1));
        let mut nothing = opening(&[app(0), terminal(&[r"E:\a"], 0)], &[]).without_starting();
        assert_eq!(
            (nothing.step(&[], None, 0), nothing.progress(), nothing.is_over(0)),
            (vec![], (2, 2), true)
        );
        // one that is supposed to have a window gets one
        let mut background = Run::new(vec![app(0)], &[], &running, true);
        assert_eq!(background.step(&[], None, 0).len(), 1);
    }
}
