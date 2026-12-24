//! Made-up data for `--demo`, so that screenshots never show anyone's real projects.

use std::collections::HashMap;
use std::path::PathBuf;

use super::worker::{Listing, Plan, add_names_and_icons};
use crate::capture::{Item, ItemKind};
use crate::config::Config;
use crate::history::{DirEntry, path_key};
use crate::listing::DirState;
use crate::overview::Open;
use crate::restore::{Row, Status};
use crate::snapshot::{SessionKey, Snapshot};
use crate::terminal::detect;
use crate::text::Lang;
use crate::win::time;

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;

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
    Config { favorites, notes, ..Config::default() }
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
    Listing { round: 0, days: days.collect(), entries, states, branches, files: vec![], found: detect() }
}
