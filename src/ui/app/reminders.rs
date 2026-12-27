//! Tells the user about sessions that need them.

use std::rc::Rc;
use std::time::Instant;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::{App, REMINDER_TIMER, with};
use crate::agents::Session;
use crate::capture::ProcId;
use crate::config::Sound;
use crate::notify::{Kind, Moment, Rules};
use crate::ui::draw::Fonts;
use crate::ui::overview_page::task_in;
use crate::ui::page::PushStatus;
use crate::ui::theme::Theme;
use crate::ui::tray::{self, Status as TrayStatus};
use crate::ui::{toast, worker};
use crate::win::{embed, presence, session, sound, time};
use crate::{names, text};

/// What `remind` has to do.
struct Notice {
    is_new: bool,
    sound: Sound,
    toast: bool,
    content: toast::Content,
    theme: &'static Theme,
    fonts: Rc<Fonts>,
    /// Only when it is different from before.
    tray: Option<TrayStatus>,
    is_pending: bool,
}

/// Tells the user about sessions that need them, when it is time for that, and keeps the tray up to date.
pub(super) fn remind(hwnd: HWND) {
    let Some(Some(notice)) = with(|app| app.knows_sessions.then(|| app.notice())) else { return };
    if notice.is_new {
        sound::play(&notice.sound);
    }
    if notice.is_new && notice.toast {
        toast::show(hwnd, notice.content, notice.theme, &notice.fonts);
    } else {
        toast::update(notice.content, notice.theme);
    }
    if let Some(status) = notice.tray {
        tray::update(hwnd, status);
    }
    unsafe {
        // the time on it has to be kept up to date
        if notice.is_pending || toast::is_visible() {
            SetTimer(Some(hwnd), REMINDER_TIMER, 1_000, None);
        } else {
            let _ = KillTimer(Some(hwnd), REMINDER_TIMER);
        }
    }
}

pub(super) fn add_to_tray(hwnd: HWND) {
    if let Some(status) = with(|app| *app.tray.insert(app.tray_status())) {
        tray::add(hwnd, status);
    }
}

impl App {
    fn rules(&self) -> Rules {
        const MINUTE: i64 = 60_000;
        let wanted = &self.config.reminders;
        Rules {
            on_wait: wanted.on_wait,
            on_done: wanted.on_done,
            alert: wanted.toast || wanted.sound != Sound::Off,
            push: wanted.push,
            push_after_ms: i64::from(wanted.push_after) * MINUTE,
            away_after_ms: (wanted.push_away > 0).then(|| i64::from(wanted.push_away) * MINUTE),
        }
    }

    /// Sends a message to the user's phone.
    pub(super) fn push(&mut self, text: String, about: Vec<(ProcId, i64)>) {
        self.push = Some(PushStatus::Sending);
        worker::push(self.mailbox.clone(), self.config.reminders.clone(), text, about);
    }

    fn push_about(&mut self, sessions: &[(ProcId, Kind)]) {
        let line = |(process, kind): &(ProcId, Kind)| {
            let session = self.sessions.iter().find(|session| session.proc == *process)?;
            let name = names::name_of(&self.config.session_names, session);
            let line = text::push_line(self.lang, *kind, &session.folder(), &session.label(name));
            Some((line, (session.proc, session.since_ms)))
        };
        let (lines, about): (Vec<String>, Vec<_>) = sessions.iter().filter_map(line).unzip();
        if !lines.is_empty() {
            self.push(lines.join("\n"), about);
        }
    }

    fn is_muted(&self) -> bool {
        self.muted_until.is_some_and(|end| Instant::now() < end)
    }

    fn moment(&self) -> Moment {
        let front = unsafe { GetForegroundWindow() };
        let front = if front == self.hwnd { embed::focused() } else { Some(front.0 as isize) };
        let in_front = self.overview.tiles().iter().find(|tile| Some(tile.id) == front && tile.one_tab);
        Moment {
            now_ms: presence::awake_ms(),
            idle_ms: presence::idle_ms(),
            locked: session::is_locked(),
            fullscreen: presence::is_fullscreen(),
            muted: self.is_muted(),
            in_front: in_front.map(|tile| tile.agents.clone()).unwrap_or_default(),
        }
    }

    fn notice(&mut self) -> Notice {
        let (rules, moment) = (self.rules(), self.moment());
        let events = self.notifier.on(&self.sessions, &rules, &moment);
        self.push_about(&events.push);
        if moment.muted || !toast::is_visible() {
            self.listed.clear();
        }
        let is_new = !events.alert.is_empty();
        if is_new {
            // the new ones first, and then whoever else is waiting
            let waiting = self.sessions.iter().filter(|session| session.is_waiting());
            let known = std::mem::take(&mut self.listed);
            for process in events.alert.into_iter().chain(known).chain(waiting.map(|session| session.proc)) {
                if !self.listed.contains(&process) {
                    self.listed.push(process);
                }
            }
        }
        let status = self.tray_status();
        Notice {
            is_new,
            sound: self.config.reminders.sound.clone(),
            toast: self.config.reminders.toast,
            content: self.toast_content(&rules),
            theme: self.theme,
            fonts: self.fonts.clone(),
            tray: (self.tray.replace(status) != Some(status)).then_some(status),
            is_pending: self.notifier.is_pending(),
        }
    }

    fn toast_content(&self, rules: &Rules) -> toast::Content {
        let needs = |process: &ProcId| {
            let session = self.sessions.iter().find(|session| session.proc == *process)?;
            Some((session, self.notifier.needs(*process, rules)?))
        };
        let listed: Vec<(&Session, Kind)> = self.listed.iter().filter_map(needs).collect();
        toast::content(self.lang, &listed, time::now_ms(), |session| {
            let name = names::name_of(&self.config.session_names, session);
            if !name.is_empty() {
                return session.label(name);
            }
            // the title is that of the tab on display
            let tile = self.overview.tile_of(session.proc).filter(|tile| tile.one_tab);
            session.label(tile.map_or("", |tile| task_in(&tile.title, &session.folder())))
        })
    }

    pub(super) fn tray_status(&self) -> TrayStatus {
        TrayStatus {
            lang: self.lang,
            waiting: self.sessions.iter().filter(|session| session.is_waiting()).count(),
            muted: self.is_muted(),
            paused: !self.config.record,
        }
    }
}
