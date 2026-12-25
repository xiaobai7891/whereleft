//! The panel at the edge of the screen: where it is, when it comes out and when it goes away. No Win32 here.

use serde::{Deserialize, Serialize};

/// Left, top, width and height in physical pixels.
pub type Area = [i32; 4];

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Edge {
    #[default]
    Top,
    Left,
    Right,
}

const EDGES: [Edge; 3] = [Edge::Top, Edge::Left, Edge::Right];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub all: Area,
    /// Without the taskbar.
    pub work: Area,
    /// 1.5 at 150 %.
    pub scale: f32,
}

/// At 100 %.
pub const MIN_SIZE: (f32, f32) = (320.0, 200.0);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Docked {
    pub edge: Edge,
    pub place: Area,
    /// Of the screen it is on.
    pub scale: f32,
    /// Where the pointer has to stay for it to come out, one pixel wide.
    pub trigger: Area,
}

fn contains([x, y, w, h]: Area, (px, py): (i32, i32)) -> bool {
    px >= x && px < x + w && py >= y && py < y + h
}

/// How many pixels two areas have in common.
fn overlap(a: Area, b: Area) -> i64 {
    let along = |i: usize| ((a[i] + a[i + 2]).min(b[i] + b[i + 2]) - a[i].max(b[i])).max(0) as i64;
    along(0) * along(1)
}

/// The pointer stops there: no other screen goes on behind the edge.
fn is_free(edge: Edge, place: Area, screen: &Screen, screens: &[Screen]) -> bool {
    let [x, y, w, _] = screen.all;
    let behind = match edge {
        Edge::Top => [place[0], y - 1, place[2], 1],
        Edge::Left => [x - 1, place[1], 1, place[3]],
        Edge::Right => [x + w, place[1], 1, place[3]],
    };
    screens.iter().all(|other| overlap(other.all, behind) == 0)
}

/// The place at this edge that is closest to the wanted one.
fn at_edge(edge: Edge, [x, y, w, h]: Area, screen: &Screen) -> Docked {
    let [left, top, width, height] = screen.work;
    let at_least = |v: f32| (v * screen.scale).round() as i32;
    let (w, h) = (w.max(at_least(MIN_SIZE.0)).min(width), h.max(at_least(MIN_SIZE.1)).min(height));
    let x = match edge {
        Edge::Top => x.clamp(left, left + width - w),
        Edge::Left => left,
        Edge::Right => left + width - w,
    };
    let y = if edge == Edge::Top { top } else { y.clamp(top, top + height - h) };
    let [screen_x, screen_y, screen_w, _] = screen.all;
    // only the middle: the corners are full of buttons of other programs
    let trigger = match edge {
        Edge::Top => [x + w / 4, screen_y, w / 2, 1],
        Edge::Left => [screen_x, y + h / 4, 1, h / 2],
        Edge::Right => [screen_x + screen_w - 1, y + h / 4, 1, h / 2],
    };
    Docked { edge, place: [x, y, w, h], scale: screen.scale, trigger }
}

/// The screen most of it is on, or the first one.
fn screen_of(place: Area, screens: &[Screen]) -> Option<&Screen> {
    let best = screens.iter().rev().max_by_key(|screen| overlap(screen.all, place))?;
    if overlap(best.all, place) > 0 { Some(best) } else { screens.first() }
}

/// It looks as large on this screen as it did where its size was measured.
fn resized([x, y, w, h]: Area, scale: f32, screen: &Screen) -> Area {
    let factor = if scale > 0.0 { screen.scale / scale } else { 1.0 };
    let size = |v: i32| (v as f32 * factor).round() as i32;
    [x, y, size(w), size(h)]
}

/// Where the panel is, given where it was the last time and the scale of the screen it was on. The first screen
/// is the main one.
pub fn dock(edge: Edge, wanted: Area, scale: f32, screens: &[Screen]) -> Option<Docked> {
    let screen = screen_of(wanted, screens)?;
    let wanted = resized(wanted, scale, screen);
    let docked = |edge| at_edge(edge, wanted, screen);
    let is_free = |docked: &Docked| is_free(docked.edge, docked.place, screen, screens);
    // screens may have been added since
    let choices = [edge].into_iter().chain(EDGES).map(docked);
    Some(choices.into_iter().find(is_free).unwrap_or_else(|| docked(edge)))
}

/// It was let go of here: it goes to the nearest edge.
pub fn let_go(place: Area, scale: f32, screens: &[Screen]) -> Option<Docked> {
    let screen = screen_of(place, screens)?;
    let place = resized(place, scale, screen);
    let way = |docked: &Docked| (docked.place[0] - place[0]).abs() + (docked.place[1] - place[1]).abs();
    let choices = EDGES.map(|edge| at_edge(edge, place, screen));
    let free = choices.into_iter().filter(|docked| is_free(docked.edge, docked.place, screen, screens));
    free.min_by_key(way).or(Some(choices[0]))
}

/// What can be seen at one moment.
#[derive(Clone, Copy, Debug)]
pub struct Moment {
    pub pointer: (i32, i32),
    /// The left button.
    pub is_down: bool,
    /// It has been down since the last moment.
    pub was_clicked: bool,
    /// Something is going on in the panel that must not be interrupted: a menu, a question, dragging.
    pub is_busy: bool,
    pub now_ms: i64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Stay,
    ComeOut,
    GoAway,
    /// Something is being dragged along the edge. Whether it is files only a drop target can tell.
    Expect,
    /// It is over.
    Relax,
}

/// How long the pointer has to be outside before the panel goes away.
const LEAVES_MS: i64 = 300;
const SEEN_MS: i64 = 1_500;

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    Away {
        /// The pointer has been at the edge since then.
        since: Option<i64>,
        /// Whoever has just clicked there wants something else, until the pointer has left the edge.
        refused: bool,
        expecting: bool,
    },
    Out {
        /// The pointer has been outside since then.
        left: Option<i64>,
        /// It has done what it was wanted for.
        until: Option<i64>,
        /// Files have brought it out and are still being held.
        with_files: bool,
        /// The pointer was there already and has not moved: it is not there for the panel.
        ignored: Option<(i32, i32)>,
    },
}

const AWAY: State = State::Away { since: None, refused: false, expecting: false };

pub struct Watch(State);

impl Default for Watch {
    fn default() -> Self {
        Self(AWAY)
    }
}

impl Watch {
    pub fn is_out(&self) -> bool {
        matches!(self.0, State::Out { .. })
    }

    /// Files are being held at the edge, or `false`: it came out for another reason.
    pub fn came_out(&mut self, with_files: bool) {
        self.0 = State::Out { left: None, until: None, with_files, ignored: None };
    }

    /// To show the user where it is. It stays for a while even if the pointer is somewhere else.
    pub fn came_out_to_be_seen(&mut self, now_ms: i64, pointer: (i32, i32)) {
        let left = Some(now_ms + SEEN_MS);
        self.0 = State::Out { left, until: None, with_files: false, ignored: Some(pointer) };
    }

    pub fn went_away(&mut self) {
        // the pointer may still be at the edge
        self.0 = State::Away { since: None, refused: true, expecting: false };
    }

    /// It is no longer needed after this time.
    pub fn leave_at(&mut self, ms: i64) {
        if let State::Out { until, .. } = &mut self.0 {
            *until = Some(ms);
        }
    }

    /// There is something to read on it after all.
    pub fn stay(&mut self) {
        if let State::Out { until, .. } = &mut self.0 {
            *until = None;
        }
    }

    /// To be called ten times a second. The caller does what it says and then reports that it was done.
    pub fn step(&mut self, docked: &Docked, delay_ms: i64, moment: &Moment) -> Step {
        match &mut self.0 {
            State::Away { since, refused, expecting } => {
                if !contains(docked.trigger, moment.pointer) {
                    let was_expecting = *expecting;
                    (*since, *refused, *expecting) = (None, false, was_expecting && moment.is_down);
                    return if was_expecting && !moment.is_down { Step::Relax } else { Step::Stay };
                }
                if moment.is_down {
                    *refused = true;
                    return if std::mem::replace(expecting, true) { Step::Stay } else { Step::Expect };
                }
                *refused |= moment.was_clicked;
                if std::mem::take(expecting) {
                    return Step::Relax;
                }
                let since = *since.get_or_insert(moment.now_ms);
                if !*refused && moment.now_ms - since >= delay_ms { Step::ComeOut } else { Step::Stay }
            }
            State::Out { left, until, with_files, ignored } => {
                *with_files &= moment.is_down;
                *ignored = ignored.filter(|at| *at == moment.pointer);
                let is_inside = ignored.is_none() && contains(up_to_the_edge(docked), moment.pointer);
                if is_inside || moment.is_busy || *with_files {
                    *left = None;
                }
                if moment.is_busy {
                    return Step::Stay;
                }
                if until.is_some_and(|until| moment.now_ms >= until) {
                    return Step::GoAway;
                }
                if is_inside || *with_files {
                    return Step::Stay;
                }
                let left = *left.get_or_insert(moment.now_ms);
                if moment.now_ms - left >= LEAVES_MS { Step::GoAway } else { Step::Stay }
            }
        }
    }
}

/// With what is between the panel and the edge, such as a taskbar.
fn up_to_the_edge(docked: &Docked) -> Area {
    let [x, y, w, h] = docked.place;
    match docked.edge {
        Edge::Top => [x, docked.trigger[1], w, y + h - docked.trigger[1]],
        Edge::Left => [docked.trigger[0], y, x + w - docked.trigger[0], h],
        Edge::Right => [x, y, docked.trigger[0] + 1 - x, h],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Screen = Screen { all: [0, 0, 1920, 1080], work: [0, 0, 1920, 1040], scale: 1.0 };
    /// To the right of it, a bit lower.
    const SECOND: Screen = Screen { all: [1920, 200, 1280, 1024], work: [1920, 200, 1280, 984], scale: 1.0 };

    fn place(edge: Edge, wanted: Area, screens: &[Screen]) -> (Edge, Area) {
        let docked = dock(edge, wanted, 1.0, screens).unwrap();
        (docked.edge, docked.place)
    }

    #[test]
    fn it_keeps_its_place_along_the_edge() {
        assert_eq!(place(Edge::Top, [1148, 0, 753, 354], &[MAIN]), (Edge::Top, [1148, 0, 753, 354]));
        assert_eq!(place(Edge::Top, [1500, 90, 753, 354], &[MAIN]), (Edge::Top, [1167, 0, 753, 354]));
        assert_eq!(place(Edge::Left, [300, 900, 400, 300], &[MAIN]), (Edge::Left, [0, 740, 400, 300]));
        assert_eq!(place(Edge::Right, [300, -50, 400, 300], &[MAIN]), (Edge::Right, [1520, 0, 400, 300]));
        // larger than the screen
        assert_eq!(place(Edge::Top, [0, 0, 3000, 2000], &[MAIN]), (Edge::Top, [0, 0, 1920, 1040]));
        assert_eq!(dock(Edge::Top, [0, 0, 1, 1], 1.0, &[]), None);
    }

    #[test]
    fn it_looks_as_large_on_every_screen() {
        let large = Screen { scale: 1.5, ..MAIN };
        let place = |place, scale, screen| dock(Edge::Right, place, scale, &[screen]).unwrap().place;
        assert_eq!(place([1520, 90, 400, 300], 1.0, large), [1320, 90, 600, 450]);
        assert_eq!(place([1320, 90, 600, 450], 1.5, MAIN), [1520, 90, 400, 300]);
        assert_eq!(place([1320, 90, 600, 450], 1.5, large), [1320, 90, 600, 450]);
        let docked = let_go([1300, 90, 400, 300], 1.0, &[large]).unwrap();
        assert_eq!((docked.edge, docked.place, docked.scale), (Edge::Right, [1320, 90, 600, 450], 1.5));
        // someone has edited the file
        assert_eq!(place([0, 0, 0, -9], 0.0, MAIN), [1600, 0, 320, 200]);
        assert_eq!(place([0, 0, 900, 900], f32::MIN_POSITIVE, MAIN), [0, 0, 1920, 1040]);
    }

    #[test]
    fn only_the_middle_of_the_edge_calls_it() {
        let trigger = |edge, wanted| dock(edge, wanted, 1.0, &[MAIN]).unwrap().trigger;
        assert_eq!(trigger(Edge::Top, [1100, 0, 800, 300]), [1300, 0, 400, 1]);
        assert_eq!(trigger(Edge::Left, [0, 100, 300, 400]), [0, 200, 1, 200]);
        assert_eq!(trigger(Edge::Right, [0, 100, 300, 400]), [1919, 200, 1, 200]);
        // the taskbar is at the top: the panel comes out below it, but the pointer goes to the edge
        let screen = Screen { work: [0, 40, 1920, 1040], ..MAIN };
        let docked = dock(Edge::Top, [100, 0, 800, 300], 1.0, &[screen]).unwrap();
        assert_eq!((docked.place, docked.trigger), ([100, 40, 800, 300], [300, 0, 400, 1]));
        assert_eq!(up_to_the_edge(&docked), [100, 0, 800, 340]);
    }

    #[test]
    fn between_two_screens_there_is_no_edge() {
        let both = [MAIN, SECOND];
        // at the height of the second screen it goes to another edge
        assert_eq!(place(Edge::Right, [1500, 400, 400, 300], &both), (Edge::Top, [1500, 0, 400, 300]));
        // above it there is nothing to the right
        let narrow = [1500, 0, 400, 200];
        assert_eq!(place(Edge::Right, narrow, &both), (Edge::Right, [1520, 0, 400, 200]));
        assert_eq!(place(Edge::Left, [2000, 400, 400, 300], &both), (Edge::Top, [2000, 200, 400, 300]));
        assert_eq!(place(Edge::Right, [2000, 400, 400, 300], &both), (Edge::Right, [2800, 400, 400, 300]));
        // that screen is gone
        assert_eq!(place(Edge::Right, [2800, 400, 400, 300], &[MAIN]), (Edge::Right, [1520, 400, 400, 300]));
    }

    #[test]
    fn let_go_of_it_flies_to_the_nearest_edge() {
        let nearest =
            |place| let_go(place, 1.0, &[MAIN, SECOND]).map(|docked| (docked.edge, docked.place)).unwrap();
        assert_eq!(nearest([700, 60, 400, 300]), (Edge::Top, [700, 0, 400, 300]));
        assert_eq!(nearest([50, 400, 400, 300]), (Edge::Left, [0, 400, 400, 300]));
        // close to the seam, which is no edge
        assert_eq!(nearest([1500, 500, 400, 300]), (Edge::Top, [1500, 0, 400, 300]));
        assert_eq!(nearest([2700, 600, 400, 300]), (Edge::Right, [2800, 600, 400, 300]));
    }

    const DELAY: i64 = 300;
    const NOWHERE: (i32, i32) = (900, 700);
    const AT_THE_EDGE: (i32, i32) = (1000, 0);
    const INSIDE: (i32, i32) = (700, 200);

    fn docked() -> Docked {
        dock(Edge::Top, [600, 0, 800, 300], 1.0, &[MAIN]).unwrap()
    }

    /// Goes through these moments, 100 ms apart, and does what it says.
    fn walk(watch: &mut Watch, start_ms: i64, moments: &[((i32, i32), bool, bool)]) -> Vec<Step> {
        let step = |(i, &(pointer, is_down, is_busy)): (usize, &((i32, i32), bool, bool))| {
            let now_ms = start_ms + 100 * i as i64;
            let moment = Moment { pointer, is_down, was_clicked: false, is_busy, now_ms };
            let step = watch.step(&docked(), DELAY, &moment);
            match step {
                Step::ComeOut => watch.came_out(false),
                Step::GoAway => watch.went_away(),
                _ => {}
            }
            step
        };
        moments.iter().enumerate().map(step).collect()
    }

    use Step::*;

    #[test]
    fn it_comes_out_when_the_pointer_stays_at_the_edge() {
        let at = (AT_THE_EDGE, false, false);
        assert_eq!(walk(&mut Watch::default(), 0, &[at; 4]), [Stay, Stay, Stay, ComeOut]);
        // passing by, twice
        let away = (NOWHERE, false, false);
        assert_eq!(walk(&mut Watch::default(), 0, &[at, at, away, at, at, at]), [Stay; 6]);
        // next to the middle
        assert_eq!(walk(&mut Watch::default(), 0, &[((700, 0), false, false); 6]), [Stay; 6]);
    }

    #[test]
    fn after_a_click_at_the_edge_it_stays_away() {
        let (at, down) = ((AT_THE_EDGE, false, false), (AT_THE_EDGE, true, false));
        let steps = walk(&mut Watch::default(), 0, &[at, down, at, at, at, at, at, at]);
        assert_eq!(steps, [Stay, Expect, Relax, Stay, Stay, Stay, Stay, Stay]);
        // a click between two looks
        let mut watch = Watch::default();
        let click =
            Moment { pointer: AT_THE_EDGE, is_down: false, was_clicked: true, is_busy: false, now_ms: 0 };
        assert_eq!(watch.step(&docked(), DELAY, &click), Stay);
        assert_eq!(walk(&mut watch, 100, &[at; 5]), [Stay; 5]);
        // until the pointer comes back
        let mut watch = Watch::default();
        walk(&mut watch, 0, &[down, at, (NOWHERE, false, false)]);
        assert_eq!(walk(&mut watch, 500, &[at; 4]), [Stay, Stay, Stay, ComeOut]);
    }

    #[test]
    fn what_is_dragged_there_may_be_files() {
        let (down, away) = ((AT_THE_EDGE, true, false), (NOWHERE, true, false));
        // a window that is moved: nobody says that it is files
        let steps = walk(&mut Watch::default(), 0, &[away, down, down, down, away, (NOWHERE, false, false)]);
        assert_eq!(steps, [Stay, Expect, Stay, Stay, Stay, Relax]);

        let mut watch = Watch::default();
        walk(&mut watch, 0, &[down]);
        watch.came_out(true);
        // as long as they are held it stays, wherever they are
        assert_eq!(walk(&mut watch, 100, &[away; 8]), [Stay; 8]);
        let let_go = (NOWHERE, false, false);
        assert_eq!(walk(&mut watch, 900, &[let_go; 4]), [Stay, Stay, Stay, GoAway]);
    }

    #[test]
    fn it_goes_away_when_the_pointer_has_left() {
        let (inside, away) = ((INSIDE, false, false), (NOWHERE, false, false));
        let mut watch = Watch::default();
        watch.came_out(false);
        let steps = walk(&mut watch, 0, &[inside, away, away, inside, away, away, away, away]);
        assert_eq!(steps, [Stay, Stay, Stay, Stay, Stay, Stay, Stay, GoAway]);
        assert!(!watch.is_out());

        // not while a menu is open
        watch.came_out(false);
        assert_eq!(walk(&mut watch, 0, &[(NOWHERE, false, true); 9]), [Stay; 9]);
        // someone selects text elsewhere
        assert_eq!(walk(&mut watch, 900, &[(NOWHERE, true, false); 4]), [Stay, Stay, Stay, GoAway]);
    }

    #[test]
    fn the_first_time_it_shows_where_it_is() {
        let away = (NOWHERE, false, false);
        let mut watch = Watch::default();
        watch.came_out_to_be_seen(1_000, (5, 5));
        let steps = walk(&mut watch, 1_000, &[away; 19]);
        assert_eq!((&steps[..18], steps[18]), (&[Stay; 18][..], GoAway));
        // it has come out right under the pointer
        let inside = (INSIDE, false, false);
        watch.came_out_to_be_seen(1_000, INSIDE);
        let steps = walk(&mut watch, 1_000, &[inside; 19]);
        assert_eq!((&steps[..18], steps[18]), (&[Stay; 18][..], GoAway));
        watch.came_out_to_be_seen(1_000, (INSIDE.0 + 9, INSIDE.1));
        assert_eq!(walk(&mut watch, 1_000, &[inside; 30]), [Stay; 30]);
        // someone goes there and leaves again
        watch.came_out_to_be_seen(0, NOWHERE);
        assert_eq!(walk(&mut watch, 0, &[(INSIDE, false, false), away, away, away, away])[4], GoAway);
    }

    #[test]
    fn once_something_was_started_it_goes_away() {
        let inside = (INSIDE, false, false);
        let mut watch = Watch::default();
        watch.came_out(false);
        watch.leave_at(500);
        assert_eq!(walk(&mut watch, 300, &[inside; 3]), [Stay, Stay, GoAway]);
        // the pointer is still at the edge: that is not meant for it
        let at = (AT_THE_EDGE, false, false);
        assert_eq!(walk(&mut watch, 600, &[at; 6]), [Stay; 6]);

        // it could not be started, and that is what it says now
        watch.came_out(false);
        watch.leave_at(500);
        watch.stay();
        assert_eq!(walk(&mut watch, 300, &[inside; 6]), [Stay; 6]);
        // that has no meaning while it is away
        watch.went_away();
        watch.leave_at(0);
        assert!(!watch.is_out());
    }
}
