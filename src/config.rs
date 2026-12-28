//! The user's settings and the folders opened from here.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::board::Block;
use crate::hotkey::Hotkey;
use crate::index::places::USUAL;
use crate::index::visit::contains;
use crate::listing::{Sort, SortKey};
use crate::names::Names;
use crate::panel::{Area, Edge};
use crate::rail::Rail;
use crate::storage::{Loaded, load};
use crate::terminal::{OpenMode, Terminal};
use crate::win::volume::Outside;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum ThemeChoice {
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum LangChoice {
    System,
    Zh,
    En,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Sound {
    /// The one Windows plays with a notification.
    #[default]
    System,
    File(PathBuf),
    Off,
}

/// The way to the server for messages to the phone.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Proxy {
    /// Whatever is set in Windows.
    #[default]
    System,
    None,
    /// Kept by `win::secret`, because there may be a password in it.
    Custom(String),
}

/// How the user hears about sessions that need them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reminders {
    /// A session waits for approval or an answer.
    pub on_wait: bool,
    /// A session has finished a longer task.
    pub on_done: bool,
    pub toast: bool,
    pub sound: Sound,
    /// Tell the user's phone too, through a bot of theirs on Telegram.
    pub push: bool,
    /// Kept by `win::secret`.
    pub push_token: String,
    pub push_chat: String,
    /// In minutes.
    pub push_after: u32,
    /// Minutes without touching mouse and keyboard after which the user counts as gone; 0 for never.
    pub push_away: u32,
    pub push_proxy: Proxy,
}

impl Default for Reminders {
    fn default() -> Self {
        Self {
            on_wait: true,
            on_done: false,
            toast: true,
            sound: Sound::System,
            push: false,
            push_token: String::new(),
            push_chat: String::new(),
            push_after: 2,
            push_away: 3,
            push_proxy: Proxy::System,
        }
    }
}

/// The launch page at the edge of the screen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelSettings {
    pub on: bool,
    pub edge: Edge,
    /// `None` before the user has moved it.
    pub place: Option<Area>,
    /// Of the screen it was on then.
    pub scale: f32,
    /// How long the pointer has to stay at the edge.
    pub delay_ms: u32,
}

impl Default for PanelSettings {
    fn default() -> Self {
        Self { on: false, edge: Edge::Top, place: None, scale: 1.0, delay_ms: 300 }
    }
}

/// Finding files on all drives.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchSettings {
    /// The user wants an index.
    pub on: bool,
    /// Where programs keep their files, as in `index::places`; `None` for the usual places.
    pub other: Option<Vec<String>>,
    /// These folders are not searched.
    pub skipped: Vec<PathBuf>,
    /// These are searched too: sticks, and folders on the network.
    #[serde(deserialize_with = "readable")]
    pub outside: Vec<Outside>,
    /// File Explorer has an entry for searching in a folder.
    pub in_explorer: bool,
    /// Some keys open the small search window.
    pub hotkey_on: bool,
    pub hotkey: Hotkey,
}

impl Default for SearchSettings {
    fn default() -> Self {
        Self {
            on: false,
            other: None,
            skipped: vec![],
            outside: vec![],
            in_explorer: false,
            hotkey_on: true,
            hotkey: Hotkey::default(),
        }
    }
}

impl SearchSettings {
    /// Where programs keep their files.
    pub fn other(&self) -> Vec<String> {
        self.other.clone().unwrap_or_else(|| USUAL.map(String::from).into())
    }

    /// Those that are a part of it are no longer needed.
    pub fn add_outside(&mut self, place: Outside) -> Result<(), Refused> {
        const MOST: usize = 16;
        // two sticks can have the same letter, one after the other
        let is_in = |inner: &Outside, outer: &Outside| {
            inner.serial == outer.serial && contains(&outer.path, &inner.path)
        };
        if self.outside.iter().any(|other| is_in(&place, other)) {
            return Err(Refused::Known);
        }
        self.outside.retain(|other| !is_in(other, &place));
        if self.outside.len() == MOST {
            return Err(Refused::Full);
        }
        self.outside.push(place);
        Ok(())
    }
}

/// Why a place was not added.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Refused {
    /// It is searched already.
    Known,
    Full,
}

/// How the terminals share the overview.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Layout {
    #[default]
    Columns,
    /// One large terminal, small pictures of the others to the right of it.
    LargeLeft,
    /// The same with the others below.
    LargeTop,
    /// As the user arranges them.
    Free,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub terminal: Terminal,
    pub open_mode: OpenMode,
    pub theme: ThemeChoice,
    pub language: LangChoice,
    #[serde(deserialize_with = "rail")]
    pub rail: Rail,
    /// The first-run question about starting with Windows has been answered.
    pub autostart_asked: bool,
    pub popup_after_login: bool,
    pub record: bool,
    /// List every folder instead of the 20 most recent.
    pub show_all: bool,
    pub sort: Sort,
    #[serde(deserialize_with = "or_default")]
    pub overview_layout: Layout,
    /// Pictures side by side in `Layout::Columns`.
    pub overview_columns: usize,
    /// How much of the page the large terminal gets.
    #[serde(deserialize_with = "share_or_default")]
    pub overview_share: f32,
    /// `Layout::Free`: the place of each terminal, by `history::path_key` of its folder.
    #[serde(deserialize_with = "or_default")]
    pub overview_board: Option<Block<String>>,
    /// Terminals move from the desktop into the overview.
    pub embed_terminals: bool,
    /// Programs on the launch page are started as administrator unless they are set otherwise.
    pub run_as_admin: bool,
    #[serde(deserialize_with = "field_by_field")]
    pub panel: PanelSettings,
    #[serde(deserialize_with = "field_by_field")]
    pub search: SearchSettings,
    /// Browsers started by agents are out of sight right away.
    pub hide_browsers: bool,
    /// Of the browsers in the overview only the headline is shown.
    pub browsers_folded: bool,
    #[serde(deserialize_with = "field_by_field")]
    pub reminders: Reminders,
    #[serde(deserialize_with = "or_default")]
    pub session_names: Names,
    /// Left, top, width, height in physical pixels.
    pub window: Option<[i32; 4]>,
    pub history_files: Vec<PathBuf>,
    pub added_dirs: Vec<PathBuf>,
    /// Whole paths, because these stay in the list even when no history mentions them any more.
    pub favorites: Vec<PathBuf>,
    /// `history::path_key` → what the user wrote about the folder.
    pub notes: HashMap<String, String>,
    /// `history::path_key` → the account of the environment whose terminals are opened there.
    pub isolated: HashMap<String, String>,
    /// `history::path_key` of folders hidden from the list.
    pub hidden_dirs: HashSet<String>,
    /// Restore item key → whether it was ticked last time.
    pub remembered: HashMap<String, bool>,
    /// Restore item keys the user never wants listed.
    pub never_show: HashSet<String>,
    /// Programs that are always offered for restoring.
    pub extra_apps: Vec<PathBuf>,
    /// Restore item key → arguments typed in by the user.
    pub app_args: HashMap<String, String>,
}

const SHARE: f32 = 0.72;

/// A layout this version cannot read must not cost the user everything else in the file.
pub fn or_default<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(input: D) -> Result<T, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(input)?).unwrap_or_default())
}

/// One that this version cannot read must not cost the user the others.
pub fn readable<'de, D: Deserializer<'de>, T: DeserializeOwned>(input: D) -> Result<Vec<T>, D::Error> {
    let Value::Array(saved) = Value::deserialize(input)? else { return Ok(vec![]) };
    Ok(saved.into_iter().filter_map(|one| serde_json::from_value(one).ok()).collect())
}

fn share_or_default<'de, D: Deserializer<'de>>(input: D) -> Result<f32, D::Error> {
    Ok(Value::deserialize(input)?.as_f64().map_or(SHARE, |share| share as f32))
}

fn rail<'de, D: Deserializer<'de>>(input: D) -> Result<Rail, D::Error> {
    field_by_field::<D, Rail>(input).map(Rail::checked)
}

/// What cannot be read keeps its default, and everything around it is still used.
fn field_by_field<'de, D, T>(input: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Serialize + DeserializeOwned + Default,
{
    Ok(best_of(Value::deserialize(input)?))
}

fn best_of<T: Serialize + DeserializeOwned + Default>(saved: Value) -> T {
    let mut best = T::default();
    let (Value::Object(saved), Ok(Value::Object(mut fields))) = (saved, serde_json::to_value(&best)) else {
        return best;
    };
    for (name, value) in saved {
        let before = fields.insert(name.clone(), value);
        match (serde_json::from_value(Value::Object(fields.clone())), before) {
            (Ok(better), _) => best = better,
            (Err(_), Some(before)) => {
                fields.insert(name, before);
            }
            (Err(_), None) => {
                fields.remove(&name);
            }
        }
    }
    best
}

impl Config {
    pub fn load(path: &Path) -> Loaded<Self> {
        load(path, Self::read)
    }

    /// For somebody who must not change anything, not even a damaged file.
    pub fn peek(path: &Path) -> Self {
        let read = fs::read(path).ok().and_then(|bytes| Self::read(&bytes));
        read.map(|(config, _)| config).unwrap_or_default()
    }

    /// Whatever can be read, and whether that is everything.
    fn read(bytes: &[u8]) -> Option<(Self, bool)> {
        if let Ok(config) = serde_json::from_slice(bytes) {
            return Some((config, true));
        }
        let saved: Value = serde_json::from_slice(bytes).ok()?;
        saved.is_object().then(|| (best_of(saved), false))
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            terminal: Terminal::WindowsTerminal { profile: None },
            open_mode: OpenMode::NewWindow,
            theme: ThemeChoice::System,
            language: LangChoice::System,
            rail: Rail::default(),
            autostart_asked: false,
            popup_after_login: true,
            record: true,
            show_all: false,
            sort: Sort { key: SortKey::LastUsed, descending: true },
            overview_layout: Layout::Columns,
            overview_columns: 2,
            overview_share: SHARE,
            overview_board: None,
            embed_terminals: false,
            run_as_admin: false,
            panel: PanelSettings::default(),
            search: SearchSettings::default(),
            hide_browsers: false,
            browsers_folded: false,
            reminders: Reminders::default(),
            session_names: Names::new(),
            window: None,
            history_files: vec![],
            added_dirs: vec![],
            favorites: vec![],
            notes: HashMap::new(),
            isolated: HashMap::new(),
            hidden_dirs: HashSet::new(),
            remembered: HashMap::new(),
            never_show: HashSet::new(),
            extra_apps: vec![],
            app_args: HashMap::new(),
        }
    }
}

/// Folders opened from here and when, in ms since 1970.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Opened {
    pub times: HashMap<PathBuf, i64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rail::RailPage::*;
    use crate::storage::{load_or_default, write_atomic};

    #[test]
    fn defaults_match_spec() {
        let c = Config::default();
        assert_eq!(c.terminal, Terminal::WindowsTerminal { profile: None });
        assert_eq!(c.open_mode, OpenMode::NewWindow);
        assert_eq!((c.theme, c.language), (ThemeChoice::System, LangChoice::System));
        assert_eq!((c.rail.size, c.rail.hidden.len()), (24, 0));
        assert!(c.popup_after_login && c.record);
        assert!(!c.show_all && !c.autostart_asked && !c.embed_terminals && !c.hide_browsers);
        assert!(!c.run_as_admin && !c.panel.on);
        assert!(!c.search.on && c.search.other.is_none() && c.search.skipped.is_empty());
        assert_eq!((c.panel.edge, c.panel.place, c.panel.delay_ms), (Edge::Top, None, 300));
        assert_eq!(c.sort, Sort { key: SortKey::LastUsed, descending: true });
        assert_eq!((c.window, c.overview_layout, c.overview_columns), (None, Layout::Columns, 2));
        assert_eq!((c.overview_share, c.overview_board), (0.72, None));
        assert!(c.history_files.is_empty() && c.added_dirs.is_empty() && c.extra_apps.is_empty());
        assert!(c.favorites.is_empty() && c.notes.is_empty());
        assert!(c.reminders.on_wait && !c.reminders.on_done && c.reminders.toast);
        assert_eq!(c.reminders.sound, Sound::System);
        assert!(!c.reminders.push && c.reminders.push_token.is_empty());
        assert_eq!((c.reminders.push_after, c.reminders.push_away), (2, 3));
        assert!(c.hidden_dirs.is_empty() && c.never_show.is_empty());
        assert!(c.remembered.is_empty() && c.app_args.is_empty());
    }

    #[test]
    fn unknown_and_missing_fields_are_fine() {
        let c: Config = serde_json::from_str(r#"{"theme":"Dark","from_a_newer_version":[1]}"#).unwrap();
        assert_eq!(c, Config { theme: ThemeChoice::Dark, ..Config::default() });
        let o: Opened = serde_json::from_str("{}").unwrap();
        assert_eq!(o, Opened::default());
    }

    #[test]
    fn a_layout_that_cannot_be_read_costs_no_other_settings() {
        for nonsense in [
            r#""rail":{"size":"huge","pages":["Launch","Mail"],"hidden":7}"#,
            r#""rail":"wide""#,
            r#""overview_layout":"Grid""#,
            r#""overview_layout":7"#,
            r#""overview_share":"wide""#,
            r#""overview_share":null"#,
            r#""session_names":{"a":"b"}"#,
            r#""overview_board":{"One":5}"#,
            r#""overview_board":{"Row":[{"share":null,"block":{"One":"a"}}]}"#,
            r#""search":{"other":7,"skipped":"E","hotkey":"F"}"#,
        ] {
            let text = format!(r#"{{"theme":"Dark","notes":{{"e:\\a":"keep me"}},{nonsense}}}"#);
            let c: Config = serde_json::from_str(&text).unwrap();
            let notes = [(r"e:\a".to_string(), "keep me".to_string())].into();
            assert_eq!(c, Config { theme: ThemeChoice::Dark, notes, ..Config::default() }, "{nonsense}");
        }
    }

    #[test]
    fn a_setting_that_cannot_be_read_costs_none_of_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let (file, bad) = (dir.path().join("config.json"), dir.path().join("config.json.bad"));
        let load = |text: &str| {
            fs::write(&file, text).unwrap();
            Config::load(&file)
        };
        for nonsense in [
            r#""language":"Klingon""#,
            r#""theme":7"#,
            r#""terminal":{"Warp":1}"#,
            r#""open_mode":null"#,
            r#""sort":"Name""#,
            r#""record":"yes""#,
            r#""window":[1,2]"#,
            r#""favorites":{},"theme":"Neon""#,
            r#""overview_columns":-1"#,
        ] {
            let text = format!(r#"{{"show_all":true,{nonsense},"notes":{{"e:\\a":"keep me"}}}}"#);
            let loaded = load(&text);
            assert!(loaded.is_incomplete && !loaded.recovered, "{nonsense}");
            let notes = [(r"e:\a".to_string(), "keep me".to_string())].into();
            assert_eq!(loaded.value, Config { show_all: true, notes, ..Config::default() }, "{nonsense}");
            assert_eq!(fs::read_to_string(&bad).unwrap(), text);
            assert_eq!(fs::read_to_string(&file).unwrap(), text);
            fs::remove_file(&bad).unwrap();
        }
        let places = load(r#"{"search":{"outside":[{"path":"F:\\"},{"path":"G:\\","serial":3}]}}"#);
        assert_eq!(places.value.search.outside, [Outside { path: r"G:\".into(), serial: 3 }]);
        let good = load(r#"{"show_all":true,"from_a_newer_version":1}"#);
        assert!(good.value.show_all && !good.is_incomplete && !good.recovered && !bad.exists());
        for text in ["7", "{\"show_all\":"] {
            let loaded = load(text);
            assert!(loaded.recovered && !file.exists(), "{text}");
            assert_eq!((loaded.value, fs::read_to_string(&bad).unwrap()), (Config::default(), text.into()));
        }
    }

    #[test]
    fn a_reminder_setting_that_cannot_be_read_costs_none_of_the_others() {
        let read = |reminders: &str| {
            let text = format!(r#"{{"theme":"Dark","reminders":{reminders}}}"#);
            let c: Config = serde_json::from_str(&text).unwrap();
            assert_eq!(c.theme, ThemeChoice::Dark);
            c.reminders
        };
        let done = Reminders { on_done: true, ..Reminders::default() };
        assert_eq!(read(r#"{"on_done":true}"#), done);
        assert_eq!(read(r#"{"sound":{"Midi":5},"on_wait":"often","on_done":true,"smell":1}"#), done);
        let quiet = Reminders { sound: Sound::Off, toast: false, ..Reminders::default() };
        assert_eq!(read(r#"{"toast":false,"sound":"Off"}"#), quiet);
        for nonsense in ["null", "7", "[]", "{}"] {
            assert_eq!(read(nonsense), Reminders::default(), "{nonsense}");
        }
    }

    #[test]
    fn everything_survives_saving() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            terminal: Terminal::Custom { program: r"C:\w.exe".into(), args: vec!["{dir}".into()] },
            open_mode: OpenMode::NewTab,
            rail: Rail {
                size: 37,
                pages: vec![Overview, Launch, Restore, Recent, Find],
                hidden: vec![Restore],
            },
            window: Some([-1200, 40, 1000, 640]),
            reminders: Reminders { sound: Sound::File(r"D:\音效\叮.wav".into()), ..Reminders::default() },
            favorites: vec![r"E:\work\订单系统".into()],
            overview_layout: Layout::Free,
            overview_share: 0.625,
            overview_board: Some(Block::One(r"e:\work\订单系统".into())),
            notes: [(r"e:\work\订单系统".to_string(), "\"周五\" 上线".to_string())].into(),
            hidden_dirs: [r"e:\work\订单系统".to_string()].into(),
            panel: PanelSettings {
                on: true,
                edge: Edge::Right,
                place: Some([-5, 0, 7, 8]),
                scale: 1.25,
                delay_ms: 500,
            },
            search: SearchSettings {
                on: true,
                other: Some(vec![r"\Windows".into(), "node_modules".into()]),
                skipped: vec![r"E:\备份".into()],
                outside: vec![Outside { path: r"F:\".into(), serial: 7 }],
                in_explorer: true,
                hotkey_on: false,
                hotkey: "Ctrl+Shift+Space".parse().unwrap(),
            },
            remembered: [("App c:\\a.exe".to_string(), false)].into(),
            ..Config::default()
        };
        let file = dir.path().join("config.json");
        write_atomic(&file, &serde_json::to_vec_pretty(&config).unwrap()).unwrap();
        assert_eq!(load_or_default::<Config>(&file).value, config);

        let opened = Opened { times: [(PathBuf::from(r"E:\work\订单系统"), 5)].into() };
        let file = dir.path().join("opened.json");
        write_atomic(&file, &serde_json::to_vec(&opened).unwrap()).unwrap();
        assert_eq!(load_or_default::<Opened>(&file).value, opened);
    }
}
