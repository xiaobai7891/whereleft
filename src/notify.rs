//! When to tell the user that a session needs them: on the desktop, and on the phone when nobody comes.

use std::collections::HashMap;

use crate::agents::{Session, State, Wait};
use crate::capture::ProcId;

/// Whoever answers right away need not be told.
const SETTLE_MS: i64 = 3_000;
/// After a full-screen program or the lock screen the user may be on the way to the terminal already.
const BACK_MS: i64 = 5_000;
/// A push that failed is tried again after each of these.
const RETRIES_MS: [i64; 3] = [5_000, 30_000, 120_000];
/// The user is still there when a shorter task ends.
const LONG_TASK_MS: i64 = 10_000;

/// Whether the user may have to be told about one of them soon. It matters then which windows they are in.
pub fn has_news(before: &[Session], now: &[Session]) -> bool {
    now.iter().any(|session| !session.state.is_working() && !before.contains(session))
}

/// What the user wants to be told, and how.
#[derive(Clone, Debug, PartialEq)]
pub struct Rules {
    pub on_wait: bool,
    pub on_done: bool,
    /// On the desktop, whether seen or heard.
    pub alert: bool,
    pub push: bool,
    pub push_after_ms: i64,
    /// Without touching mouse and keyboard for so long the user counts as gone.
    pub away_after_ms: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Moment {
    /// From a clock that nobody can set.
    pub now_ms: i64,
    /// Since the mouse or the keyboard was used.
    pub idle_ms: i64,
    pub locked: bool,
    pub fullscreen: bool,
    pub muted: bool,
    /// The sessions the user is looking at.
    pub in_front: Vec<ProcId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Approval,
    Answer,
    Done,
}

impl From<Wait> for Kind {
    fn from(wait: Wait) -> Self {
        match wait {
            Wait::Approval => Self::Approval,
            Wait::Answer => Self::Answer,
        }
    }
}

/// What is to be done now.
#[derive(Debug, Default, PartialEq)]
pub struct Events {
    pub alert: Vec<ProcId>,
    pub push: Vec<(ProcId, Kind)>,
}

struct Track {
    state: State,
    since_ms: i64,
    began_ms: i64,
    /// Both delays count from here.
    from_ms: i64,
    /// How long it was busy before this.
    worked_ms: i64,
    alerted: bool,
    pushed: bool,
    /// How often that has failed, and when to try again.
    failures: usize,
    retry_ms: Option<i64>,
}

impl Track {
    fn is_same(&self, session: &Session) -> bool {
        // different kinds of work follow one another
        self.state.is_working() && session.state.is_working()
            || self.state == session.state && self.since_ms == session.since_ms
    }

    fn needs(&self, rules: &Rules) -> Option<Kind> {
        match self.state {
            State::Waiting(wait) if rules.on_wait => Some(wait.into()),
            State::Idle if rules.on_done && self.worked_ms >= LONG_TASK_MS => Some(Kind::Done),
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct Notifier {
    tracks: HashMap<ProcId, Track>,
    started: bool,
    pending: bool,
    /// When the user could not be told anything for the last time.
    blocked_ms: Option<i64>,
}

impl Notifier {
    /// To be asked whenever something about the sessions has changed, and every second while `is_pending`.
    pub fn on(&mut self, sessions: &[Session], rules: &Rules, moment: &Moment) -> Events {
        self.follow(sessions, moment.now_ms);
        let away = moment.locked || rules.away_after_ms.is_some_and(|limit| moment.idle_ms >= limit);
        if moment.locked || moment.fullscreen {
            self.blocked_ms = Some(moment.now_ms);
        }
        let is_free = self.blocked_ms.is_none_or(|blocked| moment.now_ms - blocked >= BACK_MS);
        let mut events = Events::default();
        self.pending = false;
        for session in sessions {
            let Some(track) = self.tracks.get_mut(&session.proc) else { continue };
            let Some(kind) = track.needs(rules) else { continue };
            if moment.muted {
                track.from_ms = moment.now_ms;
            }
            let waited_ms = moment.now_ms - track.from_ms;
            if waited_ms >= SETTLE_MS {
                if !rules.alert || (!moment.locked && moment.in_front.contains(&session.proc)) {
                    track.alerted = true;
                } else if !track.alerted && is_free {
                    track.alerted = true;
                    events.alert.push(session.proc);
                }
                let is_due = match track.retry_ms {
                    Some(time) => moment.now_ms >= time,
                    None => away || waited_ms >= rules.push_after_ms,
                };
                if rules.push && !track.pushed && is_due {
                    track.pushed = true;
                    events.push.push((session.proc, kind));
                }
            }
            self.pending |= !track.alerted || (rules.push && !track.pushed);
        }
        events
    }

    /// The last push about this session did not get through, but another one may.
    /// `since_ms` is that of the session at the time.
    pub fn push_failed(&mut self, proc: ProcId, since_ms: i64, now_ms: i64) {
        let is_meant = |track: &&mut Track| track.pushed && track.since_ms == since_ms;
        let Some(track) = self.tracks.get_mut(&proc).filter(is_meant) else { return };
        if let Some(delay) = RETRIES_MS.get(track.failures) {
            (track.pushed, track.retry_ms) = (false, Some(now_ms + delay));
            track.failures += 1;
            self.pending = true;
        }
    }

    /// Something will be due without any session changing.
    pub fn is_pending(&self) -> bool {
        self.pending
    }

    /// What the user should do about this session, if anything.
    pub fn needs(&self, proc: ProcId, rules: &Rules) -> Option<Kind> {
        self.tracks.get(&proc)?.needs(rules)
    }

    fn follow(&mut self, sessions: &[Session], now_ms: i64) {
        // the user was not here when those began to wait that we find waiting
        let is_first = !std::mem::replace(&mut self.started, true);
        self.tracks.retain(|proc, _| sessions.iter().any(|session| session.proc == *proc));
        for session in sessions {
            let old = self.tracks.get(&session.proc);
            if old.is_some_and(|track| track.is_same(session)) {
                continue;
            }
            let worked = old.filter(|track| track.state.is_working()).map(|track| now_ms - track.began_ms);
            let track = Track {
                state: session.state,
                since_ms: session.since_ms,
                began_ms: now_ms,
                from_ms: now_ms,
                worked_ms: worked.unwrap_or(0),
                alerted: false,
                pushed: is_first,
                failures: 0,
                retry_ms: None,
            };
            self.tracks.insert(session.proc, track);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::Agent;

    const MINUTE: i64 = 60_000;
    const APPROVAL: State = State::Waiting(Wait::Approval);
    const ANSWER: State = State::Waiting(Wait::Answer);

    fn id(pid: u32) -> ProcId {
        ProcId { pid, created: u64::from(pid) }
    }

    /// Sessions, settings and a clock that can be moved.
    struct Desk {
        sessions: Vec<Session>,
        rules: Rules,
        moment: Moment,
        notifier: Notifier,
    }

    impl Desk {
        /// Has been running for a while, with these sessions at work.
        fn new(pids: &[u32]) -> Self {
            let mut desk = Self::found(&pids.iter().map(|pid| (*pid, State::Busy)).collect::<Vec<_>>());
            assert_eq!(desk.after(5), (vec![], vec![]));
            desk
        }

        /// Not started yet.
        fn found(sessions: &[(u32, State)]) -> Self {
            let session = |&(pid, state): &(u32, State)| Session {
                agent: Agent::Claude,
                proc: id(pid),
                id: String::new(),
                name: String::new(),
                cwd: r"E:\a".into(),
                state,
                since_ms: 1,
            };
            let rules = Rules {
                on_wait: true,
                on_done: false,
                alert: true,
                push: true,
                push_after_ms: 2 * MINUTE,
                away_after_ms: Some(3 * MINUTE),
            };
            Self {
                sessions: sessions.iter().map(session).collect(),
                rules,
                moment: Moment::default(),
                notifier: Notifier::default(),
            }
        }

        fn set(&mut self, pid: u32, state: State) {
            let session = self.sessions.iter_mut().find(|session| session.proc == id(pid)).unwrap();
            (session.state, session.since_ms) = (state, session.since_ms + 1);
        }

        /// The push about what this session is waiting for now does not get through.
        fn fail(&mut self, pid: u32) {
            let since_ms = self.sessions.iter().find(|session| session.proc == id(pid)).unwrap().since_ms;
            self.notifier.push_failed(id(pid), since_ms, self.moment.now_ms);
        }

        fn ask(&mut self) -> (Vec<u32>, Vec<(u32, Kind)>) {
            let events = self.notifier.on(&self.sessions, &self.rules, &self.moment);
            let pushed = events.push.iter().map(|(proc, kind)| (proc.pid, *kind)).collect();
            (events.alert.iter().map(|proc| proc.pid).collect(), pushed)
        }

        /// Asks once every second, as the program does, and collects the answers.
        fn after(&mut self, seconds: i64) -> (Vec<u32>, Vec<(u32, Kind)>) {
            let mut all = self.ask();
            for _ in 0..seconds {
                self.moment.now_ms += 1_000;
                let (alerted, pushed) = self.ask();
                all.0.extend(alerted);
                all.1.extend(pushed);
            }
            all
        }
    }

    #[test]
    fn a_session_that_stops_is_news() {
        let desk = |states: &[(u32, State)]| Desk::found(states).sessions;
        let busy = desk(&[(1, State::Busy), (2, State::Busy)]);
        for state in [APPROVAL, ANSWER, State::Idle] {
            assert!(has_news(&busy, &desk(&[(1, State::Busy), (2, state)])), "{state:?}");
            // found like that, such as when the program starts
            assert!(has_news(&[], &desk(&[(1, state)])), "{state:?}");
        }
        // nothing about these is new
        let stopped = desk(&[(1, State::Idle), (2, APPROVAL)]);
        assert!(
            !has_news(&stopped, &stopped) && !has_news(&stopped, &busy) && !has_news(&stopped, &stopped[..1])
        );
        // once more, so fast that nobody saw it working in between
        let mut again = stopped.clone();
        again[0].since_ms += 1;
        assert!(has_news(&stopped, &again));
    }

    #[test]
    fn whoever_answers_within_three_seconds_is_left_alone() {
        let mut desk = Desk::new(&[1]);
        desk.set(1, APPROVAL);
        assert_eq!(desk.after(2), (vec![], vec![]));
        assert!(desk.notifier.is_pending());
        desk.set(1, State::Busy);
        assert_eq!(desk.after(300), (vec![], vec![]));
        assert!(!desk.notifier.is_pending());
    }

    #[test]
    fn every_wait_is_told_once_and_pushed_once() {
        let mut desk = Desk::new(&[1]);
        desk.set(1, APPROVAL);
        assert_eq!(desk.after(3), (vec![1], vec![]));
        assert_eq!(desk.after(116), (vec![], vec![]));
        assert_eq!(desk.after(1), (vec![], vec![(1, Kind::Approval)]));
        assert_eq!(desk.after(600), (vec![], vec![]));
        assert!(!desk.notifier.is_pending());
        // answered, and it asks again
        desk.set(1, State::Busy);
        assert_eq!(desk.after(5), (vec![], vec![]));
        desk.set(1, ANSWER);
        assert_eq!(desk.after(120), (vec![1], vec![(1, Kind::Answer)]));
        // so fast that nobody saw it working in between
        desk.set(1, ANSWER);
        assert_eq!(desk.after(3), (vec![1], vec![]));
    }

    #[test]
    fn nothing_is_pushed_once_the_user_has_answered() {
        let mut desk = Desk::new(&[1, 2]);
        desk.set(1, APPROVAL);
        desk.set(2, ANSWER);
        assert_eq!(desk.after(100), (vec![1, 2], vec![]));
        desk.set(1, State::Busy);
        // the terminal of the other one was closed
        desk.sessions.pop();
        assert_eq!(desk.after(600), (vec![], vec![]));
        assert!(!desk.notifier.is_pending());
    }

    #[test]
    fn those_that_wait_together_are_told_together() {
        let mut desk = Desk::new(&[1, 2, 3]);
        for pid in [1, 2, 3] {
            desk.set(pid, ANSWER);
        }
        desk.after(2);
        desk.moment.now_ms += 1_000;
        assert_eq!(desk.ask().0, [1, 2, 3]);
    }

    #[test]
    fn a_terminal_the_user_is_looking_at_needs_no_alert() {
        let mut desk = Desk::new(&[1, 2]);
        desk.moment.in_front = vec![id(1)];
        desk.set(1, APPROVAL);
        desk.set(2, APPROVAL);
        assert_eq!(desk.after(3), (vec![2], vec![]));
        // the user has seen it and does something else first
        desk.moment.in_front.clear();
        assert!(desk.after(60).0.is_empty());
        // but does not come back to it
        assert_eq!(desk.after(60).1, [(1, Kind::Approval), (2, Kind::Approval)]);
    }

    #[test]
    fn a_full_screen_program_is_not_disturbed_until_it_ends() {
        let mut desk = Desk::new(&[1]);
        desk.moment.fullscreen = true;
        desk.set(1, ANSWER);
        assert_eq!(desk.after(130), (vec![], vec![(1, Kind::Answer)]));
        assert!(desk.notifier.is_pending());
        desk.moment.fullscreen = false;
        assert_eq!(desk.after(4), (vec![], vec![]));
        assert_eq!(desk.after(1), (vec![1], vec![]));
    }

    #[test]
    fn whoever_goes_to_the_terminal_after_a_full_screen_program_is_left_alone() {
        let mut desk = Desk::new(&[1, 2]);
        desk.moment.fullscreen = true;
        desk.set(1, ANSWER);
        desk.set(2, APPROVAL);
        assert!(desk.after(60).0.is_empty());
        desk.moment.fullscreen = false;
        assert!(desk.after(2).0.is_empty());
        desk.moment.in_front = vec![id(1)];
        assert!(desk.after(1).0.is_empty());
        // answered, and on to something else; nobody has looked at the other one
        desk.set(1, State::Busy);
        desk.moment.in_front.clear();
        assert_eq!(desk.after(10).0, [2]);
        // out of it for a moment only
        desk.set(1, ANSWER);
        for fullscreen in [true, false, true, false, true] {
            desk.moment.fullscreen = fullscreen;
            assert!(desk.after(4).0.is_empty());
        }
    }

    #[test]
    fn whoever_is_gone_gets_the_push_at_once() {
        let mut desk = Desk::new(&[1]);
        desk.moment.idle_ms = 3 * MINUTE;
        desk.set(1, APPROVAL);
        assert!(desk.after(2).1.is_empty());
        assert_eq!(desk.after(1), (vec![1], vec![(1, Kind::Approval)]));

        // gone while it is waiting
        let mut desk = Desk::new(&[1]);
        desk.set(1, APPROVAL);
        assert!(desk.after(10).1.is_empty());
        desk.moment.idle_ms = 3 * MINUTE;
        assert_eq!(desk.after(1).1, [(1, Kind::Approval)]);

        // the user does not want us to guess
        let mut desk = Desk::new(&[1]);
        desk.rules.away_after_ms = None;
        desk.moment.idle_ms = 60 * MINUTE;
        desk.set(1, APPROVAL);
        assert!(desk.after(119).1.is_empty());
        assert_eq!(desk.after(1).1, [(1, Kind::Approval)]);
    }

    #[test]
    fn behind_the_lock_screen_only_the_push_makes_sense() {
        let mut desk = Desk::new(&[1]);
        desk.rules.away_after_ms = None;
        desk.moment.locked = true;
        // it was in front when the user left
        desk.moment.in_front = vec![id(1)];
        desk.set(1, APPROVAL);
        assert_eq!(desk.after(3), (vec![], vec![(1, Kind::Approval)]));
        desk.moment.locked = false;
        desk.moment.in_front.clear();
        assert_eq!(desk.after(4), (vec![], vec![]));
        assert_eq!(desk.after(1), (vec![1], vec![]));
    }

    #[test]
    fn nothing_happens_while_muted_and_what_still_waits_is_told_afterwards() {
        let mut desk = Desk::new(&[1, 2]);
        desk.moment.muted = true;
        desk.moment.locked = true;
        desk.set(1, APPROVAL);
        desk.set(2, ANSWER);
        assert_eq!(desk.after(3_600), (vec![], vec![]));
        assert!(desk.notifier.is_pending());
        desk.set(2, State::Busy);
        (desk.moment.muted, desk.moment.locked) = (false, false);
        // the phone gets its turn only if nobody reacts to the alert
        assert_eq!(desk.after(100), (vec![1], vec![]));
        assert_eq!(desk.after(20), (vec![], vec![(1, Kind::Approval)]));
    }

    #[test]
    fn what_waited_before_we_were_started_is_told_but_not_pushed() {
        let mut desk = Desk::found(&[(1, APPROVAL), (2, ANSWER), (3, State::Busy)]);
        desk.moment.idle_ms = 60 * MINUTE;
        assert_eq!(desk.after(600), (vec![1, 2], vec![]));
        assert!(!desk.notifier.is_pending());
        // from now on everything is as usual
        desk.set(1, State::Busy);
        desk.set(3, ANSWER);
        assert_eq!(desk.after(3), (vec![3], vec![(3, Kind::Answer)]));
        // even when there was nothing at all at first
        let mut desk = Desk::found(&[]);
        assert_eq!(desk.after(5), (vec![], vec![]));
        desk.sessions = Desk::found(&[(9, ANSWER)]).sessions;
        assert_eq!(desk.after(120), (vec![9], vec![(9, Kind::Answer)]));
    }

    #[test]
    fn the_end_of_a_long_task_is_told_on_request() {
        let finish = |on_done: bool, seconds: i64, end: State| {
            let mut desk = Desk::new(&[1]);
            desk.rules.on_done = on_done;
            desk.set(1, State::Idle);
            desk.after(5);
            desk.set(1, State::Busy);
            desk.after(seconds / 2);
            // from thinking to running a command
            desk.set(1, State::Busy);
            desk.after(seconds - seconds / 2);
            desk.set(1, end);
            desk.after(120)
        };
        assert_eq!(finish(true, 10, State::Idle), (vec![1], vec![(1, Kind::Done)]));
        assert_eq!(finish(true, 9, State::Idle), (vec![], vec![]));
        assert_eq!(finish(false, 60, State::Idle), (vec![], vec![]));
        assert_eq!(finish(true, 60, ANSWER), (vec![1], vec![(1, Kind::Answer)]));
        // a question that was turned down is not the end of a task
        let mut desk = Desk::new(&[1]);
        desk.rules.on_done = true;
        desk.after(60);
        desk.set(1, APPROVAL);
        desk.after(2);
        desk.set(1, State::Idle);
        assert_eq!(desk.after(120), (vec![], vec![]));
    }

    #[test]
    fn a_state_that_is_not_known_counts_as_working() {
        let mut desk = Desk::new(&[1]);
        desk.rules.on_done = true;
        desk.set(1, State::Busy);
        desk.after(6);
        let before = desk.sessions.clone();
        desk.set(1, State::Unknown);
        assert!(!has_news(&before, &desk.sessions));
        assert_eq!(desk.after(6), (vec![], vec![]));
        assert!(!desk.notifier.is_pending());
        // it has worked for 12 seconds altogether
        desk.set(1, State::Idle);
        assert_eq!(desk.after(3).0, [1]);
    }

    #[test]
    fn each_part_can_be_turned_off() {
        let mut desk = Desk::new(&[1]);
        desk.rules.alert = false;
        desk.set(1, APPROVAL);
        assert_eq!(desk.after(120), (vec![], vec![(1, Kind::Approval)]));

        let mut desk = Desk::new(&[1]);
        desk.rules.push = false;
        desk.moment.locked = true;
        desk.set(1, APPROVAL);
        assert_eq!(desk.after(600), (vec![], vec![]));
        desk.moment.locked = false;
        assert_eq!(desk.after(5), (vec![1], vec![]));
        assert!(!desk.notifier.is_pending());

        let mut desk = Desk::new(&[1]);
        desk.rules.on_wait = false;
        desk.set(1, APPROVAL);
        assert_eq!(desk.after(600), (vec![], vec![]));
        assert!(!desk.notifier.is_pending());
    }

    #[test]
    fn a_push_without_delay_still_waits_for_the_quick_answer() {
        let mut desk = Desk::new(&[1]);
        desk.rules.push_after_ms = 0;
        desk.set(1, APPROVAL);
        assert!(desk.after(2).1.is_empty());
        assert_eq!(desk.after(1).1, [(1, Kind::Approval)]);
    }

    #[test]
    fn a_push_that_failed_is_tried_three_more_times() {
        let mut desk = Desk::new(&[1]);
        desk.rules.push_after_ms = 0;
        desk.set(1, APPROVAL);
        assert_eq!(desk.after(3).1.len(), 1);
        for seconds in [5, 30, 120] {
            desk.fail(1);
            assert!(desk.notifier.is_pending());
            assert!(desk.after(seconds - 1).1.is_empty());
            assert_eq!(desk.after(1), (vec![], vec![(1, Kind::Approval)]));
        }
        desk.fail(1);
        assert_eq!(desk.after(600), (vec![], vec![]));
        assert!(!desk.notifier.is_pending());
    }

    #[test]
    fn a_failed_push_is_forgotten_once_the_user_has_answered() {
        let mut desk = Desk::new(&[1]);
        desk.rules.push_after_ms = 0;
        desk.set(1, APPROVAL);
        desk.after(3);
        desk.fail(1);
        desk.set(1, State::Busy);
        assert_eq!(desk.after(600), (vec![], vec![]));
        // the bad news can also come later than the answer
        desk.fail(1);
        desk.notifier.push_failed(id(9), 1, desk.moment.now_ms);
        assert_eq!(desk.after(600), (vec![], vec![]));
        desk.set(1, ANSWER);
        assert_eq!(desk.after(3).1, [(1, Kind::Answer)]);
    }

    #[test]
    fn an_old_push_that_failed_does_not_repeat_the_new_one() {
        let mut desk = Desk::new(&[1]);
        desk.rules.push_after_ms = 0;
        desk.set(1, APPROVAL);
        desk.after(3);
        let old = desk.sessions[0].since_ms;
        // while curl is still trying, the user answers and there is another question
        desk.set(1, State::Busy);
        desk.after(1);
        desk.set(1, ANSWER);
        assert_eq!(desk.after(3).1, [(1, Kind::Answer)]);
        desk.notifier.push_failed(id(1), old, desk.moment.now_ms);
        assert!(desk.after(600).1.is_empty());
    }

    #[test]
    fn it_knows_what_a_session_needs() {
        let mut desk = Desk::new(&[1, 2]);
        desk.set(1, APPROVAL);
        desk.after(5);
        let needs = |desk: &Desk, pid| desk.notifier.needs(id(pid), &desk.rules);
        assert_eq!((needs(&desk, 1), needs(&desk, 2), needs(&desk, 9)), (Some(Kind::Approval), None, None));
        desk.set(1, State::Busy);
        desk.after(0);
        assert_eq!(needs(&desk, 1), None);
    }
}
