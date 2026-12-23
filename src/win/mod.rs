//! Thin wrappers over Win32. No decisions are made here.

pub mod autostart;
pub mod clipboard;
pub mod instance;
pub mod launch;
pub mod pick;
pub mod process;
pub mod session;
pub mod shell;
pub mod time;
pub mod window;

use std::io;

use crate::capture::RawState;

/// Everything `capture::classify` needs. The calling thread needs COM.
pub fn capture() -> io::Result<RawState> {
    let window_pids = window::visible_window_pids();
    let procs = process::list_processes(&window_pids)?;
    Ok(RawState { window_pids, procs, folders: shell::open_folders() })
}
