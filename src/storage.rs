//! Where our own files live, and how they survive power loss and corruption.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::sleep;
use std::time::Duration;

use serde::de::DeserializeOwned;
use windows::Win32::System::SystemInformation::GetLocalTime;

/// The log is moved to `whereleft.log.1` once it grows past this.
const MAX_LOG: u64 = 1 << 20;

/// Files that are in use with defaults, although nobody has a copy of what is in them yet.
static UNKEPT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Must not be held while a file is read or written: that can take long, and others are saved meanwhile.
fn unkept() -> MutexGuard<'static, Vec<PathBuf>> {
    UNKEPT.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone)]
pub struct Paths {
    pub root: PathBuf,
}

impl Paths {
    /// `%LOCALAPPDATA%\whereleft`, or `WHERELEFT_DATA_DIR` when set.
    pub fn from_env() -> Self {
        let root = std::env::var_os("WHERELEFT_DATA_DIR").map(PathBuf::from).unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("whereleft")
        });
        Self { root }
    }

    pub fn config(&self) -> PathBuf {
        self.root.join("config.json")
    }

    pub fn opened(&self) -> PathBuf {
        self.root.join("opened.json")
    }

    /// What is on the launch page.
    pub fn launcher(&self) -> PathBuf {
        self.root.join("launcher.json")
    }

    pub fn workspaces(&self) -> PathBuf {
        self.root.join("workspaces.json")
    }

    /// Environments for isolated terminals.
    pub fn isolation(&self) -> PathBuf {
        self.root.join("isolation.json")
    }

    /// What there is on the drives.
    pub fn index(&self) -> PathBuf {
        self.root.join("index")
    }

    /// Saved searches and those of the past.
    pub fn searches(&self) -> PathBuf {
        self.root.join("searches.json")
    }

    /// What was opened from the search.
    pub fn searched(&self) -> PathBuf {
        self.root.join("searched.json")
    }

    /// The session in which the restore window has come up by itself.
    pub fn popup(&self) -> PathBuf {
        self.root.join("popup.json")
    }

    pub fn snapshots(&self) -> PathBuf {
        self.root.join("snapshots")
    }

    pub fn log(&self) -> PathBuf {
        self.root.join("whereleft.log")
    }
}

/// After a crash or power loss the file holds either the old or the new content, never a mix.
///
/// A file that `load` could neither use nor set aside is renamed to `.bad` first, and after a crash right then
/// that is all there is. As long as the renaming fails, so does this, and the file stays as it is.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let unfinished = with_suffix(path, ".tmp");
    let mut file = File::create(&unfinished)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    let is_unkept = unkept().iter().any(|other| other == path);
    if is_unkept {
        match fs::rename(path, with_suffix(path, ".bad")) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            // from now on the file is our own
            _ => unkept().retain(|other| other != path),
        }
    }
    fs::rename(&unfinished, path)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

pub struct Loaded<T> {
    pub value: T,
    /// The file was unreadable: defaults are in use, and it is set aside before anything is saved over it.
    pub recovered: bool,
    /// Something in the file was unreadable, and has its default. There is a copy of the file before anything is
    /// saved over it.
    pub is_incomplete: bool,
}

impl<T> From<T> for Loaded<T> {
    /// Nothing is wrong with it.
    fn from(value: T) -> Self {
        Self { value, recovered: false, is_incomplete: false }
    }
}

pub fn load_or_default<T: DeserializeOwned + Default>(path: &Path) -> Loaded<T> {
    load(path, |bytes| Some((serde_json::from_slice(bytes).ok()?, true)))
}

/// `read_it` makes something of the file, and says whether that is all of it.
pub fn load<T: Default>(path: &Path, read_it: impl Fn(&[u8]) -> Option<(T, bool)>) -> Loaded<T> {
    // a virus scanner or a backup may have it for a moment
    let is_busy = |read: &io::Result<_>| matches!(read, Err(e) if e.kind() != io::ErrorKind::NotFound);
    let mut read = fs::read(path);
    for _ in 0..20 {
        if !is_busy(&read) {
            break;
        }
        sleep(Duration::from_millis(100));
        read = fs::read(path);
    }
    let bad = with_suffix(path, ".bad");
    let (loaded, is_kept) = match read {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return T::default().into(),
        // there may be nothing wrong with it, so it stays where it is until something is saved
        Err(_) => (Loaded { recovered: true, ..T::default().into() }, false),
        Ok(bytes) => match read_it(&bytes) {
            None => (Loaded { recovered: true, ..T::default().into() }, fs::rename(path, bad).is_ok()),
            // what is still good is saved over it soon
            Some((value, false)) => {
                (Loaded { is_incomplete: true, ..value.into() }, fs::copy(path, bad).is_ok())
            }
            Some((value, true)) => (value.into(), true),
        },
    };
    let mut unkept = unkept();
    unkept.retain(|other| other != path);
    if !is_kept {
        unkept.push(path.to_path_buf());
    }
    loaded
}

/// Never pass window titles or command lines: they can contain secrets.
pub fn log(paths: &Paths, message: &str) {
    let file = paths.log();
    if fs::metadata(&file).is_ok_and(|m| m.len() >= MAX_LOG) {
        let _ = fs::rename(&file, with_suffix(&file, ".1"));
    }
    let now = unsafe { GetLocalTime() };
    let line = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} {message}\n",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
    );
    let _ = fs::create_dir_all(&paths.root);
    // losing a log line must never get in the user's way
    if let Ok(mut out) = OpenOptions::new().create(true).append(true).open(&file) {
        let _ = out.write_all(line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::fs;

    type Map = BTreeMap<String, i32>;

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn replaces_existing_file_and_creates_missing_folders() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("new").join("config.json");
        write_atomic(&file, b"a longer first version").unwrap();
        write_atomic(&file, b"second").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"second");
        assert_eq!(names(file.parent().unwrap()), ["config.json"]);
    }

    #[test]
    fn interrupted_write_keeps_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.json");
        write_atomic(&file, br#"{"a":1}"#).unwrap();
        fs::write(dir.path().join("config.json.tmp"), br#"{"a":2,"unfinished and much longer"#).unwrap();

        let loaded = load_or_default::<Map>(&file);
        assert_eq!((loaded.value["a"], loaded.recovered), (1, false));

        write_atomic(&file, br#"{"a":3}"#).unwrap();
        assert_eq!(load_or_default::<Map>(&file).value["a"], 3);
        assert_eq!(names(dir.path()), ["config.json"]);
    }

    #[test]
    fn corrupt_file_is_renamed_and_defaults_used() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.json");
        fs::write(&file, br#"{"a":"#).unwrap();
        let loaded = load_or_default::<Map>(&file);
        assert!(loaded.recovered && loaded.value.is_empty());
        assert_eq!(names(dir.path()), ["config.json.bad"]);
        assert_eq!(fs::read(dir.path().join("config.json.bad")).unwrap(), br#"{"a":"#);
        // the next start is an ordinary first start
        assert!(!load_or_default::<Map>(&file).recovered);
    }

    #[test]
    fn a_file_that_is_busy_for_a_moment_is_not_taken_for_a_broken_one() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.json");
        fs::write(&file, br#"{"a":1}"#).unwrap();
        // the way a virus scanner or a backup holds it
        let held = OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            drop(held);
        });
        let loaded = load_or_default::<Map>(&file);
        release.join().unwrap();
        assert_eq!((loaded.value.get("a"), loaded.recovered), (Some(&1), false));
        assert_eq!(names(dir.path()), ["config.json"]);
    }

    #[test]
    fn a_file_that_stays_busy_is_kept_when_something_is_saved() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (file, bad) = (dir.path().join("config.json"), dir.path().join("config.json.bad"));
        fs::write(&file, br#"{"a":1}"#).unwrap();
        let held = OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
        let loaded = load_or_default::<Map>(&file);
        assert!(loaded.recovered && loaded.value.is_empty());
        assert_eq!(names(dir.path()), ["config.json"]);
        assert!(write_atomic(&file, br#"{"a":2}"#).is_err());
        drop(held);
        assert_eq!(fs::read(&file).unwrap(), br#"{"a":1}"#);

        write_atomic(&file, br#"{"a":2}"#).unwrap();
        assert_eq!(fs::read(&bad).unwrap(), br#"{"a":1}"#);
        assert_eq!(fs::read(&file).unwrap(), br#"{"a":2}"#);
        // only what could not be read is worth keeping
        write_atomic(&file, br#"{"a":3}"#).unwrap();
        assert_eq!(fs::read(&bad).unwrap(), br#"{"a":1}"#);
        assert_eq!(fs::read(&file).unwrap(), br#"{"a":3}"#);
        assert_eq!(names(dir.path()), ["config.json", "config.json.bad"]);
    }

    #[test]
    fn a_file_that_can_be_read_after_all_is_not_set_aside() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("isolation.json");
        fs::write(&file, br#"{"a":1}"#).unwrap();
        let held = OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
        assert!(load_or_default::<Map>(&file).recovered);
        drop(held);
        assert_eq!(load_or_default::<Map>(&file).value["a"], 1);
        write_atomic(&file, br#"{"a":2}"#).unwrap();
        assert_eq!(names(dir.path()), ["isolation.json"]);
    }

    #[test]
    fn a_file_is_not_replaced_while_it_cannot_be_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (file, bad) = (dir.path().join("config.json"), dir.path().join("config.json.bad"));
        for (text, can_be_read) in [("nonsense", false), ("some of it", true)] {
            fs::write(&file, text).unwrap();
            // nothing can get this name
            fs::create_dir(&bad).unwrap();
            fs::write(bad.join("x"), "x").unwrap();
            let loaded = load(&file, |_| can_be_read.then_some(((), false)));
            assert_eq!((loaded.recovered, loaded.is_incomplete), (!can_be_read, can_be_read));
            assert!(write_atomic(&file, b"new").is_err(), "{text}");
            assert_eq!(fs::read_to_string(&file).unwrap(), text);

            fs::remove_dir_all(&bad).unwrap();
            write_atomic(&file, b"new").unwrap();
            assert_eq!(fs::read_to_string(&bad).unwrap(), text);
            assert_eq!(fs::read(&file).unwrap(), b"new");
            fs::remove_file(&bad).unwrap();
        }
    }

    #[test]
    fn missing_file_is_a_normal_first_start() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = load_or_default::<Map>(&dir.path().join("none").join("config.json"));
        assert!(!loaded.recovered && loaded.value.is_empty());
    }

    #[test]
    fn log_appends_and_keeps_one_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths { root: dir.path().join("whereleft") };
        log(&paths, "first");
        log(&paths, "second");
        let text = fs::read_to_string(paths.log()).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with(" first") && lines[1].ends_with(" second"));

        for round in ["one", "two"] {
            fs::write(paths.log(), vec![b'x'; MAX_LOG as usize]).unwrap();
            log(&paths, round);
            assert_eq!(names(&paths.root), ["whereleft.log", "whereleft.log.1"]);
            assert!(fs::read_to_string(paths.log()).unwrap().ends_with(&format!(" {round}\n")));
            assert_eq!(fs::metadata(paths.log().with_extension("log.1")).unwrap().len(), MAX_LOG);
        }
    }
}
