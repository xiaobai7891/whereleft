//! Every word the user sees, in Chinese and English.

use windows::Win32::Globalization::GetUserDefaultUILanguage;

use crate::config::LangChoice;
use crate::listing::When;
use crate::terminal::{LaunchError, OpenMode, Terminal};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lang {
    Zh,
    En,
}

impl Lang {
    pub fn pick(choice: LangChoice) -> Self {
        const CHINESE: u16 = 0x04;
        match choice {
            LangChoice::Zh => Self::Zh,
            LangChoice::En => Self::En,
            // the low 10 bits are the language without its region
            LangChoice::System if unsafe { GetUserDefaultUILanguage() } & 0x3ff == CHINESE => Self::Zh,
            LangChoice::System => Self::En,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Text {
    Recent,
    Restore,
    Settings,
    Search,
    Last20,
    All,
    Name,
    Path,
    LastUsed,
    Offline,
    NoAccess,
    NothingYet,
    NoMatch,
    AddFolder,
    OpenTerminal,
    NewWindow,
    NewTab,
    OpenWith,
    ShowInExplorer,
    CopyPath,
    HideFromList,
    SettingsLost,
    Open,
    PauseRecording,
    Quit,
    Ok,
    Cancel,
    Yes,
    NotNow,
    Terminal,
    DefaultTerminal,
    Profile,
    DefaultProfile,
    ProfileGone,
    OpenIn,
    Custom,
    Program,
    Arguments,
    DirPlaceholder,
    Startup,
    Autostart,
    PopupAfterLogin,
    General,
    Theme,
    Language,
    System,
    Light,
    Dark,
    Chinese,
    English,
    Data,
    Record,
    FolderSources,
    AlwaysOffered,
    Manage,
    HistoryFiles,
    AddedFolders,
    HiddenFolders,
    Remove,
    ShowAgain,
    AddHistory,
    AddProgram,
    NothingAdded,
    AskAutostart,
    AskAutostartWhy,
    SavedRecords,
    Clear,
    AskClear,
    AskClearWhy,
}

pub fn t(lang: Lang, text: Text) -> &'static str {
    let (zh, en) = match text {
        Text::Recent => ("最近目录", "Recent folders"),
        Text::Restore => ("开机还原", "Restore"),
        Text::Settings => ("设置", "Settings"),
        Text::Search => ("搜索", "Search"),
        Text::Last20 => ("最近 20 个", "Last 20"),
        Text::All => ("全部", "All"),
        Text::Name => ("名称", "Name"),
        Text::Path => ("路径", "Path"),
        Text::LastUsed => ("最后使用", "Last used"),
        Text::Offline => ("离线", "Offline"),
        Text::NoAccess => ("无权限", "No access"),
        Text::NothingYet => ("还没有记录", "Nothing here yet"),
        Text::NoMatch => ("没有匹配的目录", "No matching folders"),
        Text::AddFolder => ("添加目录", "Add folder"),
        Text::OpenTerminal => ("打开终端", "Open terminal"),
        Text::NewWindow => ("新窗口", "New window"),
        Text::NewTab => ("新标签页", "New tab"),
        Text::OpenWith => ("用其他终端打开", "Open with another terminal"),
        Text::ShowInExplorer => ("在资源管理器中打开", "Show in File Explorer"),
        Text::CopyPath => ("复制路径", "Copy path"),
        Text::HideFromList => ("从列表隐藏", "Hide from list"),
        Text::SettingsLost => (
            "设置文件已损坏，已改名备份并恢复默认设置",
            "The settings were damaged: a copy was kept and defaults restored",
        ),
        Text::Open => ("打开", "Open"),
        Text::PauseRecording => ("暂停记录", "Pause recording"),
        Text::Quit => ("退出", "Quit"),
        Text::Ok => ("确定", "OK"),
        Text::Cancel => ("取消", "Cancel"),
        Text::Yes => ("是", "Yes"),
        Text::NotNow => ("暂不", "Not now"),
        Text::Terminal => ("终端", "Terminal"),
        Text::DefaultTerminal => ("默认终端", "Default terminal"),
        Text::Profile => ("配置文件", "Profile"),
        Text::DefaultProfile => ("默认配置文件", "Default profile"),
        Text::ProfileGone => ("已删除，请重选", "Deleted, choose again"),
        Text::OpenIn => ("打开方式", "Open in"),
        Text::Custom => ("自定义…", "Custom…"),
        Text::Program => ("程序", "Program"),
        Text::Arguments => ("启动参数", "Arguments"),
        Text::DirPlaceholder => ("用 {dir} 代表目录", "Use {dir} for the folder"),
        Text::Startup => ("开机", "Startup"),
        Text::Autostart => ("开机自动启动", "Start with Windows"),
        Text::PopupAfterLogin => ("登录后弹出还原窗口", "Offer to restore after signing in"),
        Text::General => ("通用", "General"),
        Text::Theme => ("主题", "Theme"),
        Text::Language => ("语言", "Language"),
        Text::System => ("跟随系统", "Same as Windows"),
        Text::Light => ("浅色", "Light"),
        Text::Dark => ("深色", "Dark"),
        Text::Chinese => ("中文", "中文"),
        Text::English => ("English", "English"),
        Text::Data => ("数据", "Data"),
        Text::Record => ("记录打开的程序", "Remember open programs"),
        Text::FolderSources => ("目录来源", "Folder sources"),
        Text::AlwaysOffered => ("始终列出的程序", "Always listed programs"),
        Text::Manage => ("管理", "Manage"),
        Text::HistoryFiles => ("历史文件", "History files"),
        Text::AddedFolders => ("手动添加的目录", "Folders added by hand"),
        Text::HiddenFolders => ("已隐藏的目录", "Hidden folders"),
        Text::Remove => ("移除", "Remove"),
        Text::ShowAgain => ("恢复显示", "Show again"),
        Text::AddHistory => ("添加历史文件", "Add history file"),
        Text::AddProgram => ("添加程序", "Add program"),
        Text::NothingAdded => ("还没有添加", "Nothing added yet"),
        Text::AskAutostart => ("开机时自动启动 kj？", "Start kj with Windows?"),
        Text::AskAutostartWhy => (
            "kj 在后台运行时才能记住关机前打开的程序",
            "Only while running can it remember what was open before a shutdown",
        ),
        Text::SavedRecords => ("已保存的记录", "Saved records"),
        Text::Clear => ("清空", "Clear"),
        Text::AskClear => ("清空已保存的记录？", "Clear the saved records?"),
        Text::AskClearWhy => (
            "之前登录时打开的程序将无法再还原",
            "What was open in earlier sessions can then no longer be restored",
        ),
    };
    match lang {
        Lang::Zh => zh,
        Lang::En => en,
    }
}

/// "Open terminal (2)"; without the number when there is nothing to count.
pub fn counted(lang: Lang, text: Text, count: usize) -> String {
    if count == 0 { t(lang, text).to_string() } else { format!("{} ({count})", t(lang, text)) }
}

pub fn when(lang: Lang, when: When) -> String {
    match (lang, when) {
        (Lang::Zh, When::JustNow) => "刚刚".into(),
        (Lang::En, When::JustNow) => "Just now".into(),
        (Lang::Zh, When::MinutesAgo(n)) => format!("{n} 分钟前"),
        (Lang::En, When::MinutesAgo(n)) => format!("{n} min ago"),
        (Lang::Zh, When::Today(h, m)) => format!("今天 {h:02}:{m:02}"),
        (Lang::En, When::Today(h, m)) => format!("Today {h:02}:{m:02}"),
        (Lang::Zh, When::Yesterday(h, m)) => format!("昨天 {h:02}:{m:02}"),
        (Lang::En, When::Yesterday(h, m)) => format!("Yesterday {h:02}:{m:02}"),
        (_, When::Date { month, day, hour, minute }) => format!("{month:02}-{day:02} {hour:02}:{minute:02}"),
        (_, When::FullDate { year, month, day }) => format!("{year}-{month:02}-{day:02}"),
    }
}

pub fn terminal(terminal: &Terminal) -> String {
    match terminal {
        Terminal::WindowsTerminal { .. } => "Windows Terminal".into(),
        Terminal::Pwsh => "PowerShell 7".into(),
        Terminal::WindowsPowerShell => "Windows PowerShell".into(),
        Terminal::Cmd => "cmd".into(),
        Terminal::GitBash => "Git Bash".into(),
        Terminal::Custom { program, .. } => {
            program.file_stem().map_or_else(String::new, |name| name.to_string_lossy().into_owned())
        }
    }
}

/// The terminal together with how it opens, where there is a choice.
pub fn terminal_and_mode(lang: Lang, chosen: &Terminal, mode: OpenMode) -> String {
    let name = terminal(chosen);
    match (chosen, mode) {
        (Terminal::WindowsTerminal { .. }, OpenMode::NewWindow) => {
            format!("{name} · {}", t(lang, Text::NewWindow))
        }
        (Terminal::WindowsTerminal { .. }, OpenMode::NewTab) => format!("{name} · {}", t(lang, Text::NewTab)),
        _ => name,
    }
}

pub fn launch_error(lang: Lang, error: &LaunchError, chosen: &Terminal) -> String {
    let name = terminal(chosen);
    match (lang, error) {
        (Lang::Zh, LaunchError::TerminalMissing) => format!("没有找到 {name}，请换一个终端"),
        (Lang::En, LaunchError::TerminalMissing) => format!("{name} was not found, choose another terminal"),
        (Lang::Zh, LaunchError::ProfileMissing) => format!("{name} 的配置文件已被删除，请在设置里重选"),
        (Lang::En, LaunchError::ProfileMissing) => {
            format!("The {name} profile no longer exists, choose another in Settings")
        }
        (Lang::Zh, LaunchError::DirMissing(dir)) => format!("无法进入 {}", dir.display()),
        (Lang::En, LaunchError::DirMissing(dir)) => format!("Cannot open {}", dir.display()),
        (Lang::Zh, LaunchError::Cancelled) => "已取消".into(),
        (Lang::En, LaunchError::Cancelled) => "Cancelled".into(),
        (Lang::Zh, LaunchError::Os(code)) => format!("启动失败：{}", os_message(*code)),
        (Lang::En, LaunchError::Os(code)) => format!("Could not start: {}", os_message(*code)),
    }
}

fn os_message(code: u32) -> String {
    std::io::Error::from_raw_os_error(code as i32).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_padded_and_short() {
        assert_eq!(when(Lang::Zh, When::MinutesAgo(5)), "5 分钟前");
        assert_eq!(when(Lang::Zh, When::Today(9, 5)), "今天 09:05");
        assert_eq!(when(Lang::En, When::Yesterday(23, 9)), "Yesterday 23:09");
        assert_eq!(when(Lang::Zh, When::Date { month: 2, day: 3, hour: 4, minute: 5 }), "02-03 04:05");
        assert_eq!(when(Lang::En, When::FullDate { year: 2025, month: 2, day: 3 }), "2025-02-03");
    }

    #[test]
    fn button_shows_a_number_only_when_something_is_ticked() {
        assert_eq!(counted(Lang::Zh, Text::OpenTerminal, 0), "打开终端");
        assert_eq!(counted(Lang::Zh, Text::OpenTerminal, 3), "打开终端 (3)");
    }

    #[test]
    fn only_windows_terminal_has_a_mode() {
        let wt = Terminal::WindowsTerminal { profile: None };
        assert_eq!(terminal_and_mode(Lang::Zh, &wt, OpenMode::NewTab), "Windows Terminal · 新标签页");
        assert_eq!(terminal_and_mode(Lang::Zh, &Terminal::Cmd, OpenMode::NewTab), "cmd");
        let custom = Terminal::Custom { program: r"C:\x\wezterm-gui.exe".into(), args: vec![] };
        assert_eq!(terminal(&custom), "wezterm-gui");
    }

    #[test]
    fn errors_name_what_is_missing() {
        let wt = Terminal::WindowsTerminal { profile: None };
        assert!(launch_error(Lang::Zh, &LaunchError::TerminalMissing, &wt).contains("Windows Terminal"));
        let gone = LaunchError::DirMissing(r"E:\work\订单系统".into());
        assert!(launch_error(Lang::En, &gone, &wt).contains(r"E:\work\订单系统"));
    }
}
