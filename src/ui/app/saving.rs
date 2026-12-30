//! Everything that is kept in files.

use std::path::Path;

use serde::Serialize;

use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::{App, ENTRIES_TIMER, SAVE_TIMER};
use crate::recording::Order;
use crate::storage;

impl App {
    pub(super) fn save_config(&mut self) {
        let before = self.unsaved;
        self.unsaved = !self.save(&self.paths.config(), &self.config);
        self.tell_recording(Order::Paused(!self.config.record));
        if self.unsaved {
            unsafe {
                SetTimer(Some(self.hwnd), SAVE_TIMER, 30_000, None);
            }
        }
        if self.unsaved != before {
            self.redraw();
        }
    }

    /// If it does not work, the next change saves them.
    pub(super) fn save_searches(&mut self) {
        self.save(&self.paths.searches(), &self.searches);
    }

    pub(super) fn save_entries(&mut self) {
        let failed = !self.save(&self.paths.launcher(), &self.launch.launcher);
        self.entries_due = failed;
        if failed {
            self.save_entries_in(30_000);
        }
        if self.entries_unsaved != failed {
            self.entries_unsaved = failed;
            self.redraw();
        }
    }

    pub(super) fn save_workspaces(&mut self) {
        let failed = !self.save(&self.paths.workspaces(), &self.launch.workspaces);
        if failed {
            self.save_entries_in(30_000);
        }
        if self.workspaces_unsaved != failed {
            self.workspaces_unsaved = failed;
            self.redraw();
        }
    }

    pub(super) fn save_entries_in(&self, ms: u32) {
        unsafe {
            SetTimer(Some(self.hwnd), ENTRIES_TIMER, ms, None);
        }
    }

    /// What has not been saved yet, because the last attempt has failed or the program is about to end.
    pub(super) fn save_entries_now(&mut self) {
        if self.entries_due {
            self.save_entries();
        }
        if self.workspaces_unsaved {
            self.save_workspaces();
        }
    }

    /// Returns whether that worked.
    pub(super) fn save(&self, file: &Path, value: &impl Serialize) -> bool {
        if self.demo {
            return true;
        }
        let saved = serde_json::to_vec_pretty(value)
            .map_err(std::io::Error::from)
            .and_then(|bytes| storage::write_atomic(file, &bytes));
        if let Err(error) = &saved {
            storage::log(&self.paths, &format!("saving {} failed: {error}", file.display()));
        }
        saved.is_ok()
    }

    pub(super) fn save_position(&mut self) {
        if self.full.is_some() {
            return;
        }
        let mut r = RECT::default();
        unsafe {
            if IsZoomed(self.hwnd).as_bool() || IsIconic(self.hwnd).as_bool() {
                return;
            }
            if GetWindowRect(self.hwnd, &mut r).is_err() {
                return;
            }
        }
        let position = Some([r.left, r.top, r.right - r.left, r.bottom - r.top]);
        if self.config.window != position {
            self.config.window = position;
            self.save_config();
        }
    }
}
