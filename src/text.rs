//! Every word the user sees, in Chinese and English.

use std::path::Path;

use windows::Win32::Globalization::GetUserDefaultUILanguage;

use crate::capture::ItemKind;
use crate::config::LangChoice;
use crate::finder::Reading;
use crate::hotkey::Hotkey;
use crate::index::places::TARGET;
use crate::isolating::{Trouble, Work};
use crate::isolation::Refusal;
use crate::listing::When;
use crate::notify::Kind;
use crate::opening::Problem;
use crate::push::PushError;
use crate::query::parse;
use crate::restore::Status;
use crate::terminal::{LaunchError, OpenMode, Terminal};
use crate::workspace::{Place, Shape};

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
    NoIndex,
    IndexWhat,
    IndexWhere,
    IndexHowLong,
    BuildIndex,
    RebuildIndex,
    IndexCurrent,
    IndexOutdated,
    IndexCatchingUp,
    TryAgain,
    FindHint,
    FindMore,
    SyntaxHelp,
    Close,
    Conditions,
    LargerThan,
    ChangedToday,
    ChangedThisWeek,
    InContents,
    ByExtension,
    ByRegex,
    MatchCase,
    WholeWords,
    EmptyFolders,
    SameNames,
    SameNamesAndSizes,
    NoSearches,
    SaveSearch,
    OutsidePlaces,
    OutsidePlacesWhat,
    AddOutside,
    RefreshOutside,
    IsSearchedAlready,
    TooManyPlaces,
    ForgetOfflineWhat,
    LettersLost,
    Offline,
    InExplorer,
    SearchHere,
    SearchUsage,
    ExportResults,
    Exporting,
    SearchResults,
    AskSearchName,
    ManageSearches,
    ClearHistory,
    SearchHistory,
    SavedSearches,
    SavedSearchesWhat,
    NothingFound,
    ContentsWhere,
    ReadingFiles,
    ContentsInPage,
    RecentlyOpened,
    Size,
    Modified,
    Documents,
    Pictures,
    Videos,
    Audio,
    Archives,
    Everywhere,
    OpenPlace,
    OpenInTerminal,
    ShowInSearch,
    SearchFiles,
    QuickWindow,
    Hotkey,
    AskHotkey,
    HotkeyNeedsMore,
    HotkeyTaken,
    OtherPlaces,
    OtherPlacesWhat,
    SkippedFolders,
    SkippedFoldersWhat,
    AddName,
    AskPlaceName,
    ResetPlaces,
    FileIndex,
    AskStopSearching,
    AskStopSearchingWhat,
    TurnOff,
    Copy,
    AddToLaunchPage,
    Properties,
    MoreOptions,
    BadFileName,
    NameTaken,
    FilesCopied,
    PathCopied,
    Deleted,
    EntryAdded,
    Launch,
    RunAsAdmin,
    Panel,
    PanelDelay,
    EntriesLost,
    WorkspacesLost,
    IsolatedMark,
    NotIsolated,
    IsolatedFailed,
    IsolatedEnvironment,
    NoIsolation,
    Several,
    NewEnvironment,
    ManageEnvironments,
    EnvironmentGone,
    DefaultEnvironment,
    Isolated,
    OpenIsolated,
    Create,
    AskNewEnvironmentWhat,
    AskNewEnvironmentHow,
    RemoveEnvironment,
    AskRemoveEnvironmentWhat,
    AskRemoveEnvironmentThen,
    ShownAs,
    RealPath,
    ToolDirs,
    WritableDirs,
    UnreadableDirs,
    OpenProjects,
    Withdraw,
    Empty,
    NoEnvironments,
    ShowWindows,
    AskShowWindowsWhat,
    AskShowWindowsRisk,
    AskShowWindowsWhen,
    Allow,
    ForeignRepository,
    TakeOver,
    AskTakeOverWhat,
    AskTakeOverRisk,
    Change,
    LikeSystem,
    Region,
    TimeZone,
    Variables,
    AskLocale,
    AskTimeZone,
    AskVariable,
    BadLocale,
    BadTimeZone,
    BadVariable,
    SaveDesktop,
    Workspace,
    WorkspaceName,
    EditWorkspace,
    UpdateWorkspace,
    PutBack,
    Edit,
    NotOpen,
    AskRemoveWorkspace,
    AskRemoveWorkspaceWhy,
    Save,
    NoWindows,
    Maximized,
    Minimized,
    DropHere,
    Add,
    AddFolderEntry,
    Run,
    RunOnceAsAdmin,
    ShowInFolder,
    Rename,
    StartIn,
    OwnFolder,
    ChooseFolder,
    RunAs,
    SharedRights,
    NormalRights,
    AdminRights,
    MoveToGroup,
    AskRemove,
    AskRemoveWhy,
    ChooseAgain,
    NewGroup,
    GroupName,
    MoveForward,
    MoveBack,
    SortByRuns,
    RemoveGroup,
    AskRemoveGroup,
    Delete,
    Recent,
    Overview,
    NoTerminals,
    Arrange,
    FullScreen,
    LeaveFullScreen,
    LargeAndRight,
    LargeAndBelow,
    FreeGrid,
    Templates,
    Even,
    LargeLeft,
    LargeTop,
    LargeMiddle,
    SideBySide,
    Embed,
    EmbedHere,
    AskEmbed,
    AskEmbedWhat,
    AskEmbedRisk,
    TurnOn,
    CannotQuit,
    NotResponding,
    Restore,
    Settings,
    Search,
    Last20,
    All,
    Name,
    Path,
    LastUsed,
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
    SettingsIncomplete,
    NotSaved,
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
    Autostart,
    PopupAfterLogin,
    General,
    Theme,
    Language,
    Sidebar,
    IconSize,
    ShownPages,
    ResetSidebar,
    CustomizeSidebar,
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
    Programs,
    Terminals,
    Folders,
    ToStart,
    Running,
    AlreadyOpen,
    InBackground,
    Gone,
    Starting,
    Started,
    Cancelled,
    Failed,
    SelectAll,
    SelectNone,
    RestoreSelected,
    Stop,
    Start,
    Retry,
    SetArguments,
    NeverShow,
    RestoreList,
    NeverShown,
    Select,
    Favorites,
    AddFavorite,
    RemoveFavorite,
    Note,
    EditNote,
    LastHour,
    LastDay,
    LastWeek,
    Frequent,
    NeedsApproval,
    NeedsReply,
    Finished,
    TasksFinished,
    SessionsWaiting,
    MuteForAnHour,
    SessionName,
    AskSessionName,
    ReminderSettings,
    Reminders,
    Browsers,
    StartedBySessions,
    AutoHide,
    HideBrowsers,
    OffScreen,
    Show,
    Hide,
    ReminderEvents,
    OnWait,
    OnDone,
    OnDesktop,
    ShowToast,
    Sound,
    SystemDefault,
    CustomSound,
    TurnedOff,
    Telegram,
    EnablePush,
    BotToken,
    ChatId,
    IsSet,
    IsNotSet,
    PushDelay,
    AtOnce,
    AwayTime,
    ProxyServer,
    SystemProxy,
    NoProxy,
    CustomChoice,
    TestMessage,
    Send,
    Sending,
    Sent,
    AskToken,
    AskChat,
    AskProxy,
    AskMinutes,
    BadTokenFormat,
    BadChatFormat,
    BadProxyFormat,
    BadMinutes,
    TestText,
    Waiting,
    NextWaiting,
    NoSessionState,
    UnknownState,
    RemindersMayFail,
}

pub fn t(lang: Lang, text: Text) -> &'static str {
    let (zh, en) = match text {
        Text::NoIndex => ("尚未建立文件索引", "There is no index of your files yet"),
        Text::IndexWhat => (
            "建立后可以按名称、拼音首字母或路径搜索所有本机磁盘上的文件",
            "With it, files on all built-in drives can be found by name or path",
        ),
        Text::IndexWhere => (
            "索引只包含名称、大小和修改时间，不包含文件内容，仅保存在本机",
            "It has names, sizes and dates only, no contents, and stays on this computer",
        ),
        Text::IndexHowLong => {
            ("文件较多时需要几分钟，期间可以继续使用电脑", "It can take a few minutes, in the background")
        }
        Text::BuildIndex => ("建立索引", "Build index"),
        Text::RebuildIndex => ("重新建立", "Rebuild"),
        Text::IndexCurrent => ("索引已是最新", "The index is up to date"),
        Text::IndexOutdated => {
            ("索引不是最新，结果可能不完整", "The index is outdated, results may be incomplete")
        }
        Text::IndexCatchingUp => ("正在更新索引", "Updating the index"),
        Text::TryAgain => ("重试", "Try again"),
        Text::FindHint => ("输入名称、拼音首字母或路径", "Enter a name or a path"),
        Text::FindMore => (
            "空格表示同时包含，| 表示或，! 表示排除，* 和 ? 为通配符",
            "Space for and, | for or, ! for not, * and ? for any characters",
        ),
        Text::SyntaxHelp => ("语法说明", "Syntax"),
        Text::Close => ("关闭", "Close"),
        Text::Conditions => ("条件", "Conditions"),
        Text::LargerThan => ("大于 100 MB", "Larger than 100 MB"),
        Text::ChangedToday => ("今天修改", "Modified today"),
        Text::ChangedThisWeek => ("最近 7 天修改", "Modified in the last 7 days"),
        Text::InContents => ("文件内容", "File contents"),
        Text::ByExtension => ("扩展名", "Extension"),
        Text::ByRegex => ("正则表达式", "Regular expression"),
        Text::MatchCase => ("区分大小写", "Match case"),
        Text::WholeWords => ("全字匹配", "Whole words"),
        Text::EmptyFolders => ("空文件夹", "Empty folders"),
        Text::SameNames => ("名称重复的文件", "Files with the same name"),
        Text::SameNamesAndSizes => ("名称和大小都相同的文件", "Files with the same name and size"),
        Text::NoSearches => ("没有搜索历史", "No past searches"),
        Text::SaveSearch => ("保存当前搜索", "Save this search"),
        Text::OutsidePlaces => ("U 盘和网络位置", "USB drives and network folders"),
        Text::OutsidePlacesWhat => (
            "这些位置没有变更日志，搜索时和重新连接后在后台更新索引，未连接时仍可搜索",
            "These keep no journal. Their index is updated while you search and when they are connected again. \
             They can also be searched while they are offline",
        ),
        Text::AddOutside => ("添加 U 盘或网络位置", "Add a USB drive or network folder"),
        Text::RefreshOutside => ("更新 U 盘和网络位置", "Update USB drives and network folders"),
        Text::IsSearchedAlready => ("该位置已包含在搜索范围内", "This is searched already"),
        Text::TooManyPlaces => ("最多添加 16 个位置", "No more than 16 places can be added"),
        Text::ForgetOfflineWhat => (
            "该位置当前离线，移除后索引被删除，重新连接并添加后才能再次搜索",
            "It is offline. Its index is deleted, and it can only be searched again once it is connected and added",
        ),
        Text::LettersLost => (
            "部分字符无法用控制台的编码表示，已显示为 ?。使用 --utf8 可完整输出",
            "Some letters are missing in the encoding of the console and are shown as ?. Use --utf8 to get them all",
        ),
        Text::Offline => ("离线", "Offline"),
        Text::InExplorer => {
            ("在资源管理器的右键菜单中显示搜索", "Show an entry for searching in File Explorer")
        }
        Text::SearchHere => ("在 WhereLeft 中搜索", "Search with WhereLeft"),
        Text::SearchUsage => (
            concat!(
                "用法：whereleft --search <搜索内容> [选项]\r\n",
                "  --json            每行输出一个 JSON 对象\r\n",
                "  --count <数量>    最多输出的数量\r\n",
                "  --sort <列>       name、path、size 或 time，加 -desc 为降序\r\n",
                "  --in <目录>       只搜索该目录，可以重复使用。使用 content: 搜索文件内容时必须指定\r\n",
                "  --utf8            以 UTF-8 输出，默认使用控制台的编码\r\n",
                "退出码：0 找到，1 没有找到，2 用法或条件有误，3 尚未建立索引，4 输出失败",
            ),
            concat!(
                "Usage: whereleft --search <text> [options]\r\n",
                "  --json            write a JSON object in each line\r\n",
                "  --count <number>  write no more than this\r\n",
                "  --sort <column>   name, path, size or time, with -desc the other way round\r\n",
                "  --in <folder>     search only this folder, can be used more than once. It is needed for content:\r\n",
                "  --utf8            write UTF-8 instead of the encoding of the console\r\n",
                "Exit codes: 0 found, 1 nothing found, 2 not understood, 3 no index, 4 could not write",
            ),
        ),
        Text::ExportResults => ("导出结果", "Export results"),
        Text::Exporting => ("正在导出", "Exporting"),
        Text::SearchResults => ("搜索结果", "Search results"),
        Text::AskSearchName => ("名称相同的已有搜索将被替换", "It replaces another one with the same name"),
        Text::ManageSearches => ("管理保存的搜索", "Manage saved searches"),
        Text::ClearHistory => ("清除搜索历史", "Clear past searches"),
        Text::SearchHistory => ("记录搜索历史", "Remember past searches"),
        Text::SavedSearches => ("保存的搜索", "Saved searches"),
        Text::SavedSearchesWhat => (
            "从搜索框右侧的列表中打开，也在该列表中保存",
            "They are opened and saved with the list in the search box",
        ),
        Text::NothingFound => ("没有找到匹配的文件", "No matching files"),
        Text::ContentsWhere => {
            ("搜索文件内容时，请用 --in 指定目录", "To search file contents, say in which folder with --in")
        }
        Text::ReadingFiles => ("正在搜索文件内容", "Searching file contents"),
        Text::ContentsInPage => (
            "文件内容在搜索页面中搜索，按 Enter 打开",
            "File contents are searched on the search page, press Enter to open it",
        ),
        Text::RecentlyOpened => ("最近从这里打开", "Recently opened from here"),
        Text::Size => ("大小", "Size"),
        Text::Modified => ("修改时间", "Modified"),
        Text::Documents => ("文档", "Documents"),
        Text::Pictures => ("图片", "Pictures"),
        Text::Videos => ("视频", "Videos"),
        Text::Audio => ("音频", "Audio"),
        Text::Archives => ("压缩包", "Archives"),
        Text::Everywhere => ("所有位置", "Everywhere"),
        Text::OpenPlace => ("打开所在位置", "Open file location"),
        Text::OpenInTerminal => ("在终端中打开", "Open in terminal"),
        Text::ShowInSearch => ("在搜索页面中查看", "Show on the search page"),
        Text::SearchFiles => ("搜索所有磁盘中的文件", "Search the files on all drives"),
        Text::QuickWindow => ("使用快捷键打开搜索小窗", "Open the search window with a shortcut"),
        Text::Hotkey => ("快捷键", "Shortcut"),
        Text::AskHotkey => ("按下新的快捷键，例如 Ctrl+Alt+F", "Press the new keys, such as Ctrl+Alt+F"),
        Text::HotkeyNeedsMore => {
            ("请至少使用两个修饰键，例如 Ctrl+Alt+F", "Hold at least two keys, as in Ctrl+Alt+F")
        }
        Text::HotkeyTaken => ("已被其他程序占用", "used by another program"),
        Text::OtherPlaces => ("其他位置", "Other places"),
        Text::OtherPlacesWhat => ("以下位置中的结果显示在最后", "What is found in these places comes last"),
        Text::SkippedFolders => ("不索引的目录", "Folders not indexed"),
        Text::SkippedFoldersWhat => ("以下目录中的文件搜索不到", "Nothing is found in these folders"),
        Text::AddName => ("添加名称", "Add name"),
        Text::AskPlaceName => (
            "使用该名称的所有目录都归入其他位置，例如 node_modules",
            "For all folders with this name, such as node_modules",
        ),
        Text::ResetPlaces => ("恢复默认", "Reset"),
        Text::FileIndex => ("文件索引", "Index of files"),
        Text::AskStopSearching => ("关闭搜索并删除索引？", "Turn off searching and delete the index?"),
        Text::AskStopSearchingWhat => (
            "打开记录和搜索历史同时删除，以后可以重新建立索引",
            "The list of opened files and the search history are deleted too. The index can be built again later",
        ),
        Text::TurnOff => ("关闭", "Turn off"),
        Text::Copy => ("复制", "Copy"),
        Text::AddToLaunchPage => ("添加到启动页", "Add to the launch page"),
        Text::Properties => ("属性", "Properties"),
        Text::MoreOptions => ("更多选项…", "More options…"),
        Text::BadFileName => {
            (r#"名称不能包含 \ / : * ? " < > |"#, r#"A name cannot contain \ / : * ? " < > |"#)
        }
        Text::NameTaken => ("已有同名的文件或文件夹", "a file or folder with this name already exists"),
        Text::FilesCopied => ("已复制", "Copied"),
        Text::PathCopied => ("已复制路径", "Path copied"),
        Text::Deleted => ("已删除", "Deleted"),
        Text::EntryAdded => ("已添加到启动页", "Added to the launch page"),
        Text::Launch => ("启动", "Launch"),
        Text::RunAsAdmin => ("默认以管理员身份运行", "Run as administrator by default"),
        Text::Panel => ("贴边小窗", "Edge panel"),
        Text::PanelDelay => ("贴边小窗展开延迟", "Edge panel delay"),
        Text::IsolatedMark => ("（隔离）", " (isolated)"),
        Text::NotIsolated => (
            "此目录未在隔离环境中授权，请从 whereleft 打开",
            "This folder is not open to an isolated environment, open it from whereleft",
        ),
        Text::IsolatedFailed => ("隔离终端启动失败", "The isolated terminal could not be started"),
        Text::IsolatedEnvironment => ("隔离环境", "Isolated environment"),
        Text::NoIsolation => ("不使用", "None"),
        Text::Several => ("多个", "Several"),
        Text::NewEnvironment => ("新建隔离环境", "New isolated environment"),
        Text::ManageEnvironments => ("管理隔离环境", "Manage isolated environments"),
        Text::EnvironmentGone => ("不存在", "Missing"),
        Text::DefaultEnvironment => ("默认环境", "Default"),
        Text::Isolated => ("隔离", "Isolated"),
        Text::OpenIsolated => ("打开隔离终端", "Open isolated terminal"),
        Text::Create => ("创建", "Create"),
        Text::AskNewEnvironmentWhat => {
            ("终端中的程序只能修改所选的项目", "Programs in its terminals can only change the chosen project")
        }
        Text::AskNewEnvironmentHow => (
            "将在本机创建一个受限的 Windows 账号，需要管理员权限",
            "This creates a limited Windows account and needs administrator rights",
        ),
        Text::RemoveEnvironment => ("删除环境", "Delete environment"),
        Text::AskRemoveEnvironmentWhat => (
            "该环境的账号、登录信息和个人文件将被删除，项目文件不受影响",
            "Its account, sign-ins and own files are deleted, projects are not",
        ),
        Text::AskRemoveEnvironmentThen => {
            ("使用该环境的目录将改为打开普通终端", "Folders that use it will open ordinary terminals")
        }
        Text::ShownAs => ("项目显示为", "Projects are shown as"),
        Text::RealPath => ("实际路径", "Their real path"),
        Text::ToolDirs => ("可用的工具（只读）", "Tools (read-only)"),
        Text::WritableDirs => ("可写入的其他目录", "Other writable folders"),
        Text::UnreadableDirs => ("禁止读取的目录", "Folders that cannot be read"),
        Text::OpenProjects => ("已授权的项目", "Authorized projects"),
        Text::Withdraw => ("撤销", "Revoke"),
        Text::Empty => ("无", "None"),
        Text::NoEnvironments => ("没有隔离环境", "There are no isolated environments"),
        Text::ShowWindows => ("允许显示窗口", "Allow windows"),
        Text::AskShowWindowsWhat => (
            "用于查看隔离终端中启动的浏览器等窗口的内容",
            "To see browsers and other windows started in isolated terminals",
        ),
        Text::AskShowWindowsRisk => (
            "其中的程序将可以截取屏幕、操作其他窗口，请仅在项目可信时开启",
            "Programs in there can then capture the screen and control other windows",
        ),
        Text::AskShowWindowsWhen => ("对新打开的终端生效", "Applies to terminals opened from now on"),
        Text::Allow => ("允许", "Allow"),
        Text::ForeignRepository => ("隔离创建", "made in isolation"),
        Text::TakeOver => ("更改仓库所有者", "Change the owner of the repository"),
        Text::AskTakeOverWhat => (
            "此仓库由隔离环境创建，您的 Git 会拒绝使用，更改后归您所有",
            "It was created in isolation, so your Git refuses to use it",
        ),
        Text::AskTakeOverRisk => (
            "仓库中可能包含会自动运行的脚本，请确认内容可信",
            "It may contain scripts that Git runs by itself",
        ),
        Text::Change => ("更改", "Change"),
        Text::LikeSystem => ("与系统相同", "Same as the system"),
        Text::Region => ("语言和区域", "Language and region"),
        Text::TimeZone => ("时区（TZ 变量）", "Time zone (TZ)"),
        Text::Variables => ("环境变量", "Environment variables"),
        Text::AskLocale => ("输入区域代码，例如 pt-BR", "Enter its code, for example pt-BR"),
        Text::AskTimeZone => ("输入时区名称，例如 Asia/Dubai", "Enter its name, for example Asia/Dubai"),
        Text::AskVariable => ("格式为 名称=值，值将加密保存", "As NAME=value. The value is kept encrypted"),
        Text::BadLocale => ("无法识别该区域代码", "There is no such region"),
        Text::BadTimeZone => ("时区名称格式不正确", "This is not the name of a time zone"),
        Text::BadVariable => {
            ("格式应为 名称=值，并且不能设置 PATH", "It has to be NAME=value, and PATH cannot be set")
        }
        Text::EntriesLost => (
            "启动项文件无法读取，原文件保留为 launcher.json.bad",
            "The list could not be read: the file is kept as launcher.json.bad",
        ),
        Text::WorkspacesLost => (
            "工作区文件无法读取，原文件保留为 workspaces.json.bad",
            "The workspaces could not be read: the file is kept as workspaces.json.bad",
        ),
        Text::SaveDesktop => ("保存当前桌面", "Save this desktop"),
        Text::Workspace => ("工作区", "Workspace"),
        Text::WorkspaceName => ("工作区名称", "Name of the workspace"),
        Text::EditWorkspace => ("编辑工作区", "Edit workspace"),
        Text::UpdateWorkspace => ("更新为当前桌面", "Update from this desktop"),
        Text::PutBack => ("仅归位已打开的窗口", "Only arrange what is open"),
        Text::Edit => ("编辑", "Edit"),
        Text::NotOpen => ("未打开", "Not open"),
        Text::AskRemoveWorkspace => ("删除此工作区？", "Delete this workspace?"),
        Text::AskRemoveWorkspaceWhy => {
            ("不会关闭窗口，也不会删除文件", "No window is closed and no file is deleted")
        }
        Text::Save => ("保存", "Save"),
        Text::NoWindows => ("没有可以保存的窗口", "There are no windows to save"),
        Text::Maximized => ("最大化", "Maximized"),
        Text::Minimized => ("最小化", "Minimized"),
        Text::DropHere => {
            ("将程序、文件夹或快捷方式拖到此处，或点击“添加”", "Drop programs, folders or shortcuts here")
        }
        Text::Add => ("添加", "Add"),
        Text::AddFolderEntry => ("添加文件夹", "Add folder"),
        Text::Run => ("运行", "Run"),
        Text::RunOnceAsAdmin => ("以管理员身份运行", "Run as administrator"),
        Text::ShowInFolder => ("打开所在位置", "Open file location"),
        Text::Rename => ("重命名", "Rename"),
        Text::StartIn => ("起始位置", "Start in"),
        Text::OwnFolder => ("程序所在目录", "Folder of the program"),
        Text::ChooseFolder => ("选择目录…", "Choose a folder…"),
        Text::RunAs => ("运行权限", "Run with"),
        Text::SharedRights => ("跟随默认", "Default rights"),
        Text::NormalRights => ("普通", "Normal rights"),
        Text::AdminRights => ("管理员", "Administrator rights"),
        Text::MoveToGroup => ("移到分组", "Move to group"),
        Text::AskRemove => ("移除此启动项？", "Remove this entry?"),
        Text::AskRemoveWhy => ("仅从启动页移除，不会删除文件", "Only from this page, no file is deleted"),
        Text::ChooseAgain => ("重新选择", "Choose again"),
        Text::NewGroup => ("新建分组", "New group"),
        Text::GroupName => ("分组名称", "Group name"),
        Text::MoveForward => ("前移", "Move forward"),
        Text::MoveBack => ("后移", "Move back"),
        Text::SortByRuns => ("按使用次数排列", "Sort by use"),
        Text::RemoveGroup => ("删除分组", "Delete group"),
        Text::AskRemoveGroup => ("删除此分组？", "Delete this group?"),
        Text::Delete => ("删除", "Delete"),
        Text::Recent => ("最近目录", "Recent folders"),
        Text::Overview => ("工作总览", "Overview"),
        Text::NoTerminals => ("暂无打开的终端", "No open terminals"),
        Text::Arrange => ("排列到桌面", "Arrange on desktop"),
        Text::FullScreen => ("全屏", "Full screen"),
        Text::LeaveFullScreen => ("退出全屏", "Exit full screen"),
        Text::LargeAndRight => ("主次布局 · 右侧", "One large · right"),
        Text::LargeAndBelow => ("主次布局 · 下方", "One large · below"),
        Text::FreeGrid => ("自由宫格", "Free grid"),
        Text::Templates => ("模板", "Templates"),
        Text::Even => ("均分", "Even"),
        Text::LargeLeft => ("左侧为主", "Large left"),
        Text::LargeTop => ("顶部为主", "Large top"),
        Text::LargeMiddle => ("居中为主", "Large middle"),
        Text::SideBySide => ("并排", "Side by side"),
        Text::Embed => ("在工作总览中嵌入终端", "Use terminals inside the overview"),
        Text::EmbedHere => ("嵌入终端", "Embed terminals"),
        Text::AskEmbed => ("启用嵌入终端？", "Move terminals into the overview?"),
        Text::AskEmbedWhat => (
            "终端将从桌面移入工作总览，关闭此功能或退出程序时恢复到桌面",
            "They leave the desktop until you turn this off or quit",
        ),
        Text::AskEmbedRisk => (
            "如果 whereleft 被强制结束，嵌入的终端将一并关闭",
            "If whereleft is ended by force, the terminals inside are lost",
        ),
        Text::TurnOn => ("开启", "Turn on"),
        Text::CannotQuit => ("无法退出", "Cannot quit yet"),
        Text::NotResponding => (
            "工作总览中有终端未响应，请等待其恢复后再退出",
            "A terminal in the overview is not responding, quit when it has recovered",
        ),
        Text::Restore => ("开机还原", "Restore"),
        Text::Settings => ("设置", "Settings"),
        Text::Search => ("搜索", "Search"),
        Text::Last20 => ("最近 20 个", "Last 20"),
        Text::All => ("全部", "All"),
        Text::Name => ("名称", "Name"),
        Text::Path => ("路径", "Path"),
        Text::LastUsed => ("最后使用", "Last used"),
        Text::NoAccess => ("无权限", "No access"),
        Text::NothingYet => ("暂无记录", "Nothing here yet"),
        Text::NoMatch => ("没有匹配的目录", "No matching folders"),
        Text::AddFolder => ("添加目录", "Add folder"),
        Text::OpenTerminal => ("打开终端", "Open terminal"),
        Text::NewWindow => ("新窗口", "New window"),
        Text::NewTab => ("新标签页", "New tab"),
        Text::OpenWith => ("使用其他终端打开", "Open with another terminal"),
        Text::ShowInExplorer => ("在资源管理器中打开", "Show in File Explorer"),
        Text::CopyPath => ("复制路径", "Copy path"),
        Text::HideFromList => ("从列表隐藏", "Hide from list"),
        Text::SettingsLost => (
            "设置文件无法读取，已恢复默认设置，原文件保留为 config.json.bad",
            "The settings could not be read: defaults are in use, the file is kept as config.json.bad",
        ),
        Text::SettingsIncomplete => (
            "部分设置无法识别，已恢复默认值，原文件已备份为 config.json.bad",
            "Some settings could not be read and have their defaults, config.json.bad is a copy of all",
        ),
        Text::NotSaved => ("设置保存失败，将自动重试", "The settings could not be saved, trying again"),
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
        Text::ProfileGone => ("已删除，请重新选择", "Deleted, choose again"),
        Text::OpenIn => ("打开方式", "Open in"),
        Text::Custom => ("自定义…", "Custom…"),
        Text::Program => ("程序", "Program"),
        Text::Arguments => ("启动参数", "Arguments"),
        Text::DirPlaceholder => ("{dir} 表示目录路径", "Use {dir} for the folder"),
        Text::Autostart => ("开机自动启动", "Start with Windows"),
        Text::PopupAfterLogin => ("登录后弹出还原窗口", "Offer to restore after signing in"),
        Text::General => ("通用", "General"),
        Text::Theme => ("主题", "Theme"),
        Text::Language => ("语言", "Language"),
        Text::Sidebar => ("侧边栏", "Sidebar"),
        Text::IconSize => ("图标大小", "Icon size"),
        Text::ShownPages => ("显示的页面", "Pages"),
        Text::ResetSidebar => ("恢复默认", "Reset"),
        Text::CustomizeSidebar => ("自定义侧边栏…", "Customize sidebar…"),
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
        Text::NothingAdded => ("暂无内容", "Nothing added yet"),
        Text::AskAutostart => ("开机时自动启动 whereleft？", "Start whereleft with Windows?"),
        Text::AskAutostartWhy => (
            "whereleft 需要在后台运行，才能记录关机前打开的程序",
            "Only while running can it remember what was open before a shutdown",
        ),
        Text::SavedRecords => ("已保存的记录", "Saved records"),
        Text::Clear => ("清空", "Clear"),
        Text::AskClear => ("清空已保存的记录？", "Clear the saved records?"),
        Text::AskClearWhy => (
            "清空后，此前记录的程序将无法还原",
            "What was open in earlier sessions can then no longer be restored",
        ),
        Text::Programs => ("程序", "Programs"),
        Text::Terminals => ("终端", "Terminals"),
        Text::Folders => ("文件夹", "Folders"),
        Text::ToStart => ("待启动", "Ready"),
        Text::Running => ("已在运行", "Running"),
        Text::AlreadyOpen => ("已打开", "Already open"),
        Text::InBackground => ("已在后台运行", "In background"),
        Text::Gone => ("已不存在", "Not found"),
        Text::Starting => ("正在启动", "Starting"),
        Text::Started => ("已启动", "Started"),
        Text::Cancelled => ("已取消", "Cancelled"),
        Text::Failed => ("启动失败", "Failed"),
        Text::SelectAll => ("全选", "Select all"),
        Text::SelectNone => ("全不选", "Select none"),
        Text::RestoreSelected => ("还原所选", "Restore selected"),
        Text::Stop => ("停止", "Stop"),
        Text::Start => ("启动", "Start"),
        Text::Retry => ("重试", "Retry"),
        Text::SetArguments => ("设置启动参数", "Set arguments"),
        Text::NeverShow => ("不再显示", "Never show"),
        Text::RestoreList => ("还原列表", "Restore list"),
        Text::NeverShown => ("不再显示的项目", "Never shown"),
        Text::Select => ("选择", "Select"),
        Text::Favorites => ("收藏", "Favorites"),
        Text::AddFavorite => ("收藏", "Add to favorites"),
        Text::RemoveFavorite => ("取消收藏", "Remove from favorites"),
        Text::Note => ("备注", "Note"),
        Text::EditNote => ("编辑备注", "Edit note"),
        Text::LastHour => ("近 1 小时", "Last hour"),
        Text::LastDay => ("近 1 天", "Last 24 hours"),
        Text::LastWeek => ("近 7 天", "Last 7 days"),
        Text::Frequent => ("常用", "Frequent"),
        Text::NeedsApproval => ("待授权", "Needs approval"),
        Text::NeedsReply => ("待回复", "Needs reply"),
        Text::Finished => ("已完成", "Finished"),
        Text::TasksFinished => ("任务已完成", "Tasks finished"),
        Text::SessionsWaiting => ("待处理会话", "Sessions waiting"),
        Text::MuteForAnHour => ("免打扰 1 小时", "Do not disturb for 1 hour"),
        Text::SessionName => ("会话名称", "Session name"),
        Text::AskSessionName => {
            ("用于区分同一目录下的多个会话", "Tells several sessions in one folder apart")
        }
        Text::ReminderSettings => ("通知设置", "Notifications"),
        Text::Reminders => ("通知", "Notifications"),
        Text::Browsers => ("浏览器", "Browsers"),
        Text::StartedBySessions => ("由会话启动", "Started by sessions"),
        Text::AutoHide => ("自动隐藏", "Hide automatically"),
        Text::HideBrowsers => ("自动隐藏由会话启动的浏览器", "Hide browsers started by sessions"),
        Text::OffScreen => ("位于屏幕外", "Off screen"),
        Text::Show => ("显示", "Show"),
        Text::Hide => ("隐藏", "Hide"),
        Text::ReminderEvents => ("通知事件", "Notify me when"),
        Text::OnWait => ("等待授权或回复", "A session needs approval or a reply"),
        Text::OnDone => ("任务完成", "A task has finished"),
        Text::OnDesktop => ("桌面通知", "On the desktop"),
        Text::ShowToast => ("显示通知", "Show notifications"),
        Text::Sound => ("提示音", "Sound"),
        Text::SystemDefault => ("系统默认", "System default"),
        Text::CustomSound => ("自定义音频…", "Custom audio file…"),
        Text::TurnedOff => ("关闭", "Off"),
        Text::Telegram => ("Telegram 推送", "Telegram"),
        Text::EnablePush => ("启用推送", "Send messages"),
        Text::BotToken => ("Bot Token", "Bot token"),
        Text::ChatId => ("Chat ID", "Chat ID"),
        Text::IsSet => ("已设置", "Set"),
        Text::IsNotSet => ("未设置", "Not set"),
        Text::PushDelay => ("推送延迟", "Delay"),
        Text::AtOnce => ("立即", "At once"),
        Text::AwayTime => ("空闲判定时间", "Send at once when idle for"),
        Text::ProxyServer => ("代理服务器", "Proxy server"),
        Text::SystemProxy => ("使用系统代理", "Use system proxy"),
        Text::NoProxy => ("不使用代理", "No proxy"),
        Text::CustomChoice => ("自定义…", "Custom…"),
        Text::TestMessage => ("测试消息", "Test message"),
        Text::Send => ("发送", "Send"),
        Text::Sending => ("正在发送", "Sending"),
        Text::Sent => ("已发送", "Sent"),
        Text::AskToken => ("请输入 @BotFather 提供的 Token", "Enter the token from @BotFather"),
        Text::AskChat => ("请输入接收消息的用户或群组 ID", "Enter the ID of the user or group"),
        Text::AskProxy => ("支持 http:// 和 socks5://", "http:// and socks5:// are supported"),
        Text::AskMinutes => ("请输入分钟数（0–1440）", "Enter the number of minutes (0–1440)"),
        Text::BadTokenFormat => ("Bot Token 格式不正确，未修改", "Not a valid bot token, nothing changed"),
        Text::BadChatFormat => ("Chat ID 格式不正确，未修改", "Not a valid chat ID, nothing changed"),
        Text::BadProxyFormat => {
            ("代理服务器地址不正确，未修改", "Not a valid proxy address, nothing changed")
        }
        Text::BadMinutes => {
            ("请输入 0 到 1440 之间的整数，未修改", "Not a number from 0 to 1440, nothing changed")
        }
        Text::TestText => ("whereleft 测试消息", "Test message from whereleft"),
        Text::Waiting => ("待处理", "Waiting"),
        Text::NextWaiting => ("下一个待处理", "Next waiting"),
        Text::NoSessionState => ("无法获取会话状态", "Session status unavailable"),
        Text::RemindersMayFail => ("提醒可能失效", "Reminders may not work"),
        Text::UnknownState => {
            ("无法识别会话状态，提醒可能失效", "Unknown session status, reminders may not work")
        }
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

/// "1,234,567"
pub fn number(count: u64) -> String {
    let digits = count.to_string();
    let mut grouped = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// Rounded up in kilobytes, as in File Explorer, and with one decimal place where that says more.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["MB", "GB", "TB", "PB"];
    let kilobytes = bytes.div_ceil(1_024);
    if kilobytes < 1_000 {
        return format!("{kilobytes} KB");
    }
    let (mut size, mut unit) = (bytes as f64 / 1_048_576.0, 0);
    while size >= 999.5 && unit + 1 < UNITS.len() {
        (size, unit) = (size / 1_024.0, unit + 1);
    }
    if size < 9.95 { format!("{size:.1} {}", UNITS[unit]) } else { format!("{size:.0} {}", UNITS[unit]) }
}

/// How many files were found. `limit` is how many of them can be seen, if not all.
pub fn found(lang: Lang, total: usize, limit: Option<usize>, selected: usize) -> String {
    let count = number(total as u64);
    let limit = limit.map(|limit| number(limit as u64));
    let mut text = match (lang, limit) {
        (Lang::Zh, None) => format!("{count} 项"),
        (Lang::En, None) => format!("{count} items"),
        (Lang::Zh, Some(limit)) => format!("{count} 项，显示前 {limit} 项"),
        (Lang::En, Some(limit)) => format!("{count} items, the first {limit} are shown"),
    };
    if selected > 1 {
        text += &match lang {
            Lang::Zh => format!(" · 已选择 {selected} 项"),
            Lang::En => format!(" · {selected} selected"),
        };
    }
    text
}

/// How far it has come with reading files, or what somebody should know about the result.
pub fn reading(lang: Lang, reading: &Reading) -> String {
    let [done, all, skipped] = [reading.done, reading.all, reading.skipped].map(|count| number(count as u64));
    let (progress, too_many, skipped, partial, in_projects) = match lang {
        Lang::Zh => (
            format!("已读取 {done} / {all} 个文件"),
            format!("仅读取了 {all} 个文件中的前 {done} 个"),
            format!("未读取 {skipped} 个文件（过大、无法读取或仅保存在云端）"),
            "索引正在更新，完成后可按 F5 重新搜索",
            "仅搜索最近目录，可选择其他位置",
        ),
        Lang::En => (
            format!("{done} of {all} files read"),
            format!("Only the first {done} of {all} files were read"),
            format!("{skipped} files were left out (too large, not readable or only in the cloud)"),
            "The index is being updated, press F5 after that to search again",
            "Only in recent folders, unless you choose a place",
        ),
    };
    let parts = [
        (!reading.is_over && reading.all > 0).then_some(progress),
        (reading.is_over && reading.done < reading.all).then_some(too_many),
        (reading.is_over && reading.skipped > 0).then_some(skipped),
        reading.is_partial.then(|| partial.to_string()),
        reading.is_in_projects.then(|| in_projects.to_string()),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

pub fn exported(lang: Lang, count: usize) -> String {
    let count = number(count as u64);
    match lang {
        Lang::Zh => format!("已导出 {count} 项"),
        Lang::En => format!("{count} items exported"),
    }
}

pub fn could_not_export(lang: Lang, code: u32) -> String {
    let reason = os_message(code, "");
    match lang {
        Lang::Zh => format!("导出失败：{reason}"),
        Lang::En => format!("Could not export: {reason}"),
    }
}

pub fn ask_forget(lang: Lang, place: &str) -> String {
    match lang {
        Lang::Zh => format!("移除 {place}？"),
        Lang::En => format!("Remove {place}?"),
    }
}

/// The titles of the columns path, size in bytes and time.
pub fn column_titles(lang: Lang) -> [&'static str; 3] {
    match lang {
        Lang::Zh => ["路径", "大小（字节）", "修改时间"],
        Lang::En => ["Path", "Size in bytes", "Modified"],
    }
}

/// The titles of the columns with a line of the file.
pub fn line_titles(lang: Lang) -> [&'static str; 2] {
    match lang {
        Lang::Zh => ["行号", "内容"],
        Lang::En => ["Line", "Text"],
    }
}

/// What was found where programs keep their files.
pub fn others(lang: Lang, count: usize) -> String {
    let count = number(count as u64);
    match lang {
        Lang::Zh => format!("其他位置 · {count} 项"),
        Lang::En => format!("Other places · {count} items"),
    }
}

pub fn indexing(lang: Lang, place: &str, count: u64) -> String {
    let count = number(count);
    match lang {
        Lang::Zh => format!("正在建立索引 · {place} · {count} 项"),
        Lang::En => format!("Building the index · {place} · {count} items"),
    }
}

/// What can be typed to search, and what it means. The user can click on each to try it.
pub fn syntax(lang: Lang) -> [(&'static str, &'static str); 26] {
    [
        ("a b", ("同时包含 a 和 b", "a and b")),
        ("a|b", ("包含 a 或 b", "a or b")),
        ("!a", ("不包含 a", "Not a")),
        ("<a b>|c", ("分组", "Groups")),
        ("\"a b\"", ("包含空格的文字", "Text with a space in it")),
        ("*.pdf", ("* 表示任意字符，? 表示一个字符", "* for any characters, ? for one")),
        ("docs\\", ("位于 docs 文件夹中", "In a folder named docs")),
        ("zywd", ("拼音首字母或全拼", "Chinese by its pronunciation")),
        ("ext:jpg;png", ("扩展名", "Extensions")),
        ("doc:", ("文档，另有 pic: video: audio: zip: exe:", "Documents, also pic: video: audio: zip: exe:")),
        ("file:", ("仅文件，folder: 为仅文件夹", "Only files, folder: for folders")),
        ("size:1mb..5mb", ("大小，也可用 > 和 <", "Size, also with > and <")),
        ("dm:2026-05", ("修改时间，也可用 today、last7days", "Modified, also today and last7days")),
        ("regex:^IMG_\\d+", ("正则表达式", "Regular expression")),
        ("case:README", ("区分大小写", "Match case")),
        ("ww:app", ("全字匹配", "Whole words")),
        ("startwith:a", ("以 a 开头，endwith: 为结尾", "Begins with a, endwith: for the end")),
        ("len:>50", ("名称长度", "Length of the name")),
        ("path:src", ("路径中包含 src", "src anywhere in the path")),
        ("parent:docs", ("直接位于 docs 文件夹中", "Right in a folder named docs")),
        ("child:*.mp3", ("其中包含 mp3 文件的文件夹", "Folders with mp3 files in them")),
        ("empty:", ("空文件夹", "Empty folders")),
        ("childcount:>100", ("包含的项目数量", "How much is in a folder")),
        ("dupe:", ("名称重复，sizedupe: 为大小重复", "Same names, sizedupe: for same sizes")),
        ("content:todo", ("文件内容包含 todo", "Files with todo in their text")),
        ("ext:md content:\"a b\"", ("内容包含 a b 的 md 文件", "md files with \"a b\" in their text")),
    ]
    .map(|(what, (zh, en))| (what, if lang == Lang::Zh { zh } else { en }))
}

/// Why nothing can be searched for with what was typed.
pub fn search_problem(lang: Lang, problem: &parse::Problem) -> String {
    use parse::Problem::*;
    match (lang, problem) {
        (Lang::Zh, Unknown(word)) => format!("无法识别的条件：{word}:"),
        (Lang::En, Unknown(word)) => format!("There is no such condition: {word}:"),
        (Lang::Zh, Unsupported(word)) => format!("不支持的条件：{word}:"),
        (Lang::En, Unsupported(word)) => format!("This condition is not supported: {word}:"),
        (Lang::Zh, Value(word, value)) => format!("{word}: 的值无效：{value}"),
        (Lang::En, Value(word, value)) => format!("This is no value for {word}: {value}"),
        (Lang::Zh, Misplaced(word)) if word == "content" => {
            "content: 不能与其他条件用 | 组合，也不能用于 child:".into()
        }
        (Lang::En, Misplaced(word)) if word == "content" => {
            "content: cannot be combined with other conditions by |, or be used with child:".into()
        }
        (Lang::Zh, Misplaced(word)) if word.ends_with("dupe") => {
            format!("{word}: 不能排除，也不能用于分组、| 或 child:")
        }
        (Lang::En, Misplaced(word)) if word.ends_with("dupe") => {
            format!("{word}: cannot be left out, or be used in a group, with | or with child:")
        }
        (Lang::Zh, Misplaced(word)) => format!("{word}: 不能用于 child:"),
        (Lang::En, Misplaced(word)) => format!("{word}: cannot be used with child:"),
        (Lang::Zh, LargeRegex) => "正则表达式过于复杂".into(),
        (Lang::En, LargeRegex) => "The regular expression is too complex".into(),
        (Lang::Zh, Regex(reason)) => format!("正则表达式无效：{reason}"),
        (Lang::En, Regex(reason)) => format!("The regular expression is not valid: {reason}"),
        (Lang::Zh, TooMuch) => "条件过多".into(),
        (Lang::En, TooMuch) => "Too many conditions".into(),
    }
}

/// What has changed on this drive cannot be read.
pub fn index_behind(lang: Lang, letter: char, code: u32) -> String {
    let reason = os_message(code, "");
    match lang {
        Lang::Zh => format!("无法读取 {letter}: 的变更，结果可能不完整：{reason}"),
        Lang::En => format!("Changes on {letter}: cannot be read, results may be incomplete: {reason}"),
    }
}

pub fn index_failed(lang: Lang, place: &str, code: u32) -> String {
    let reason = os_message(code, "");
    match lang {
        Lang::Zh => format!("{place} 索引建立失败：{reason}"),
        Lang::En => format!("{place} could not be indexed: {reason}"),
    }
}

/// The drives that can be searched, and how much room that takes.
pub fn index_size(letters: &[char], bytes: u64) -> String {
    let letters: Vec<String> = letters.iter().map(|letter| format!("{letter}:")).collect();
    format!("{} · {}", letters.join(" "), size(bytes))
}

/// One of the rules in `index::places`.
pub fn place_rule(lang: Lang, rule: &str) -> String {
    let is_whole = Path::new(rule).is_absolute();
    match (lang, rule.strip_prefix('\\').filter(|_| !is_whole)) {
        _ if is_whole => rule.into(),
        (Lang::Zh, None) if rule == TARGET => format!("Rust 项目中的 {rule}"),
        (Lang::En, None) if rule == TARGET => format!("{rule} in Rust projects"),
        (Lang::Zh, Some(name)) => format!("各磁盘根目录下的 {name}"),
        (Lang::En, Some(name)) => format!("{name} at the top of every drive"),
        (Lang::Zh, None) => format!("所有名为 {rule} 的目录"),
        (Lang::En, None) => format!("All folders named {rule}"),
    }
}

pub fn hotkey_taken(lang: Lang, hotkey: Hotkey) -> String {
    match lang {
        Lang::Zh => format!("快捷键 {hotkey} 已被其他程序占用，可以在设置中更改"),
        Lang::En => format!("{hotkey} is used by another program, choose other keys in the settings"),
    }
}

pub fn journal_not_kept(lang: Lang, code: u32) -> String {
    let reason = os_message(code, "");
    match lang {
        Lang::Zh => format!("无法开启变更日志：{reason}"),
        Lang::En => format!("The change journal could not be turned on: {reason}"),
    }
}

pub fn no_journal(lang: Lang, letters: &[char]) -> String {
    let letters: Vec<String> = letters.iter().map(|letter| format!("{letter}:")).collect();
    let letters = letters.join(comma(lang));
    match lang {
        Lang::Zh => format!("{letters} 未开启变更日志，无法搜索"),
        Lang::En => format!("{letters} cannot be searched, its change journal is off"),
    }
}

pub fn open_many(lang: Lang, count: usize) -> String {
    match lang {
        Lang::Zh => format!("打开 {count} 个项目？"),
        Lang::En => format!("Open {count} items?"),
    }
}

pub fn delete_many(lang: Lang, count: usize) -> String {
    match lang {
        Lang::Zh => format!("将 {count} 个项目移到回收站？"),
        Lang::En => format!("Move {count} items to the recycle bin?"),
    }
}

/// A file that was to be renamed or deleted.
pub fn could_not_change(lang: Lang, name: &str, code: u32) -> String {
    const ALREADY_EXISTS: u32 = 183;
    let reason = match code {
        ALREADY_EXISTS => t(lang, Text::NameTaken).to_string(),
        _ => os_message(code, name),
    };
    match lang {
        Lang::Zh => format!("无法更改 {name}：{reason}"),
        Lang::En => format!("Could not change {name}: {reason}"),
    }
}

/// What a session needs, and for how long it has been like that.
pub fn needs(lang: Lang, kind: Kind, lasted_ms: Option<i64>) -> String {
    let what = match kind {
        Kind::Approval => Text::NeedsApproval,
        Kind::Answer => Text::NeedsReply,
        Kind::Done => Text::Finished,
    };
    match lasted_ms {
        Some(ms) => format!("{} · {}", t(lang, what), duration(lang, ms)),
        None => t(lang, what).to_string(),
    }
}

pub fn duration(lang: Lang, ms: i64) -> String {
    match (lang, ms / 60_000) {
        (Lang::Zh, ..1) => "刚刚".into(),
        (Lang::En, ..1) => "just now".into(),
        (Lang::Zh, minutes @ ..60) => format!("{minutes} 分钟"),
        (Lang::En, minutes @ ..60) => format!("{minutes} min"),
        (Lang::Zh, minutes) => format!("{} 小时", minutes / 60),
        (Lang::En, minutes) => format!("{} h", minutes / 60),
    }
}

/// What the phone shows about a session: no more than where it is, its name and what it needs.
pub fn push_line(lang: Lang, kind: Kind, folder: &str, name: &str) -> String {
    let colon = if lang == Lang::Zh { "：" } else { ": " };
    let name = if name.is_empty() { String::new() } else { format!(" · {name}") };
    format!("{}{colon}{folder}{name}", needs(lang, kind, None))
}

/// "0.3 秒"
pub fn seconds(lang: Lang, ms: u32) -> String {
    let seconds = f64::from(ms) / 1_000.0;
    match lang {
        Lang::Zh => format!("{seconds} 秒"),
        Lang::En => format!("{seconds} s"),
    }
}

pub fn minutes(lang: Lang, count: u32) -> String {
    match lang {
        Lang::Zh => format!("{count} 分钟"),
        Lang::En => format!("{count} min"),
    }
}

pub fn push_error(lang: Lang, error: PushError) -> String {
    let (zh, en) = match error {
        PushError::NotSet => ("请先设置 Bot Token 和 Chat ID", "Set the bot token and the chat ID first"),
        PushError::NoCurl => ("找不到系统组件 curl.exe", "curl.exe is missing from Windows"),
        PushError::Network => (
            "无法连接 Telegram，请检查网络和代理设置",
            "Telegram cannot be reached, check the network and the proxy",
        ),
        PushError::Proxy => ("代理服务器不可用", "The proxy server does not work"),
        PushError::BadToken => ("Bot Token 无效", "Telegram does not know this bot token"),
        PushError::BadChat => (
            "无法向该 Chat ID 发送消息，请确认已向机器人发送过消息",
            "The bot cannot write to this chat ID, send it a message first",
        ),
        PushError::Refused(status) => {
            return match lang {
                Lang::Zh => format!("服务器返回错误 {status}"),
                Lang::En => format!("The server answered with error {status}"),
            };
        }
    };
    (if lang == Lang::Zh { zh } else { en }).to_string()
}

pub fn more(lang: Lang, count: usize) -> String {
    match lang {
        Lang::Zh => format!("另有 {count} 个"),
        Lang::En => format!("{count} more"),
    }
}

/// Between the names of a list.
pub fn comma(lang: Lang) -> &'static str {
    if lang == Lang::Zh { "、" } else { ", " }
}

pub fn items(lang: Lang, count: usize) -> String {
    match (lang, count) {
        (Lang::Zh, _) => format!("{count} 项"),
        (Lang::En, 1) => "1 item".into(),
        (Lang::En, _) => format!("{count} items"),
    }
}

/// Roughly where a window is, and its size: "左上 · 960×520".
pub fn place(lang: Lang, place: &Place) -> String {
    const ZH: [[&str; 3]; 3] = [["左上", "上方", "右上"], ["左侧", "居中", "右侧"], ["左下", "下方", "右下"]];
    const EN: [[&str; 3]; 3] = [
        ["Top left", "Top", "Top right"],
        ["Left", "Center", "Right"],
        ["Bottom left", "Bottom", "Bottom right"],
    ];
    match place.shape {
        Shape::Maximized => t(lang, Text::Maximized).into(),
        Shape::Minimized => t(lang, Text::Minimized).into(),
        Shape::Normal => {
            let (column, row) = place.thirds();
            let names = if lang == Lang::Zh { ZH } else { EN };
            format!("{} · {}×{}", names[row][column], place.area[2], place.area[3])
        }
    }
}

pub fn columns(lang: Lang, count: usize) -> String {
    match (lang, count) {
        (Lang::Zh, _) => format!("{count} 列"),
        (Lang::En, 1) => "1 column".into(),
        (Lang::En, _) => format!("{count} columns"),
    }
}

pub fn status(lang: Lang, kind: ItemKind, status: &Status) -> &'static str {
    let is_place = matches!(kind, ItemKind::ClaudeDir | ItemKind::ShellDir | ItemKind::Folder);
    let text = match status {
        Status::Pending => Text::ToStart,
        Status::AlreadyOpen if is_place => Text::AlreadyOpen,
        Status::AlreadyOpen => Text::Running,
        Status::InBackground => Text::InBackground,
        Status::Missing => Text::Gone,
        Status::Starting => Text::Starting,
        Status::Started => Text::Started,
        Status::Cancelled => Text::Cancelled,
        Status::Failed(_) => Text::Failed,
    };
    t(lang, text)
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

/// The title of a terminal as the program in it has set it.
pub fn without_isolated_mark(title: &str) -> &str {
    let marks = [Lang::Zh, Lang::En].map(|lang| t(lang, Text::IsolatedMark));
    marks.iter().find_map(|mark| title.strip_suffix(mark)).unwrap_or(title)
}

/// What the drop-down for it says.
pub fn hide_page(lang: Lang, name: &str) -> String {
    match lang {
        Lang::Zh => format!("隐藏“{name}”"),
        Lang::En => format!("Hide \"{name}\""),
    }
}

pub fn isolation(lang: Lang, name: &str) -> String {
    match lang {
        Lang::Zh => format!("{}：{name}", t(lang, Text::IsolatedEnvironment)),
        Lang::En => format!("{}: {name}", t(lang, Text::Isolated)),
    }
}

pub fn drive(lang: Lang, letter: char) -> String {
    match lang {
        Lang::Zh => format!("{letter}: 盘"),
        Lang::En => format!("Drive {letter}:"),
    }
}

pub fn ask_remove_environment(lang: Lang, name: &str) -> String {
    match lang {
        Lang::Zh => format!("删除隔离环境“{name}”？"),
        Lang::En => format!("Delete the isolated environment \"{name}\"?"),
    }
}

/// What is being done to an environment.
pub fn work(lang: Lang, work: &Work) -> String {
    let (zh, en) = match work {
        Work::Creating => ("正在创建隔离环境", "Creating the isolated environment"),
        Work::Removing => ("正在删除隔离环境", "Deleting the isolated environment"),
        Work::TakingBack => ("正在撤销权限", "Revoking access"),
        Work::Allowing(dir, count) => {
            let name = dir.file_name().unwrap_or(dir.as_os_str()).to_string_lossy();
            return match lang {
                Lang::Zh => format!("正在为“{name}”设置权限：{count} 个文件"),
                Lang::En => format!("Setting up access to \"{name}\": {count} files"),
            };
        }
    };
    if lang == Lang::Zh { zh.into() } else { en.into() }
}

/// Why something was not done to an environment.
pub fn trouble(lang: Lang, trouble: &Trouble) -> String {
    let (zh, en) = match trouble {
        Trouble::Os(code) => {
            let reason = os_message(*code, "");
            return match lang {
                Lang::Zh => format!("设置隔离环境失败：{reason}"),
                Lang::En => format!("Could not set up the isolated environment: {reason}"),
            };
        }
        Trouble::Cancelled => ("已取消", "Cancelled"),
        Trouble::Unknown => {
            ("隔离环境不存在，请重新选择", "The isolated environment does not exist, choose another")
        }
        Trouble::InUse => ("请先关闭该环境中的所有终端", "Close all terminals of this environment first"),
        Trouble::Refused(Refusal::Missing) => ("目录不存在", "The folder does not exist"),
        Trouble::Refused(Refusal::TooMuch) => (
            "不能选择磁盘根目录、用户目录或包含系统数据的目录",
            "A whole drive, your user folder and folders with data of the system cannot be used",
        ),
        Trouble::Refused(Refusal::Private) => {
            ("不能选择保存设置和登录信息的目录", "Folders with settings and sign-ins of yours cannot be used")
        }
        Trouble::Refused(Refusal::System) => ("不能选择系统目录", "Folders of the system cannot be used"),
        Trouble::Refused(Refusal::Network) => ("不支持网络位置", "Network locations are not supported"),
        Trouble::Refused(Refusal::NoLists) => {
            ("所在磁盘不支持文件权限，需要 NTFS 格式", "The drive has no file permissions, NTFS is needed")
        }
    };
    if lang == Lang::Zh { zh.into() } else { en.into() }
}

/// The first line of an isolated terminal.
pub fn isolated_header(lang: Lang, name: &str, shown: &Path, dir: &Path) -> String {
    let (shown, dir) = (shown.display().to_string(), dir.display().to_string());
    let place = match lang {
        _ if shown == dir => dir,
        Lang::Zh => format!("{shown}（{dir}）"),
        Lang::En => format!("{shown} ({dir})"),
    };
    match lang {
        Lang::Zh => format!("隔离环境：{name}　可写入：{place}"),
        Lang::En => format!("Isolated environment: {name}   Can write to: {place}"),
    }
}

pub fn launch_error(lang: Lang, error: &LaunchError, chosen: &Terminal) -> String {
    let name = terminal(chosen);
    match (lang, error) {
        (Lang::Zh, LaunchError::TerminalMissing) => format!("未找到 {name}，请选择其他终端"),
        (Lang::En, LaunchError::TerminalMissing) => format!("{name} was not found, choose another terminal"),
        (Lang::Zh, LaunchError::ProfileMissing) => format!("{name} 的配置文件已被删除，请在设置中重新选择"),
        (Lang::En, LaunchError::ProfileMissing) => {
            format!("The {name} profile no longer exists, choose another in Settings")
        }
        (Lang::Zh, LaunchError::DirMissing(dir)) => format!("无法进入 {}", dir.display()),
        (Lang::En, LaunchError::DirMissing(dir)) => format!("Cannot open {}", dir.display()),
        (Lang::Zh, LaunchError::Isolation(dir, why)) => {
            format!("无法在 {} 中打开隔离终端：{}", dir.display(), trouble(lang, why))
        }
        (Lang::En, LaunchError::Isolation(dir, why)) => {
            format!("No isolated terminal in {}: {}", dir.display(), trouble(lang, why))
        }
        (Lang::Zh, LaunchError::Cancelled) => "已取消".into(),
        (Lang::En, LaunchError::Cancelled) => "Cancelled".into(),
        (Lang::Zh, LaunchError::Os(code)) => format!("启动失败：{}", os_message(*code, &name)),
        (Lang::En, LaunchError::Os(code)) => format!("Could not start: {}", os_message(*code, &name)),
    }
}

/// What goes along with a group.
pub fn removed_with_it(lang: Lang, count: usize) -> String {
    match lang {
        Lang::Zh => format!("其中的 {count} 项将一并移除，不会删除文件"),
        Lang::En => format!("{} in it will be removed too, no file is deleted", items(lang, count)),
    }
}

/// Something on the launch page.
pub fn could_not_open(lang: Lang, name: &str, error: &LaunchError) -> String {
    let reason = match error {
        LaunchError::Os(code) => os_message(*code, name),
        // the only one this ends with
        _ => t(lang, Text::Gone).to_string(),
    };
    match lang {
        Lang::Zh => format!("无法打开 {name}：{reason}"),
        Lang::En => format!("Could not open {name}: {reason}"),
    }
}

/// "正在打开 3/7"
pub fn opening(lang: Lang, done: usize, all: usize) -> String {
    match lang {
        Lang::Zh => format!("正在打开 {done}/{all}"),
        Lang::En => format!("Opening {done}/{all}"),
    }
}

/// Something in a workspace.
pub fn problem(lang: Lang, name: &str, problem: &Problem, chosen: &Terminal) -> String {
    match (lang, problem) {
        (_, Problem::NotStarted(error @ (LaunchError::TerminalMissing | LaunchError::ProfileMissing))) => {
            launch_error(lang, error, chosen)
        }
        (_, Problem::NotStarted(error)) => could_not_open(lang, name, error),
        (Lang::Zh, Problem::NoWindow) => format!("{name} 已启动，但没有显示窗口"),
        (Lang::En, Problem::NoWindow) => format!("{name} was started but has not shown a window"),
        (Lang::Zh, Problem::NotMoved) => format!("{name} 以管理员身份运行，无法移动其窗口"),
        (Lang::En, Problem::NotMoved) => format!("{name} runs as administrator, its window cannot be moved"),
    }
}

/// Why a row of the restore page failed. That it failed is said next to it.
pub fn restore_error(lang: Lang, error: &LaunchError, chosen: &Terminal, name: &str) -> String {
    match error {
        LaunchError::Os(code) => os_message(*code, name),
        _ => launch_error(lang, error, chosen),
    }
}

/// The system's own words, in which "%1" stands for the program.
fn os_message(code: u32, name: &str) -> String {
    let message = std::io::Error::from_raw_os_error(code as i32).to_string();
    let end = message.rfind(" (os error").unwrap_or(message.len());
    message[..end].replace("%1", name)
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
    fn sizes_and_numbers_are_short() {
        assert_eq!([0, 999, 1_000, 7_287_884].map(number), ["0", "999", "1,000", "7,287,884"]);
        for (bytes, expected) in [
            (0, "0 KB"),
            (1, "1 KB"),
            (1_024, "1 KB"),
            (1_025, "2 KB"),
            (999 << 10, "999 KB"),
            (1_000 << 10, "1.0 MB"),
            (5_400_000, "5.1 MB"),
            (150 << 20, "150 MB"),
            (1_000 << 20, "1.0 GB"),
            (5 << 30, "5.0 GB"),
            (u64::MAX, "16384 PB"),
        ] {
            assert_eq!(size(bytes), expected, "{bytes}");
        }
        assert_eq!(found(Lang::Zh, 64_684, Some(10_000), 1), "64,684 项，显示前 10,000 项");
        assert_eq!(found(Lang::En, 3, None, 2), "3 items · 2 selected");
    }

    #[test]
    fn waiting_is_told_in_minutes_and_hours() {
        assert_eq!(needs(Lang::Zh, Kind::Approval, Some(119_000)), "待授权 · 1 分钟");
        assert_eq!(needs(Lang::En, Kind::Answer, Some(59_999)), "Needs reply · just now");
        assert_eq!(needs(Lang::Zh, Kind::Answer, Some(125 * 60_000)), "待回复 · 2 小时");
        assert_eq!(needs(Lang::Zh, Kind::Done, None), "已完成");
        // the clock was set back
        assert_eq!(duration(Lang::Zh, -5_000), "刚刚");
    }

    #[test]
    fn the_phone_learns_where_and_what() {
        assert_eq!(push_line(Lang::Zh, Kind::Approval, "订单系统", "支付"), "待授权：订单系统 · 支付");
        assert_eq!(push_line(Lang::En, Kind::Done, "orders", ""), "Finished: orders");
        assert_eq!(push_error(Lang::Zh, PushError::Refused(502)), "服务器返回错误 502");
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
    fn system_messages_name_the_program_and_hide_the_number() {
        // "%1 is not a valid application", in the language of Windows
        let not_a_program = LaunchError::Os(193);
        let reason = restore_error(Lang::En, &not_a_program, &Terminal::Cmd, "Bad");
        assert!(reason.contains("Bad") && !reason.contains("%1"), "{reason}");
        assert!(!reason.contains("os error") && !reason.contains("Could not start"), "{reason}");
        let error = launch_error(Lang::En, &not_a_program, &Terminal::Cmd);
        assert!(error.starts_with("Could not start: ") && error.contains("cmd"), "{error}");
        // what is wrong with the terminal is said in our own words
        let missing = restore_error(Lang::En, &LaunchError::TerminalMissing, &Terminal::Cmd, "folder");
        assert_eq!(missing, launch_error(Lang::En, &LaunchError::TerminalMissing, &Terminal::Cmd));
    }

    #[test]
    fn errors_name_what_is_missing() {
        let wt = Terminal::WindowsTerminal { profile: None };
        assert!(launch_error(Lang::Zh, &LaunchError::TerminalMissing, &wt).contains("Windows Terminal"));
        let gone = LaunchError::DirMissing(r"E:\work\订单系统".into());
        assert!(launch_error(Lang::En, &gone, &wt).contains(r"E:\work\订单系统"));
    }
}
