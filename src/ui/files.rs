//! What can be done with files that were found: the menu, the keys, and what comes of it.

use std::path::{Path, PathBuf};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VIRTUAL_KEY, VK_A, VK_APPS, VK_C, VK_DELETE, VK_DOWN, VK_F2, VK_F5, VK_MENU, VK_RETURN, VK_T,
};

use super::dialog::Dialog;
use super::launch_page::{At, Destination};
use super::page::{Command, Context, Effect, Held, Prompt, held};
use super::popup::MenuItem;
use crate::query::hits::Row;
use crate::text::{self, Text, t};
use crate::win::files::are_together;

/// More are only opened at once after a question.
const MANY: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FileAction {
    Open,
    /// In File Explorer, in the folder it lies in.
    Reveal,
    /// Files stand for the folder they are in.
    Terminal,
    Copy,
    CopyPath,
    AddEntry,
    Rename,
    Delete,
    Properties,
    /// Everything that File Explorer offers.
    More,
    SelectAll,
    /// The menu with all of these.
    Menu,
    /// The list with other searches.
    Searches,
    /// Look through places without a journal again.
    Refresh,
}

use FileAction::*;

/// With the keys for each, in groups.
const MENU: [&[(FileAction, Text, &str)]; 4] = [
    &[
        (Open, Text::Open, "Enter"),
        (Reveal, Text::OpenPlace, "Ctrl+Enter"),
        (Terminal, Text::OpenInTerminal, "Ctrl+T"),
    ],
    &[
        (Copy, Text::Copy, "Ctrl+C"),
        (CopyPath, Text::CopyPath, "Ctrl+Shift+C"),
        (AddEntry, Text::AddToLaunchPage, ""),
    ],
    &[
        (Rename, Text::Rename, "F2"),
        (Delete, Text::Delete, "Delete"),
        (Properties, Text::Properties, "Alt+Enter"),
    ],
    &[(More, Text::MoreOptions, "")],
];

/// Those that make sense for these files, and whether each begins a new group.
fn actions(rows: &[Row]) -> impl Iterator<Item = (FileAction, Text, &'static str, bool)> + use<> {
    let is_one = rows.len() == 1;
    // File Explorer has no menu for files from several folders
    let are_together = are_together(rows.iter().map(|row| row.path.as_path()));
    MENU.iter().enumerate().flat_map(move |(group, actions)| {
        let useful = actions.iter().filter(move |(action, ..)| match action {
            Rename => is_one,
            More => are_together,
            _ => true,
        });
        useful.enumerate().map(move |(i, (action, text, keys))| (*action, *text, *keys, group > 0 && i == 0))
    })
}

pub fn menu(cx: &Context, rows: &[Row]) -> Vec<MenuItem> {
    let item = |(_, text, keys, is_first)| {
        let item = MenuItem::new(t(cx.lang, text), false).with_keys(keys);
        if is_first { item.below_a_line() } else { item }
    };
    actions(rows).map(item).collect()
}

/// What was chosen in this menu.
pub fn chosen(index: usize, rows: &[Row]) -> Option<FileAction> {
    actions(rows).nth(index).map(|(action, ..)| action)
}

/// What the user wants with a key that has just been pressed. Enter is for the list.
pub fn pressed(key: VIRTUAL_KEY) -> Option<FileAction> {
    action_of(key, held(), unsafe { GetKeyState(VK_MENU.0.into()) } < 0)
}

fn action_of(key: VIRTUAL_KEY, held: Held, alt: bool) -> Option<FileAction> {
    match (key, held.ctrl, held.shift, alt) {
        (VK_RETURN, false, false, true) => Some(Properties),
        (VK_T, true, false, false) => Some(Terminal),
        (VK_C, true, false, false) => Some(Copy),
        (VK_C, true, true, false) => Some(CopyPath),
        (VK_A, true, false, false) => Some(SelectAll),
        (VK_F2, false, false, false) => Some(Rename),
        (VK_DELETE, false, false, false) => Some(Delete),
        (VK_APPS, ..) => Some(Menu),
        (VK_DOWN, false, false, true) => Some(Searches),
        (VK_F5, false, false, false) => Some(Refresh),
        _ => None,
    }
}

/// `is_sure`: the user has been asked already.
pub fn act(action: FileAction, rows: &[Row], is_sure: bool, cx: &Context) -> Effect {
    let paths: Vec<PathBuf> = rows.iter().map(|row| row.path.clone()).collect();
    let [first, others @ ..] = paths.as_slice() else { return Effect::Redraw };
    let is_many = !is_sure && paths.len() > MANY;
    Effect::Run(match action {
        Open if is_many => ask(Prompt::OpenMany, text::open_many(cx.lang, paths.len()), Text::Open, cx),
        Open => Command::OpenFiles(paths),
        Reveal => Command::Reveal(first.clone()),
        Terminal => {
            let mut dirs: Vec<PathBuf> = vec![];
            for row in rows {
                let dir = if row.is_dir { &row.path } else { row.path.parent().unwrap_or(&row.path) };
                if !dirs.iter().any(|other| other == dir) {
                    dirs.push(dir.to_path_buf());
                }
            }
            if !is_sure && dirs.len() > MANY {
                let title = text::open_many(cx.lang, dirs.len());
                return Effect::Run(ask(Prompt::TerminalMany, title, Text::Open, cx));
            }
            Command::Open { dirs, terminal: cx.config.terminal.clone(), mode: cx.config.open_mode }
        }
        Copy => Command::CopyFiles(paths),
        CopyPath => {
            let lines: Vec<_> = paths.iter().map(|path| path.to_string_lossy()).collect();
            Command::Copy(lines.join("\r\n"))
        }
        AddEntry => Command::AddEntries(paths, Destination { at: At::Window, group: 0, before: None }),
        Rename if others.is_empty() => {
            let name = name_of(first);
            let stem = if rows[0].is_dir { None } else { first.file_stem() };
            let stem = stem.map_or(name.len(), |stem| stem.to_string_lossy().len());
            let dialog = Dialog {
                title: t(cx.lang, Text::Rename).into(),
                input_end: name.get(stem..).map_or(0, |end| end.encode_utf16().count()),
                input: Some(name),
                ok: t(cx.lang, Text::Ok).into(),
                cancel: Some(t(cx.lang, Text::Cancel).into()),
                ..Dialog::default()
            };
            Command::Ask { prompt: Prompt::FileName, dialog }
        }
        // one that goes into the recycle bin by mistake is easy to find there
        Delete if !is_sure && !others.is_empty() => {
            ask(Prompt::DeleteMany, text::delete_many(cx.lang, paths.len()), Text::Delete, cx)
        }
        Delete => Command::DeleteFiles(paths),
        Properties => Command::ShellMenu(false, paths),
        More => Command::ShellMenu(true, paths),
        Rename | SelectAll | Menu | Searches | Refresh => return Effect::Redraw,
    })
}

fn ask(prompt: Prompt, title: String, ok: Text, cx: &Context) -> Command {
    let dialog = Dialog {
        title,
        ok: t(cx.lang, ok).into(),
        cancel: Some(t(cx.lang, Text::Cancel).into()),
        ..Dialog::default()
    };
    Command::Ask { prompt, dialog }
}

pub fn name_of(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

/// What a file is to be called after the user has typed this. Nothing if it stays as it is.
pub fn new_name(typed: &str, before: &Path) -> Result<Option<String>, Text> {
    // Windows leaves these out at the end
    let name = typed.trim_start().trim_end_matches([' ', '.']);
    if name.is_empty() || name == name_of(before) {
        return Ok(None);
    }
    if name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) || name.chars().any(char::is_control) {
        return Err(Text::BadFileName);
    }
    Ok(Some(name.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_has_to_be_one_that_windows_allows() {
        let new = |typed: &str| new_name(typed, Path::new(r"E:\订单\a.txt"));
        assert_eq!(new(" b.txt "), Ok(Some("b.txt".into())));
        assert_eq!(new("A.txt"), Ok(Some("A.txt".into())));
        assert_eq!(new("新 名称. ."), Ok(Some("新 名称".into())));
        for same in ["", "  ", "..", "a.txt", " a.txt. "] {
            assert_eq!(new(same), Ok(None), "{same}");
        }
        for bad in [r"..\b", "a/b", "c:d", "a*", "a?", "\"a", "<a", "a>", "a|b", "a\tb"] {
            assert_eq!(new(bad), Err(Text::BadFileName), "{bad}");
        }
    }

    #[test]
    fn the_menu_and_what_was_chosen_in_it_agree() {
        let row = |path: &str| Row {
            path: path.into(),
            name: String::new(),
            is_dir: false,
            size: Some(0),
            time: 0,
            marks: vec![],
            is_offline: false,
            line: None,
        };
        let [one, two, other] = [r"E:\a\1", r"E:\a\2", r"E:\b\1"].map(row);
        let has = |rows: &[Row], wanted| actions(rows).any(|(action, ..)| action == wanted);
        for (rows, can_rename, has_more) in [
            (vec![one.clone()], true, true),
            (vec![one.clone(), two.clone()], false, true),
            (vec![one, two, other], false, false),
        ] {
            assert_eq!((has(&rows, Rename), has(&rows, More)), (can_rename, has_more));
            let all: Vec<_> = actions(&rows).collect();
            assert!(all.len() <= 12, "the menu would have to scroll");
            for (i, (action, ..)) in all.iter().enumerate() {
                assert_eq!(chosen(i, &rows), Some(*action));
            }
            assert_eq!(chosen(all.len(), &rows), None);
            assert_eq!(all.iter().filter(|(.., is_first)| *is_first).count(), if has_more { 3 } else { 2 });
        }
    }

    #[test]
    fn every_key_in_the_menu_does_what_it_says() {
        let held = |ctrl, shift| Held { ctrl, shift };
        assert_eq!(action_of(VK_C, held(true, true), false), Some(CopyPath));
        assert_eq!(action_of(VK_C, held(true, false), false), Some(Copy));
        assert_eq!(action_of(VK_C, held(false, false), false), None);
        assert_eq!(action_of(VK_RETURN, held(false, false), true), Some(Properties));
        assert_eq!(action_of(VK_RETURN, held(false, false), false), None);
        // that would be for good in File Explorer
        assert_eq!(action_of(VK_DELETE, held(false, true), false), None);
    }
}
