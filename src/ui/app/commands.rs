//! What pages ask for and what is chosen in the tray.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::full::toggle_full;
use super::quick_window::search_for;
use super::reminders::remind;
use super::{
    App, Page, act_in, alone, ask, fill_search, focus, go_to, go_to_session, place_note, show, switch_to,
    with,
};
use crate::export::Format;
use crate::finder;
use crate::hiding::Order as BrowserOrder;
use crate::isolating::Work;
use crate::overview::grid;
use crate::query::plan::is_about_content;
use crate::recording::Order;
use crate::text::{self, Text, t};
use crate::ui::dialog::Dialog;
use crate::ui::find_page::Said;
use crate::ui::page::{Command, MenuId, Pick};
use crate::ui::popup::show_menu;
use crate::ui::system::{scale_of, screen};
use crate::ui::tray::{self, TrayCommand};
use crate::ui::workspace_page::WorkspacePage;
use crate::ui::{note, panel, search, worker};
use crate::win::{autostart, clipboard, embed, files, pick, window};

/// Windows Terminal does not get any narrower.
const NARROWEST: f32 = 480.0;
const MUTED_FOR: Duration = Duration::from_secs(3_600);

pub(super) fn run_command(hwnd: HWND, command: Command) {
    // a notification or the tray can lead to another page while a question is open
    let Some(asking) = with(|app| if panel::is(hwnd) { Page::Launch } else { app.page }) else { return };
    if matches!(command, Command::OpenFiles(_) | Command::Reveal(_) | Command::CopyFiles(_)) {
        with(App::remember_search);
    }
    match command {
        Command::Menu { id, anchor, items } => {
            let Some((theme, fonts)) = with(|app| (app.theme, app.fonts.clone())) else { return };
            // the keys meant for the menu must not reach a terminal
            let in_terminal = embed::focused().is_some();
            if in_terminal {
                unsafe {
                    let _ = SetFocus(Some(hwnd));
                }
            }
            let chosen = show_menu(hwnd, anchor, items, theme, &fonts);
            if in_terminal {
                focus(hwnd);
            }
            if let Some(index) = chosen {
                act_in(hwnd, |app| match id {
                    MenuId::Rail(page) => app.chosen_on_rail(page, index),
                    _ => app.on_page(asking, |page, _, cx| page.chosen(id, index, cx)),
                });
            }
        }
        Command::Open { dirs, terminal, mode } => {
            with(|app| match app.chosen_environments() {
                Some(isolation) => worker::open(app.mailbox.clone(), isolation, terminal, mode, dirs),
                None => app.recent.opening_done(&dirs),
            });
        }
        Command::OpenFiles(_)
        | Command::CopyFiles(_)
        | Command::DeleteFiles(_)
        | Command::RenameFile(..)
        | Command::ShellMenu(..)
        | Command::DragFiles(_)
        | Command::Export(_)
        | Command::KeepJournals(_)
            if with(|app| app.demo) == Some(true) => {}
        Command::OpenFiles(paths) => {
            with(|app| worker::open_files(app.mailbox.clone(), paths));
        }
        Command::CopyFiles(paths) => {
            if let Err(error) = clipboard::copy_files(hwnd, &paths) {
                with(|app| app.complain(error.message()));
            }
        }
        Command::DeleteFiles(paths) => {
            with(|app| worker::delete_files(app.mailbox.clone(), paths));
        }
        Command::RenameFile(path, name) => {
            with(|app| worker::rename_file(app.mailbox.clone(), path, name));
        }
        Command::ShellMenu(is_menu, paths) => {
            with(|app| worker::show_shell_menu(app.mailbox.clone(), is_menu, paths));
        }
        Command::DragFiles(paths) => {
            unsafe {
                let _ = ReleaseCapture();
            }
            // whoever drops them nowhere does not have to be told
            let _ = files::drag(hwnd, &paths);
        }
        Command::KeepJournals(letters) => {
            with(|app| worker::keep_journals(app.mailbox.clone(), letters));
        }
        Command::Find(order) => {
            with(|app| app.tell_finder(order));
        }
        Command::FindTyped(order) => {
            fill_search();
            if let Some(search) = with(|app| {
                app.tell_finder(order);
                app.search
            }) {
                search::set_typing(search, true);
            }
        }
        Command::Export(query) => {
            let Some((name, lang)) = with(|app| (t(app.lang, Text::SearchResults), app.lang)) else { return };
            let Some(file) = alone(hwnd, || pick::save(hwnd, name, &["csv", "txt"])) else { return };
            let is_text = file.extension().is_some_and(|end| end.eq_ignore_ascii_case("txt"));
            let lines = is_about_content(&query.text).then(|| text::line_titles(lang));
            let format = if is_text { Format::Text } else { Format::Csv(text::column_titles(lang), lines) };
            with(|app| {
                app.find.said = Some(Said::Text(Text::Exporting));
                app.tell_finder(finder::Order::Export(query, format, file));
                app.redraw();
            });
        }
        Command::SavedSearches => {
            with(|app| app.settings.show_searches());
            switch_to(Page::Settings);
        }
        Command::SearchFor(text) => search_for(hwnd, text),
        Command::ShowFolder(dir) => {
            with(|app| worker::show_folder(app.mailbox.clone(), dir));
        }
        Command::Reveal(path) => {
            with(|app| worker::reveal(app.mailbox.clone(), path));
        }
        Command::AddEntries(paths, to) => {
            with(|app| worker::add_entries(app.mailbox.clone(), paths, to));
        }
        Command::Launch(entry, as_admin) => {
            with(|app| {
                if !app.demo {
                    worker::launch(app.mailbox.clone(), entry, as_admin);
                }
            });
        }
        Command::Copy(text) => {
            if let Err(error) = clipboard::copy(hwnd, &text) {
                with(|app| app.complain(error.message()));
            }
        }
        Command::Go(page) => {
            if page == Page::Settings {
                with(|app| app.settings.enter());
            }
            switch_to(page);
        }
        Command::TestPush => {
            with(|app| {
                if !app.demo {
                    app.push(t(app.lang, Text::TestText).to_string(), vec![]);
                    app.redraw();
                }
            });
        }
        Command::ReminderSettings => {
            with(|app| app.settings.show_reminders());
            switch_to(Page::Settings);
        }
        Command::SidebarSettings => {
            with(|app| app.settings.show_rail());
            switch_to(Page::Settings);
        }
        Command::SwitchTo(id) => {
            let is_on_display = with(|app| app.page) == Some(Page::Overview);
            if is_on_display && embed::guests().contains(&id) { embed::focus(id) } else { go_to(hwnd, id) }
        }
        Command::ShowBrowser(proc, id) => {
            with(|app| app.tell_hiding(BrowserOrder::Show(proc, id)));
        }
        Command::HideBrowser(proc) => {
            with(|app| app.tell_hiding(BrowserOrder::Hide(proc)));
        }
        Command::Arrange(mut ids) => {
            ids.retain(|id| window::can_be_placed(*id));
            if let Some((screen, _)) = screen(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }) {
                let cells = grid(ids.len(), screen.work, (NARROWEST * scale_of(hwnd)) as i32);
                worker::arrange(ids.into_iter().zip(cells).collect());
            }
        }
        Command::ToggleFull => toggle_full(hwnd),
        Command::EditNote(key) => {
            let Some((note, text)) =
                with(|app| (app.note, app.config.notes.get(&key).cloned().unwrap_or_default()))
            else {
                return;
            };
            note::set_text(note, &text);
            with(|app| {
                let f = app.frame();
                app.recent.start_note(&key, &f);
                app.redraw();
            });
            place_note();
            if with(|app| app.recent.is_editing()) == Some(true) {
                note::show(note);
            }
        }
        Command::OpenWorkspace(id, only_open) => {
            with(|app| {
                app.opens_at = app.launch.at;
                app.open_workspace(id, only_open);
            });
        }
        Command::NewWorkspace => {
            let Some(name) = with(|app| {
                let name = app.launch.workspaces.free_name(t(app.lang, Text::Workspace));
                app.workspace = WorkspacePage::new(name.clone());
                name
            }) else {
                return;
            };
            switch_to(Page::Workspace);
            edit_name(&name);
        }
        Command::EditWorkspace(id, to_desktop) => {
            let opened = with(|app| {
                let workspace = app.launch.workspaces.get(id)?.clone();
                let page = if to_desktop { WorkspacePage::update } else { WorkspacePage::edit };
                app.workspace = page(workspace);
                Some(app.hwnd)
            });
            if let Some(window) = opened.flatten() {
                switch_to(Page::Workspace);
                if window != hwnd {
                    // the panel is too small for that
                    show(window);
                }
            }
        }
        Command::EditName(name) => edit_name(&name),
        Command::SaveWorkspace(replaces, name, windows) => {
            with(|app| app.put_workspace(replaces, name, windows));
            switch_to(Page::Launch);
        }
        Command::FocusSearch => {
            if let Some(search) = with(|app| app.search) {
                search::set_typing(search, true);
            }
        }
        Command::Pick(what) => {
            let pattern = match what {
                Pick::History => "*.jsonl",
                Pick::Sound => "*.wav",
                Pick::Entry { .. } => "*.exe;*.lnk;*.bat;*.cmd;*.com",
                Pick::NewPlace { .. } => "*.*",
                _ => "*.exe",
            };
            let picked =
                alone(hwnd, || if what.is_folder() { pick::folder(hwnd) } else { pick::file(hwnd, pattern) });
            match picked {
                Some(dir) if what == Pick::Folder => {
                    with(|app| app.add_folder(&dir));
                }
                Some(path) => {
                    act_in(hwnd, |app| app.on_page(asking, |page, _, cx| page.picked(what, path, cx)))
                }
                None => {}
            }
        }
        Command::Ask { prompt, dialog } => {
            let records_keys = dialog.records_keys;
            if records_keys {
                // or pressing the same ones again would open the window
                with(App::give_up_hotkey);
            }
            if let Some(answer) = ask(hwnd, dialog) {
                act_in(hwnd, |app| app.on_page(asking, |page, _, cx| page.answered(prompt, answer, cx)));
            }
            if records_keys {
                with(App::follow_hotkey);
            }
        }
        Command::StopSearching => {
            with(|app| {
                app.config.search.on = false;
                app.save_config();
                app.searches.forget();
                app.save_searches();
                app.follow_menu_entry();
                app.tell_finder(finder::Order::Remove);
                app.tell_search_settings();
                app.follow_hotkey();
                app.redraw();
            });
        }
        Command::ClearRecords => {
            with(|app| {
                app.tell_recording(Order::Clear);
                app.forget_plan();
            });
        }
        Command::Restore(rows) => {
            with(|app| {
                let Some(isolation) = app.chosen_environments() else { return app.restore.finished() };
                app.cancel = Arc::default();
                let (job, cancel) = (app.job.clone(), app.cancel.clone());
                worker::restore(app.mailbox.clone(), job, cancel, rows, app.config.clone(), isolation);
            });
        }
        Command::StopRestoring => {
            with(|app| app.cancel.store(true, Ordering::Relaxed));
        }
        Command::Isolate(order) => {
            with(|app| app.tell_isolator(order));
        }
        Command::StopIsolating => {
            with(|app| {
                if let Some(isolator) = &app.isolator {
                    isolator.stop();
                    app.isolating = Some(Work::TakingBack);
                }
            });
        }
        Command::LoadRecord => {
            with(App::plan);
        }
        Command::SetAutostart(on) => {
            let demo = with(|app| app.demo) == Some(true);
            let result = if demo { Ok(()) } else { autostart::set_enabled(on) };
            let Some(lang) = with(|app| {
                app.autostart = if demo { on } else { autostart::is_enabled() };
                app.redraw();
                app.lang
            }) else {
                return;
            };
            if let Err(error) = result {
                ask(
                    hwnd,
                    Dialog {
                        title: t(lang, Text::Autostart).into(),
                        text: vec![error.to_string()],
                        ok: t(lang, Text::Ok).into(),
                        ..Dialog::default()
                    },
                );
            }
        }
    }
}

/// Puts the text box on top of the name of the new workspace.
fn edit_name(name: &str) {
    let Some(note) = with(|app| {
        app.workspace.is_naming = true;
        app.redraw();
        app.note
    }) else {
        return;
    };
    note::set_text(note, name);
    place_note();
    note::show(note);
}

pub(super) fn tray_menu(hwnd: HWND) {
    let Some(status) = with(|app| app.tray_status()) else { return };
    match tray::menu(hwnd, status) {
        Some(TrayCommand::NextWaiting) => {
            if let Some(process) = with(|app| app.overview.visit_next(&app.sessions)).flatten() {
                go_to_session(hwnd, process);
            }
        }
        Some(TrayCommand::Mute) => {
            with(|app| app.muted_until = (!status.muted).then(|| Instant::now() + MUTED_FOR));
            remind(hwnd);
        }
        Some(TrayCommand::Open) => show(hwnd),
        Some(TrayCommand::Restore) => {
            switch_to(Page::Restore);
            show(hwnd);
        }
        Some(TrayCommand::Pause) => {
            with(|app| {
                app.config.record = !app.config.record;
                app.save_config();
                app.redraw();
            });
        }
        Some(TrayCommand::Quit) => {
            with(App::save_position);
            if embed::release_all() {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return;
            }
            // the ones left inside would be lost
            show(hwnd);
            ask(
                hwnd,
                Dialog {
                    title: t(status.lang, Text::CannotQuit).into(),
                    text: vec![t(status.lang, Text::NotResponding).into()],
                    ok: t(status.lang, Text::Ok).into(),
                    ..Dialog::default()
                },
            );
        }
        None => {}
    }
}
