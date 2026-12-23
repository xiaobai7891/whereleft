//! The background thread that looks at what is open every half minute.

use std::collections::HashSet;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

use crate::capture::{Env, classify};
use crate::snapshot::{Event, Recorder, SessionKey, Store};
use crate::storage::{Paths, log};
use crate::win;
use crate::win::session;
use crate::win::time::now_ms;

const INTERVAL: Duration = Duration::from_secs(30);

pub enum Order {
    Locked,
    Unlocked,
    Paused(bool),
    /// Forget everything recorded so far.
    Clear,
}

/// Ends with the program, or when it is dropped.
pub struct Recording(Sender<Order>);

impl Recording {
    pub fn start(paths: Paths, session: SessionKey, paused: bool) -> Self {
        let (sender, orders) = channel();
        thread::spawn(move || run(&paths, session, paused, &orders));
        Self(sender)
    }

    pub fn tell(&self, order: Order) {
        let _ = self.0.send(order);
    }
}

fn run(paths: &Paths, session: SessionKey, paused: bool, orders: &Receiver<Order>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let store = Store { dir: paths.snapshots() };
    let mut recorder = resume(&store, session);
    recorder.on(Event::Paused(paused), 0);
    if session::is_locked() {
        recorder.on(Event::Locked, 0);
    }
    let env = Env::current();
    let mut seen = HashSet::new();
    loop {
        if recorder.wants_capture() {
            let shutting_down = session::is_shutting_down();
            let event = match win::capture() {
                Ok(raw) => Event::Captured {
                    items: classify(&raw, &mut seen, &env),
                    shutting_down: shutting_down || session::is_shutting_down(),
                },
                Err(error) => {
                    log(paths, &format!("looking at open programs failed: {error}"));
                    Event::CaptureFailed
                }
            };
            if let Some(snapshot) = recorder.on(event, now_ms())
                && let Err(error) = store.save(&snapshot).and_then(|()| store.prune())
            {
                log(paths, &format!("saving what is open failed: {error}"));
                recorder.save_failed();
            }
        }
        let next = Instant::now() + INTERVAL;
        loop {
            match orders.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(Order::Locked) => drop(recorder.on(Event::Locked, 0)),
                Ok(Order::Unlocked) => drop(recorder.on(Event::Unlocked, 0)),
                Ok(Order::Paused(paused)) => drop(recorder.on(Event::Paused(paused), 0)),
                Ok(Order::Clear) => {
                    if let Err(error) = store.clear() {
                        log(paths, &format!("clearing the records failed: {error}"));
                    }
                    recorder.save_failed();
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

/// Continues the numbering when the program is started again within one session.
fn resume(store: &Store, session: SessionKey) -> Recorder {
    match store.load_all().into_iter().find(|snapshot| snapshot.session.is_same(&session)) {
        Some(latest) => Recorder::new(latest.session, latest.seq + 1),
        None => Recorder::new(session, 0),
    }
}
