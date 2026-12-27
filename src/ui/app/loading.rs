//! What the pages show is looked up in the background. This asks for it.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use windows::Win32::UI::WindowsAndMessaging::*;

use super::{App, Page, TERMINALS_TIMER};
use crate::overview::open_folders;
use crate::snapshot::{SessionKey, Store};
use crate::ui::restore_page::{ICON, RestorePage};
use crate::ui::worker::{self, Icons, PlanRequest, Sources};
use crate::ui::{demo, launch_page, panel};
use crate::watch::Watch;

impl App {
    pub(super) fn reload(&mut self) {
        self.round += 1;
        self.reloaded = Some(Instant::now());
        if self.demo {
            self.isolation = demo::isolation(self.lang);
            self.recent.load(demo::listing(self.lang), &self.config);
            self.recent.set_open(demo::open(self.lang));
            return;
        }
        self.watch_sessions();
        let sources = Sources {
            history_files: self.config.history_files.clone(),
            added: [self.config.added_dirs.as_slice(), &self.config.favorites].concat(),
            opened: self.opened.times.iter().map(|(path, time)| (path.clone(), *time)).collect(),
            accounts: self.isolated_accounts(),
        };
        worker::reload(self.mailbox.clone(), self.round, sources);
    }

    /// Their identifiers.
    pub(super) fn isolated_accounts(&self) -> Vec<String> {
        let ready = self.isolation.environments.iter().filter(|environment| environment.is_ready());
        ready.map(|environment| environment.user.clone()).collect()
    }

    /// Begins again when the user has changed where the files of Claude Code are.
    pub(super) fn watch_sessions(&mut self) {
        let files = &self.config.history_files;
        let accounts = self.isolated_accounts();
        let is_same =
            |(_, other, others): &(Watch, Vec<PathBuf>, Vec<String>)| (other, others) == (files, &accounts);
        if !self.watch.as_ref().is_some_and(is_same) {
            let watch = worker::watch_sessions(self.mailbox.clone(), files.clone(), accounts.clone());
            self.watch = Some((watch, files.clone(), accounts));
        }
    }

    /// Claude Code may have been used and programs opened since the window was last in front.
    pub(super) fn refresh(&mut self) {
        let is_old = |time: Option<Instant>| time.is_none_or(|time| time.elapsed() > Duration::from_secs(2));
        if is_old(self.reloaded) {
            self.reload();
        }
        if self.page == Page::Restore && is_old(self.planned) {
            self.plan();
        }
        if self.page == Page::Launch && is_old(self.icons_loaded) {
            self.load_icons();
        }
        if self.page == Page::Workspace {
            self.look_at_desktop();
        }
        let interval = match self.page {
            Page::Overview => 2_000,
            Page::Recent => 5_000,
            _ => return,
        };
        self.look_for_terminals();
        unsafe {
            SetTimer(Some(self.hwnd), TERMINALS_TIMER, interval, None);
        }
    }

    /// The list of folders says which of them are open.
    pub(super) fn mark_open(&mut self) {
        self.recent.set_open(open_folders(self.overview.tiles(), &self.sessions));
    }

    /// The demo has none, because it must not show real ones.
    pub(super) fn look_for_terminals(&mut self) {
        if self.demo {
            self.overview.load(vec![], &self.config);
        } else if !std::mem::replace(&mut self.looking, true) {
            worker::look_for_terminals(self.mailbox.clone());
        }
    }

    /// Looks for what can be restored. Nothing changes under the user's hands while it is being restored.
    pub(super) fn plan(&mut self) {
        if self.restore.is_running() {
            return;
        }
        let icon_size = (ICON * self.scale).round() as u32;
        self.planned = Some(Instant::now());
        if self.demo {
            self.restore.load(demo::plan(self.lang, icon_size));
            return;
        }
        self.plan_round += 1;
        self.planning = true;
        let request = PlanRequest {
            round: self.plan_round,
            store: Store { dir: self.paths.snapshots() },
            session: self.session.unwrap_or(SessionKey { logon_ms: 0 }),
            record: self.restore.record(),
            config: self.config.clone(),
            icon_size,
        };
        worker::plan(self.mailbox.clone(), request);
    }

    /// For a new workspace.
    fn look_at_desktop(&mut self) {
        let icon_size = (ICON * self.scale).round() as u32;
        self.desktop_round += 1;
        if self.demo {
            return self.workspace.load(demo::desktop(self.lang, icon_size));
        }
        let (mailbox, round) = (self.mailbox.clone(), self.desktop_round);
        let saved = self.workspace.saved().to_vec();
        if self.workspace.follows_desktop() {
            let store = Store { dir: self.paths.snapshots() };
            worker::look_at_desktop(mailbox, round, store, self.session, saved, icon_size);
        } else if !self.workspace.is_loaded() {
            // these do not change by themselves
            worker::look_at_items(mailbox, round, saved, icon_size);
        }
    }

    /// Icons are not worth keeping while nobody looks at them.
    pub(super) fn forget_plan(&mut self) {
        if !self.restore.is_running() {
            self.restore = RestorePage::default();
            self.planned = None;
        }
    }

    /// Sharp in both the window and the panel.
    fn icon_size(&self) -> u32 {
        (launch_page::ICON * self.scale.max(panel::scale())).round() as u32
    }

    /// The panel can be on a screen with another scale by now.
    pub(super) fn load_larger_icons(&mut self) {
        if self.icon_size() > self.icons_size {
            self.load_icons();
        }
    }

    /// Programs may have been updated, moved or removed since the last time.
    pub(super) fn load_icons(&mut self) {
        let size = self.icon_size();
        (self.icons_loaded, self.icons_size) = (Some(Instant::now()), size);
        self.icons_round += 1;
        if self.demo {
            self.launch.set_icons(demo::icons(&self.launch.launcher, size));
            return;
        }
        let entries = self.launch.launcher.entries().cloned().collect();
        worker::load_icons(self.mailbox.clone(), self.icons_round, entries, size);
    }

    pub(super) fn forget_icons(&mut self) {
        self.launch.set_icons(Icons::default());
        self.icons_loaded = None;
    }
}
