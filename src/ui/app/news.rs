//! The answers from the background.

use windows::Win32::UI::WindowsAndMessaging::*;

use super::{App, Page};
use crate::finder::{Answer, Order};
use crate::history::path_key;
use crate::restore::{Row, Status, should_popup};
use crate::snapshot::SessionKey;
use crate::terminal::LaunchError;
use crate::text::Text;
use crate::ui::find_page::Said;
use crate::ui::launch_page::At;
use crate::ui::page::PushStatus;
use crate::ui::panel;
use crate::ui::worker::{Listing, News};
use crate::win::{embed, presence, session, time};
use crate::{names, notify, storage, text};

impl App {
    /// Whether to show the restore page now, given what could be restored.
    fn is_popup_due(&mut self, rows: &[Row]) -> bool {
        if !self.popup_waiting {
            return false;
        }
        let locked = session::is_locked();
        // after unlocking there will be another chance
        self.popup_waiting = locked;
        let last = storage::load_or_default::<Option<SessionKey>>(&self.paths.popup()).value;
        let already_shown = match (&last, &self.session) {
            (Some(last), Some(session)) => last.is_same(session),
            _ => false,
        };
        let has_rows = rows.iter().any(|row| row.status == Status::Pending);
        let due = should_popup(true, self.config.popup_after_login, locked, already_shown, has_rows);
        if due {
            self.save(&self.paths.popup(), &self.session);
        }
        due
    }

    /// Files are looked for in these first.
    fn learn_projects(&mut self, listing: &Listing) {
        const MOST: usize = 200;
        let mut dirs: Vec<_> = listing.entries.iter().collect();
        dirs.sort_by_key(|entry| std::cmp::Reverse(entry.last_used_ms));
        let favorites = self.config.favorites.iter();
        let recent = dirs.into_iter().take(MOST).map(|entry| &entry.path);
        self.projects = favorites.chain(recent).cloned().collect();
        self.tell_finder(Order::Projects(self.projects.clone()));
    }

    /// Returns whether the restore page should come up by itself.
    pub(super) fn receive(&mut self) -> bool {
        let visible = unsafe { IsWindowVisible(self.hwnd) }.as_bool();
        let mut popup = false;
        while let Ok(news) = self.inbox.try_recv() {
            match news {
                News::Listing(listing) if listing.round == self.round => {
                    self.found = listing.found.clone();
                    self.history = listing.files.clone();
                    self.learn_projects(&listing);
                    self.recent.load(*listing, &self.config);
                }
                News::Listing(_) => {}
                News::Checked(key, check) => self.recent.set_state(key, check, &self.config),
                News::Opened(opening) => {
                    self.recent.opening_done(&opening.asked);
                    self.recent.message = None;
                    // whoever has cancelled something knows
                    if let Some(error) = opening.error.filter(|error| *error != LaunchError::Cancelled) {
                        self.complain(text::launch_error(self.lang, &error, &opening.terminal));
                    }
                    if !opening.dirs.is_empty() {
                        let now = time::now_ms();
                        self.recent.uncheck(&opening.dirs);
                        self.opened.times.extend(opening.dirs.into_iter().map(|dir| (dir, now)));
                        self.save(&self.paths.opened(), &self.opened);
                        self.reload();
                    }
                }
                News::Plan(plan) if plan.round == self.plan_round => {
                    self.planning = false;
                    popup = self.is_popup_due(&plan.rows) && !visible;
                    if !self.restore.is_running() {
                        self.restore.load(plan);
                    }
                }
                News::Overview { inside, tiles, webs } => {
                    self.looking = false;
                    self.overview.load_webs(webs, &self.sessions, &self.config);
                    if inside != embed::guests() {
                        self.look_for_terminals();
                    } else if let Some(tiles) = tiles {
                        self.overview.load(tiles, &self.config);
                        self.mark_open();
                    }
                    if let Some(id) = embed::focused() {
                        self.overview.select(id);
                    }
                }
                News::Sessions(sessions) => {
                    if names::follow(&mut self.config.session_names, &self.sessions, &sessions) {
                        self.save_config();
                    }
                    let before = std::mem::replace(&mut self.sessions, sessions);
                    self.knows_sessions = true;
                    self.mark_open();
                    if notify::has_news(&before, &self.sessions) {
                        self.look_for_terminals();
                    }
                }
                News::Launched(id, result) => {
                    let has_failed = !matches!(result, Ok(()) | Err(LaunchError::Cancelled));
                    if has_failed && self.launch.at == At::Panel {
                        // it says why
                        panel::stay();
                    }
                    if self.launch.launched(id, result, self.lang) && !self.entries_due {
                        // others often follow
                        self.entries_due = true;
                        self.save_entries_in(3_000);
                    }
                }
                News::Entries(entries, to) => {
                    self.launch.add(entries, to);
                    self.save_entries();
                    self.load_icons();
                    if self.page == Page::Find {
                        self.find.said = Some(Said::Text(Text::EntryAdded));
                    }
                }
                News::Icons(round, icons) => {
                    if round == self.icons_round && (visible || panel::is_on()) {
                        self.launch.set_icons(icons);
                    }
                }
                News::Desktop(desktop) => {
                    if desktop.round == self.desktop_round {
                        self.workspace.load(desktop);
                    }
                }
                News::WorkspaceProgress(id, done, all) => self.launch.opening = Some((id, done, all)),
                News::WorkspaceOpened(problems) => {
                    self.opening = None;
                    if !problems.is_empty() {
                        storage::log(&self.paths, &format!("{} items of a workspace failed", problems.len()));
                    }
                    let is_incomplete = self.launch.opened(&problems, &self.config.terminal, self.lang);
                    if is_incomplete && self.opens_at == At::Panel {
                        panel::stay();
                    }
                    if let Some((next, only_open)) = self.opens_next.take() {
                        self.open_workspace(next, only_open);
                    }
                }
                News::Isolation(isolation) => {
                    let before = self.isolated_accounts();
                    self.isolation = isolation;
                    self.watch_sessions();
                    // the list says which repositories are theirs
                    if visible && before != self.isolated_accounts() {
                        self.reload();
                    }
                }
                News::Isolating(work) => self.isolating = work,
                News::EnvironmentMade(account, dirs) => {
                    let choices = dirs.iter().map(|dir| (path_key(dir), account.clone()));
                    self.config.isolated.extend(choices);
                    self.save_config();
                    self.isolation_page.account = account;
                }
                News::EnvironmentGone(account) => {
                    self.config.isolated.retain(|_, other| *other != account);
                    self.save_config();
                }
                News::TakenOver => self.reload(),
                News::NotIsolated(trouble) => self.complain(text::trouble(self.lang, &trouble)),
                News::Browsers => {
                    if visible && self.page == Page::Overview {
                        self.look_for_terminals();
                    }
                }
                News::Pushed(about, outcome) => {
                    self.push = Some(outcome.map_or_else(PushStatus::Failed, |()| PushStatus::Sent));
                    if let Err(error) = outcome {
                        storage::log(&self.paths, &format!("a message to the phone failed: {error:?}"));
                        for (process, since_ms) in about.into_iter().filter(|_| error.may_pass()) {
                            self.notifier.push_failed(process, since_ms, presence::awake_ms());
                        }
                    }
                }
                News::Plan(_) => {}
                News::Progress(key, status) => self.restore.progress(&key, status),
                News::Restored => self.restore.finished(),
                News::Finding(Answer::State(index)) => self.index = index,
                News::Finding(Answer::Found(asker, found)) => self.found(asker, found),
                News::Finding(Answer::Exported(Ok(count))) => self.find.said = Some(Said::Exported(count)),
                News::Finding(Answer::Exported(Err(code))) => {
                    self.find.said = None;
                    self.complain(text::could_not_export(self.lang, code));
                }
                News::FileIcons(icons) => self.file_icons.load(icons),
                News::FilesOpened(paths, error) => {
                    paths.into_iter().for_each(|path| self.tell_finder(Order::Opened(path)));
                    if let Some((name, error)) = error {
                        self.complain(text::could_not_open(self.lang, &name, &error));
                    }
                }
                News::FilesDeleted(paths) => {
                    self.find.remove(&paths);
                    paths.into_iter().for_each(|path| self.tell_finder(Order::Moved(path, None)));
                }
                News::FileRenamed(from, to) => {
                    self.find.results.renamed(&from, &to);
                    self.tell_finder(Order::Moved(from, Some(to)));
                }
                News::FileNotChanged(name, code) => {
                    self.complain(text::could_not_change(self.lang, &name, code));
                }
                News::JournalsKept(Ok(())) => self.tell_finder(Order::Retry),
                News::JournalsKept(Err(code)) => {
                    self.complain(text::journal_not_kept(self.lang, code));
                }
                News::NotShown(error) => {
                    self.complain(text::launch_error(self.lang, &error, &self.config.terminal));
                }
            }
        }
        if !visible && !popup {
            self.forget_plan();
        }
        self.redraw();
        popup
    }
}
