//! Made-up data for `--demo`, so that screenshots never show anyone's real projects.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use super::worker::{Desktop, Icons, Listing, Plan, add_names_and_icons, icons_of};
use crate::capture::{Item, ItemKind};
use crate::config::{Config, SearchSettings};
use crate::content::{Line, Wanted};
use crate::finder::{Found, IndexState, Reading};
use crate::history::{DirEntry, path_key};
use crate::isolation::{Environment, Isolation, Project};
use crate::launcher::{Entry, Group, Launcher};
use crate::listing::DirState;
use crate::overview::Open;
use crate::panel::Area;
use crate::query::find::Query;
use crate::query::hits::Row as FoundRow;
use crate::query::{plan, rank};
use crate::restore::{Row, Status};
use crate::saved::{Search, Searches};
use crate::snapshot::{SessionKey, Snapshot};
use crate::terminal::detect;
use crate::text::Lang;
use crate::win::icon::describe;
use crate::win::time;
use crate::workspace::{self, Kind, Place, Shape, Window, Workspace, Workspaces};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;

/// Looks like any other.
const FOLDER: &str = r"C:\Windows\Temp";

const ZH: [(&str, i64); 10] = [
    (r"D:\projects\whereleft", 0),
    (r"E:\work\订单系统", 2 * MINUTE),
    (r"E:\work\客户管理后台", 5 * MINUTE),
    (r"D:\projects\data-pipeline", 3 * HOUR),
    (r"D:\projects\website", 4 * HOUR),
    (r"D:\projects\client\mobile-app", 18 * HOUR),
    (r"E:\work\内部\报表工具", 26 * HOUR),
    (r"Z:\archive", 30 * HOUR),
    (r"D:\projects\scripts", 52 * HOUR),
    (r"D:\projects\notes", 75 * HOUR),
];

const EN: [(&str, i64); 10] = [
    (r"D:\projects\whereleft", 0),
    (r"E:\work\order-system", 2 * MINUTE),
    (r"E:\work\customer-portal", 5 * MINUTE),
    (r"D:\projects\data-pipeline", 3 * HOUR),
    (r"D:\projects\website", 4 * HOUR),
    (r"D:\projects\client\mobile-app", 18 * HOUR),
    (r"E:\work\internal\reports", 26 * HOUR),
    (r"Z:\archive", 30 * HOUR),
    (r"D:\projects\scripts", 52 * HOUR),
    (r"D:\projects\notes", 75 * HOUR),
];

pub fn config() -> Config {
    let favorites = [ZH[1].0, EN[1].0, ZH[4].0].map(PathBuf::from).into();
    let notes = [
        (ZH[1].0, "周五上线"),
        (EN[1].0, "Release on Friday"),
        (ZH[2].0, "等客户确认"),
        (EN[2].0, "Waiting for feedback"),
    ];
    let notes = notes.map(|(path, note)| (path_key(path.as_ref()), note.to_string())).into();
    let isolated = [ZH[1].0, EN[1].0, ZH[2].0, EN[2].0];
    let isolated = isolated.map(|path| (path_key(path.as_ref()), ACCOUNT.to_string())).into();
    let search = SearchSettings { on: true, ..SearchSettings::default() };
    Config { favorites, notes, isolated, search, ..Config::default() }
}

/// Nobody is asked to sign in with it.
const ACCOUNT: &str = "whereleft-demo";

pub fn isolation(lang: Lang) -> Isolation {
    let pick = |zh: &str, en: &str| (if lang == Lang::Zh { zh } else { en }).to_string();
    let rows = if lang == Lang::Zh { ZH } else { EN };
    let project = |i: usize| Project { path: rows[i].0.into(), sid: String::new() };
    let environment = Environment {
        name: pick("默认环境", "Default"),
        account: ACCOUNT.into(),
        drive: Some('W'),
        projects: vec![project(1), project(2)],
        tools: [r"C:\Users\me\.local\bin", r"C:\Users\me\AppData\Roaming\npm"].map(PathBuf::from).into(),
        hidden: vec![pick(r"E:\work\财务", r"E:\work\finance").into()],
        ..Environment::default()
    };
    let other = Environment {
        name: pick("英文环境", "English"),
        account: "other".into(),
        locale: Some("en-US".into()),
        time_zone: Some("America/New_York".into()),
        ..Environment::default()
    };
    Isolation { environments: vec![environment, other] }
}

/// Programs that are on every Windows, so that they have a real icon.
pub fn plan(lang: Lang, icon_size: u32) -> Plan {
    let pick = |zh, en| if lang == Lang::Zh { zh } else { en };
    let rows = [
        (
            ItemKind::Browser,
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            true,
            Status::Pending,
        ),
        (ItemKind::App, r"C:\Windows\System32\notepad.exe", true, Status::Pending),
        (ItemKind::App, r"C:\Windows\System32\charmap.exe", false, Status::AlreadyOpen),
        (ItemKind::ClaudeDir, r"D:\projects\whereleft", true, Status::Pending),
        (ItemKind::ClaudeDir, pick(r"E:\work\订单系统", r"E:\work\order-system"), true, Status::Pending),
        (
            ItemKind::ClaudeDir,
            pick(r"E:\work\客户管理后台", r"E:\work\customer-portal"),
            true,
            Status::Pending,
        ),
        (ItemKind::Folder, pick(r"E:\work\合同", r"E:\work\contracts"), true, Status::Pending),
        (ItemKind::Folder, pick(r"D:\temp\临时", r"D:\temp\drafts"), false, Status::Missing),
    ];
    let mut rows: Vec<Row> = rows
        .into_iter()
        .map(|(kind, path, checked, status)| Row { item: Item::new(kind, path.as_ref()), checked, status })
        .collect();
    let icons = add_names_and_icons(&mut rows, icon_size, |path| path.exists());
    // Windows names its own programs in its own language, whatever ours is
    rows[1].item.name = pick("记事本", "Notepad").into();
    rows[2].item.name = pick("字符映射表", "Character Map").into();
    let items: Vec<Item> = rows.iter().map(|row| row.item.clone()).collect();
    let record = |(i, age): (usize, i64)| Snapshot {
        version: 1,
        session: SessionKey { logon_ms: 0 },
        seq: 9 - i as u32,
        taken_ms: time::now_ms() - age,
        items: items[i..].into(),
    };
    let records = [12 * HOUR, 13 * HOUR, 36 * HOUR].into_iter().enumerate().map(record).collect();
    Plan { round: 0, records, chosen: 0, rows, icons }
}

/// The folders do not exist, but they look as if they did.
pub fn launcher(lang: Lang) -> Launcher {
    let pick = |zh: &str, en: &str| (if lang == Lang::Zh { zh } else { en }).to_string();
    let entry = |name: String, path: &str| Entry {
        name,
        path: path.into(),
        is_folder: path.starts_with(r"D:\"),
        ..Entry::default()
    };
    let daily = vec![
        entry("Microsoft Edge".into(), r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
        entry(pick("记事本", "Notepad"), r"C:\Windows\System32\notepad.exe"),
        entry(pick("画图", "Paint"), r"C:\Windows\System32\mspaint.exe"),
        entry(pick("字符映射表", "Character Map"), r"C:\Windows\System32\charmap.exe"),
        entry(pick("远程桌面连接", "Remote Desktop"), r"C:\Windows\System32\mstsc.exe"),
        entry(pick("项目", "Projects"), r"D:\projects"),
    ];
    let work = vec![
        entry(pick("注册表编辑器", "Registry Editor"), r"C:\Windows\regedit.exe"),
        entry("whereleft".into(), r"D:\projects\whereleft"),
    ];
    let tools = vec![entry(pick("磁盘清理", "Disk Cleanup"), r"C:\Windows\System32\cleanmgr.exe")];
    let group = |name, entries| Group { name, entries };
    let mut launcher = Launcher::default();
    launcher.groups = vec![
        group(pick("日常软件", "Daily"), daily),
        group(pick("编程", "Development"), work),
        group(pick("工具", "Tools"), tools),
    ];
    launcher.ready("")
}

pub fn icons(launcher: &Launcher, size: u32) -> Icons {
    let (folders, files): (Vec<_>, Vec<_>) = launcher.entries().cloned().partition(|entry| entry.is_folder);
    let mut icons = icons_of(&files, size);
    if let (_, Some(image)) = describe(FOLDER.as_ref(), size) {
        icons.images.extend(folders.iter().map(|folder| (folder.icon_key(), image.clone())));
    }
    icons
}

/// On a screen of the most common size.
fn window(id: isize, kind: Kind, path: &str, area: Area) -> Window {
    let place = Place { shape: Shape::Normal, area, screen: [0, 0, 1920, 1040] };
    Window {
        id,
        item: workspace::Item { place: Some(place), ..workspace::Item::new(kind, vec![path.into()]) },
    }
}

pub fn desktop(lang: Lang, icon_size: u32) -> Desktop {
    let rows = if lang == Lang::Zh { ZH } else { EN };
    let pick = |zh, en| if lang == Lang::Zh { zh } else { en };
    let mut windows = vec![
        window(1, Kind::Terminal, rows[0].0, [0, 0, 960, 520]),
        window(2, Kind::Terminal, rows[1].0, [960, 0, 960, 520]),
        window(3, Kind::Terminal, rows[2].0, [0, 520, 960, 520]),
        window(4, Kind::Terminal, rows[4].0, [960, 520, 960, 520]),
        window(5, Kind::Program, r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe", [0; 4]),
        window(6, Kind::Program, r"C:\Windows\System32\notepad.exe", [1200, 200, 640, 480]),
        window(7, Kind::Folder, pick(r"E:\work\合同", r"E:\work\contracts"), [410, 170, 1100, 700]),
    ];
    let mut icons = HashMap::new();
    for Window { item, .. } in &windows[4..] {
        let path = if item.kind == Kind::Folder { FOLDER.as_ref() } else { item.paths[0].as_path() };
        icons.extend(describe(path, icon_size).1.map(|icon| (item.key(), icon)));
    }
    windows[4].item.name = "Microsoft Edge".into();
    windows[4].item.place.as_mut().unwrap().shape = Shape::Maximized;
    windows[5].item.name = pick("记事本", "Notepad").into();
    Desktop { round: 0, windows, icons }
}

pub fn workspaces(lang: Lang) -> Workspaces {
    let pick = |zh: &str, en: &str| (if lang == Lang::Zh { zh } else { en }).to_string();
    let items: Vec<_> = desktop(lang, 16).windows.into_iter().map(|window| window.item).collect();
    let mut all = Workspaces::default();
    all.put(Workspace {
        name: pick("日常开发", "Development"),
        items: items.clone(),
        ..Workspace::default()
    });
    all.put(Workspace { name: pick("文档", "Writing"), items: items[4..].into(), ..Workspace::default() });
    all
}

/// It has everything on these drives.
pub fn index() -> IndexState {
    IndexState { ready: vec!['C', 'D', 'E'], ..IndexState::default() }
}

/// The first ones have been opened from here before.
const FILES_ZH: [(&str, u64, i64); 16] = [
    (r"E:\work\订单系统\config", 0, 3 * MINUTE),
    (r"E:\work\订单系统\server\config.json", 1_600, HOUR),
    (r"D:\projects\whereleft\src\config.rs", 11_200, 15 * HOUR),
    (r"D:\projects\data-pipeline\config.example.toml", 900, 98 * HOUR),
    (r"D:\projects\website\src\app-config.ts", 3_700, 210 * HOUR),
    (r"E:\work\合同\重要文档", 0, 5 * HOUR),
    (r"E:\work\合同\重要文档清单.xlsx", 48_000, 27 * HOUR),
    (r"E:\work\报表\销售报表 2026.xlsx", 1_310_000, 30 * HOUR),
    (r"E:\work\报表\季度总结.pptx", 8_400_000, 75 * HOUR),
    (r"D:\photos\2026\海边.jpg", 5_200_000, 300 * HOUR),
    (r"D:\videos\产品演示.mp4", 184_000_000, 410 * HOUR),
    (r"C:\Windows\System32\config", 0, 26 * HOUR),
    (r"D:\projects\website\node_modules\vite\dist\config.js", 5_900, 1_300 * HOUR),
    (r"D:\projects\website\node_modules\postcss\lib\config.js", 1_200, 1_300 * HOUR),
    (r"C:\Users\me\AppData\Roaming\Code\config.json", 700, 40 * HOUR),
    (r"C:\Users\me\AppData\Local\npm-cache\config.log", 2_300, 60 * HOUR),
];

const FILES_EN: [(&str, u64, i64); 16] = [
    (r"E:\work\order-system\config", 0, 3 * MINUTE),
    (r"E:\work\order-system\server\config.json", 1_600, HOUR),
    (r"D:\projects\whereleft\src\config.rs", 11_200, 15 * HOUR),
    (r"D:\projects\data-pipeline\config.example.toml", 900, 98 * HOUR),
    (r"D:\projects\website\src\app-config.ts", 3_700, 210 * HOUR),
    (r"E:\work\contracts\important", 0, 5 * HOUR),
    (r"E:\work\contracts\important papers.xlsx", 48_000, 27 * HOUR),
    (r"E:\work\reports\sales 2026.xlsx", 1_310_000, 30 * HOUR),
    (r"E:\work\reports\summary Q3.pptx", 8_400_000, 75 * HOUR),
    (r"D:\photos\2026\seaside.jpg", 5_200_000, 300 * HOUR),
    (r"D:\videos\product demo.mp4", 184_000_000, 410 * HOUR),
    (r"C:\Windows\System32\config", 0, 26 * HOUR),
    (r"D:\projects\website\node_modules\vite\dist\config.js", 5_900, 1_300 * HOUR),
    (r"D:\projects\website\node_modules\postcss\lib\config.js", 1_200, 1_300 * HOUR),
    (r"C:\Users\me\AppData\Roaming\Code\config.json", 700, 40 * HOUR),
    (r"C:\Users\me\AppData\Local\npm-cache\config.log", 2_300, 60 * HOUR),
];
/// The others are where programs keep their files.
const OWN_FILES: usize = 11;

/// Something that is written in one of these files.
const LINES: [(usize, Option<u32>, &str); 5] = [
    (1, Some(12), r#""timeout": 30,"#),
    (2, Some(48), "/// The timeout of a search, in seconds."),
    (3, Some(7), r#"timeout = "30s""#),
    (4, Some(21), "export const timeout = readNumber(env.TIMEOUT, 30);"),
    (6, None, "Timeout 30 min"),
];

pub fn found(lang: Lang, round: u32, query: &Query) -> Found {
    const UNTIL_2000: i64 = 946_684_800;
    let files = if lang == Lang::Zh { &FILES_ZH } else { &FILES_EN };
    let plan = plan::Plan::new(&query.text).unwrap_or_default();
    let now = time::now_ms();
    let mut main = 0;
    let mut rows = vec![];
    let is_about_content = !plan.contents.is_empty();
    let wanted = Wanted::new(plan.contents, 0);
    for (i, (path, size, age)) in files.iter().enumerate() {
        let path = PathBuf::from(path);
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let is_dir = *size == 0;
        let is_wanted = match query.kind {
            rank::Kind::All => true,
            rank::Kind::Folder => is_dir,
            kind => !is_dir && rank::Kind::of(name.as_bytes()) == kind,
        };
        let is_found = plan.tests.iter().all(|test| test.class(name.as_bytes()).is_some());
        let line = LINES.iter().find(|(place, ..)| *place == i).and_then(|(_, number, text)| {
            let line = wanted.find(text, true)??;
            Some(Line { number: *number, ..line })
        });
        if is_about_content && line.is_none() {
            continue;
        }
        let is_recent = query.is_empty() && (4..9).contains(&i);
        if !is_recent && (query.is_empty() || !is_wanted || !is_found) {
            continue;
        }
        main += usize::from(i < OWN_FILES);
        let marks = plan.tests.iter().filter_map(|test| test.mark(name.as_bytes())).collect();
        let time = ((now - age) / 1_000 - UNTIL_2000) as u32;
        let size = Some(if is_dir { 6_400_000 * (i as u64 + 3) } else { *size });
        rows.push(FoundRow { path, name, is_dir, size, time, marks, is_offline: false, line });
    }
    let reading =
        Reading { done: 1_284, all: 1_284, is_in_projects: true, is_over: true, ..Reading::default() };
    let reading = is_about_content.then_some(reading);
    Found { round, total: rows.len(), main, rows, reading }
}

pub fn searches(lang: Lang) -> Searches {
    let names = match lang {
        Lang::Zh => ["大文件", "本周修改的文档"],
        Lang::En => ["Large files", "Documents of this week"],
    };
    let mut searches = Searches::default();
    for (name, text) in names.into_iter().zip(["file: size:>1gb", "doc: dm:thisweek"]) {
        searches.save(Search { name: name.into(), text: text.into(), ..Search::default() });
    }
    for text in ["config", "ext:pdf;docx", "regex:^IMG_"] {
        searches.remember(text);
    }
    searches
}

/// Terminals that seem to be open, in the first few folders.
pub fn open(lang: Lang) -> HashMap<String, Open> {
    let rows = if lang == Lang::Zh { ZH } else { EN };
    let open = [(1, 0), (2, 1), (1, 0)].map(|(windows, waiting)| Open { windows: vec![0; windows], waiting });
    rows.iter().zip(open).map(|((path, _), open)| (path_key(path.as_ref()), open)).collect()
}

pub fn listing(lang: Lang) -> Listing {
    let now = time::now_ms();
    let rows = if lang == Lang::Zh { ZH } else { EN };
    let entries: Vec<DirEntry> = rows
        .iter()
        .map(|(path, age)| {
            let path = PathBuf::from(path);
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            DirEntry { path, name, last_used_ms: Some(now - age) }
        })
        .collect();
    let states: HashMap<String, DirState> = entries
        .iter()
        .map(|entry| {
            let state = if entry.path.starts_with(r"Z:\") { DirState::Offline } else { DirState::Exists };
            (path_key(&entry.path), state)
        })
        .collect();
    // the first few are what this person works on all the time
    let days = entries.iter().zip([21, 14, 9, 6, 3, 2]).map(|(entry, days)| (path_key(&entry.path), days));
    let branches = entries.iter().zip(["main", "feat/login", "main", "dev", "main"]);
    let branches = branches.map(|(entry, branch)| (path_key(&entry.path), branch.to_string())).collect();
    let foreign = HashSet::new();
    Listing {
        round: 0,
        days: days.collect(),
        entries,
        states,
        branches,
        foreign,
        files: vec![],
        found: detect(),
    }
}
