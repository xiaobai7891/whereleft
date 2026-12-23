//! Opens dozens of real terminal windows and checks which folder they land in. Best run in a virtual machine.
//! `cargo test --test launch_dirs -- --ignored --test-threads=1`

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;
use std::time::{Duration, Instant};

use whereleft::terminal::{FoundTerminals, LaunchSpec, OpenMode, Terminal, build_launches, detect};
use whereleft::win::launch::spawn;

const AWKWARD: [&str; 8] = ["中文 空格", "A;B", "A;;B", ";项目", "A&B 100%", "中文😀", "it's (1)", "a^b!c"];

fn probe() -> PathBuf {
    let exe = Path::new(env!("CARGO_MANIFEST_DIR")).join(r"target\debug\examples\cwd_probe.exe");
    assert!(exe.is_file(), "run `cargo build --example cwd_probe` first");
    exe
}

struct Fixture {
    root: tempfile::TempDir,
    dirs: Vec<PathBuf>,
    found: FoundTerminals,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut dirs: Vec<PathBuf> = AWKWARD.iter().map(|name| root.path().join(name)).collect();
        for dir in &dirs {
            std::fs::create_dir(dir).unwrap();
        }
        dirs.push(r"C:\".into());
        Self { root, dirs, found: detect() }
    }

    fn out(&self, i: usize) -> PathBuf {
        self.root.path().join(format!("{i}.txt"))
    }

    /// Every folder must be reported by the probe that was started for it.
    fn check(&self, label: &str) {
        let mut wrong = Vec::new();
        for (i, dir) in self.dirs.iter().enumerate() {
            let actual = wait_for(&self.out(i));
            // PowerShell reports long names even when it was started with a short one such as ADMINI~1
            let real = |path: &Path| path.canonicalize().unwrap();
            if actual.as_ref().map(|path| real(Path::new(path))) != Some(real(dir)) {
                wrong.push(format!("{label}: expected {} got {actual:?}", dir.display()));
            }
            let _ = std::fs::remove_file(self.out(i));
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}

fn wait_for(file: &Path) -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        match std::fs::read_to_string(file) {
            Ok(text) if !text.is_empty() => return Some(text),
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    None
}

/// All its windows share one process, so a crash caused here would close the tabs people are working in.
fn refuse_if_windows_terminal_is_in_use() {
    static CHECKED: Once = Once::new();
    CHECKED.call_once(|| {
        let list =
            Command::new("tasklist").args(["/fi", "imagename eq WindowsTerminal.exe"]).output().unwrap();
        let running = String::from_utf8_lossy(&list.stdout).contains("WindowsTerminal.exe");
        assert!(!running, "close Windows Terminal first; run this from another console");
    });
}

fn command(probe: &Path, out: &Path) -> [OsString; 2] {
    [probe.into(), out.into()]
}

#[test]
#[ignore = "opens windows"]
fn windows_terminal_new_windows() {
    refuse_if_windows_terminal_is_in_use();
    let f = Fixture::new();
    let terminal = Terminal::WindowsTerminal { profile: None };
    let specs = build_launches(&terminal, OpenMode::NewWindow, &f.dirs, &f.found).unwrap();
    for (i, mut spec) in specs.into_iter().enumerate() {
        spec.args.extend(command(&probe(), &f.out(i)));
        spawn(&spec).unwrap();
    }
    f.check("new window");
}

#[test]
#[ignore = "opens windows"]
fn windows_terminal_tabs_in_one_launch() {
    refuse_if_windows_terminal_is_in_use();
    let f = Fixture::new();
    let guid = f.found.wt_profiles.first().map(|p| p.guid.clone());
    let terminal = Terminal::WindowsTerminal { profile: guid };
    let mut specs = build_launches(&terminal, OpenMode::NewTab, &f.dirs, &f.found).unwrap();
    assert_eq!(specs.len(), 1);
    // the probes stay a while: a window whose first tab ends at once closes before it has the others
    let stay = |tab| command(&probe(), &f.out(tab)).into_iter().chain(["20".into()]);
    let mut args = Vec::new();
    let mut tab = 0;
    for arg in specs[0].args.drain(..) {
        if arg == ";" {
            args.extend(stay(tab));
            tab += 1;
        }
        args.push(arg);
    }
    args.extend(stay(tab));
    spawn(&LaunchSpec { args, ..specs.remove(0) }).unwrap();
    f.check("tabs");
}

#[test]
#[ignore = "opens windows"]
fn plain_shells() {
    let f = Fixture::new();
    for terminal in [Terminal::Pwsh, Terminal::WindowsPowerShell, Terminal::Cmd] {
        let Ok(specs) = build_launches(&terminal, OpenMode::NewWindow, &f.dirs, &f.found) else {
            continue;
        };
        for (i, mut spec) in specs.into_iter().enumerate() {
            let [probe, out] = command(&probe(), &f.out(i));
            if terminal == Terminal::Cmd {
                spec.args.extend(["/d".into(), "/c".into(), probe, out]);
            } else {
                let quote = |s: OsString| format!("'{}'", s.to_str().unwrap().replace('\'', "''"));
                let run = format!("& {} {}", quote(probe), quote(out));
                spec.args.extend(["-NoProfile".into(), "-Command".into(), run.into()]);
            }
            spawn(&spec).unwrap();
        }
        f.check(&format!("{terminal:?}"));
    }
}

#[test]
#[ignore = "opens windows"]
fn git_bash() {
    let f = Fixture::new();
    let Ok(specs) = build_launches(&Terminal::GitBash, OpenMode::NewWindow, &f.dirs, &f.found) else {
        return;
    };
    for (i, mut spec) in specs.into_iter().enumerate() {
        let unix = |s: OsString| format!("'{}'", s.to_str().unwrap().replace('\\', "/"));
        let [probe, out] = command(&probe(), &f.out(i));
        spec.args.extend(["-c".into(), format!("{} {}", unix(probe), unix(out)).into()]);
        spawn(&spec).unwrap();
    }
    f.check("git bash");
}
