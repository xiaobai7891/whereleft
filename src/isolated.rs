//! An isolated terminal while it is open. Two copies of this program work on it: one in the console the terminal
//! shows, and one under the account of the environment, next to the shell. They pass on keys and screen.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use crate::config::Config;
use crate::isolation::{Access, Entry, Environment, Isolation, Shell, real_path};
use crate::relay::{Keys, Screen, Setup, Size};
use crate::storage::{Paths, load_or_default};
use crate::text::{self, Lang, Text, t};
use crate::watch;
use crate::win::console::Console;
use crate::win::{account, acl, confine, desktop, locale, pipe, pty, secret};

/// Followed by an account and a `Shell`. The project is the folder it is started in.
pub const OUTSIDE: &str = "--isolated-terminal";
/// Followed by the name the pipes begin with.
pub const INSIDE: &str = "--isolated-inside";

/// Keys, screen and everything else, in the order in which both sides connect them.
const PIPES: [&str; 3] = ["keys", "screen", "control"];

/// Long enough for Esc not to become part of what follows it.
const AFTER_ESC: Duration = Duration::from_millis(20);

/// Returns the exit code of the shell.
pub fn outside(account: &str, shell: &str) -> i32 {
    let Ok(console) = Console::join().map(Arc::new) else { return 1 };
    let ended = run_outside(&console, account, shell.parse().unwrap_or_default());
    if let Err(error) = &ended {
        let _ = console.write(format!("whereleft: {error}\r\n").as_bytes());
    }
    console.leave();
    ended.map_or(1, |code| code as i32)
}

fn run_outside(console: &Arc<Console>, account: &str, shell: Shell) -> io::Result<u32> {
    let paths = Paths::from_env();
    let lang = Lang::pick(load_or_default::<Config>(&paths.config()).value.language);
    let mut all = load_or_default::<Isolation>(&paths.isolation()).value;
    let missing = || io::Error::other(t(lang, Text::NotIsolated));
    let environment = all.get(account).filter(|environment| environment.is_ready()).ok_or_else(missing)?;
    let dir = real_path(&std::env::current_dir()?).map_err(|_| missing())?;
    let project = environment.project(&dir).filter(|_| environment.is_open(&dir)).ok_or_else(missing)?;
    let password = secret::reveal(&environment.password).ok_or_else(missing)?;

    let shown = environment.drive.map_or_else(|| dir.clone(), |letter| format!(r"{letter}:\").into());
    let header = text::isolated_header(lang, &environment.name, &shown, &dir);
    let title = dir.file_name().unwrap_or(dir.as_os_str()).to_string_lossy().into_owned();
    let mut passing = Screen::new(t(lang, Text::IsolatedMark));
    console.write(&passing.pass(format!("\x1b]0;{title}\x07{header}\r\n\r\n").as_bytes()))?;

    let user = account::current_user()?;
    let name = format!("whereleft-{}", secret::random::<4>().map(|part| format!("{part:08x}")).concat());
    let listen = |i: usize, is_outgoing| {
        pipe::listen(&format!("{name}-{}", PIPES[i]), is_outgoing, &user, &environment.user)
    };
    let pipes = || Ok((listen(0, true)?, listen(1, false)?, listen(2, true)?));
    let (keys, screen, mut control) =
        pipes().map_err(|error: io::Error| io::Error::new(error.kind(), format!("pipes: {error}")))?;
    desktop::admit(&environment.user, environment.shows_windows)?;
    let process = confine::start_as(environment, &password, &user, &[INSIDE.into(), name.clone()])?;
    let process = Arc::new(process);
    // if it ends before it is there, nobody else would ever connect
    let is_connected = Arc::new(AtomicBool::new(false));
    let (watched, connected) = (process.clone(), is_connected.clone());
    thread::spawn(move || {
        let _ = watched.wait();
        for (i, end) in PIPES.iter().enumerate().filter(|_| !connected.load(Ordering::Acquire)) {
            let _ = pipe::connect(&format!("{name}-{end}"), i == 1);
        }
    });
    for pipe in [&keys, &screen, &control] {
        pipe::accept(pipe, process.id).map_err(|_| io::Error::other(t(lang, Text::IsolatedFailed)))?;
    }
    is_connected.store(true, Ordering::Release);

    let setup = Setup {
        drive: environment.drive,
        project: project.sid.clone(),
        account: environment.user.clone(),
        group: environment.group.clone(),
        user,
        shows_windows: environment.shows_windows,
        shell: shell.command(),
        title,
        variables: variables(environment),
        locale: environment.locale.clone().unwrap_or_else(locale::current),
        speaks_it: environment.locale.is_some(),
        path: environment.program_dirs(),
        size: console.size()?,
        console: environment.programs.iter().find(|program| program.ends_with(pty::HOST)).cloned(),
        dir,
    };
    send(&mut control, &setup)?;
    let size = setup.size;
    let encoder = Keys::new(setup.console.is_some());
    let (input, answers) = (console.clone(), keys.try_clone()?);
    thread::spawn(move || pass_input(&input, keys, control, size, encoder));
    show(console, screen, passing, answers)?;
    process.wait()
}

/// What programs in there are told by variables. Those of the user come last and win.
fn variables(environment: &Environment) -> Vec<(String, String)> {
    let mut variables: Vec<(String, String)> = [
        // the files belong to the user, and git only trusts those of the account it runs under
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "safe.directory"),
        ("GIT_CONFIG_VALUE_0", "*"),
        ("COLORTERM", "truecolor"),
        // Git Bash would go to its own folder
        ("CHERE_INVOKING", "1"),
    ]
    .map(|(name, value)| (name.into(), value.into()))
    .into();
    // by which programs know what the terminal can do
    let known = ["WT_SESSION", "WT_PROFILE_ID"].into_iter();
    variables.extend(known.filter_map(|name| Some((name.to_string(), std::env::var(name).ok()?))));
    if let Some(locale) = &environment.locale {
        variables.push(("LANG".into(), format!("{}.UTF-8", locale.replace('-', "_"))));
    }
    variables.extend(environment.time_zone.iter().map(|zone| ("TZ".to_string(), zone.clone())));
    let own = environment.variables.iter();
    variables.extend(own.filter_map(|own| Some((own.name.clone(), secret::reveal(&own.value)?))));
    variables
}

fn send(control: &mut File, message: &impl serde::Serialize) -> io::Result<()> {
    let line = serde_json::to_string(message)? + "\n";
    control.write_all(line.as_bytes())
}

fn pass_input(
    console: &Console,
    mut keys: File,
    mut control: File,
    mut size: Size,
    mut encoder: Keys,
) -> io::Result<()> {
    loop {
        let events = console.read()?;
        let now = console.size()?;
        if events.is_resized && now != size {
            size = now;
            send(&mut control, &size)?;
        }
        let mut bytes = encoder.encode(&events.keys);
        if let Some(is_focused) = events.is_focused.filter(|_| encoder.is_exact()) {
            bytes.extend(if is_focused { b"\x1b[I" } else { b"\x1b[O" });
        }
        keys.write_all(&bytes)?;
        if bytes.ends_with(b"\x1b") {
            thread::sleep(AFTER_ESC);
        }
    }
}

/// Until the other side is gone.
fn show(console: &Console, mut screen: File, mut passing: Screen, mut answers: File) -> io::Result<()> {
    let mut buffer = vec![0; 65536];
    let mut is_text = false;
    loop {
        let count = match screen.read(&mut buffer) {
            Ok(0) | Err(_) => return Ok(()),
            Ok(count) => count,
        };
        let bytes = passing.pass(&buffer[..count]);
        if std::mem::take(&mut passing.is_asking) {
            // before the terminal answers whatever else it is asked: the console stops waiting then
            let (column, row) = console.cursor()?;
            let answer = format!("\x1b[{};{}R", row + 1, column + 1);
            // in one piece, or it is taken for keys
            answers.write_all(answer.as_bytes())?;
        }
        if passing.wants_text() != is_text {
            is_text = !is_text;
            console.set_text(is_text)?;
        }
        console.write(&bytes)?;
    }
}

/// Returns the exit code of the shell.
pub fn inside(name: &str) -> i32 {
    confine::prepare();
    let connect = |i: usize| pipe::connect(&format!("{name}-{}", PIPES[i]), i == 1);
    let (Ok(keys), Ok(mut screen), Ok(control)) = (connect(0), connect(1), connect(2)) else { return 1 };
    match run_inside(keys, &screen, control) {
        Ok(code) => code as i32,
        Err(error) => {
            let _ = write!(screen, "whereleft: {error}\r\n");
            1
        }
    }
}

fn run_inside(mut keys: File, screen: &File, control: File) -> io::Result<u32> {
    let mut control = BufReader::new(control);
    let mut line = String::new();
    control.read_line(&mut line)?;
    let mut setup: Setup = serde_json::from_str(&line)?;
    let dir = match setup.drive {
        Some(letter) => {
            confine::map_drive(letter, &setup.dir)
                .map_err(|error| io::Error::new(error.kind(), format!("{letter}: {error}")))?;
            PathBuf::from(format!(r"{letter}:\"))
        }
        None => setup.dir.clone(),
    };
    // without them only the notifications are missing
    let _ = show_records(&setup.user);
    let _ = show_moved(&setup.user);
    locale::set(&setup.locale, setup.speaks_it)
        .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", setup.locale)))?;
    setup.variables.push(("PATH".into(), longer_path(&setup.path)));
    let (shell, mut keys_in, mut screen_out) = confine::start(&setup, &dir)?;

    let shell = Arc::new(shell);
    let resized = Arc::downgrade(&shell);
    thread::spawn(move || {
        for line in control.lines().map_while(Result::ok) {
            if let (Ok(size), Some(shell)) = (serde_json::from_str::<Size>(&line), resized.upgrade()) {
                shell.resize(size);
            }
        }
    });
    thread::spawn(move || {
        let _ = io::copy(&mut keys, &mut keys_in);
        // the terminal was closed, and everything in here ends with it
        std::process::exit(1);
    });
    let mut screen = screen.try_clone()?;
    let shown = thread::spawn(move || io::copy(&mut screen_out, &mut screen));
    let code = shell.wait()?;
    drop(shell);
    let _ = shown.join();
    Ok(code)
}

/// The user may read what Claude Code writes down about its sessions, to be told which of them waits.
fn show_records(user: &str) -> io::Result<()> {
    let dir = PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(watch::RECORDS);
    fs::create_dir_all(&dir)?;
    // the folder around it is only looked at, to see that it is not a link
    let around = dir.parent().unwrap_or(&dir);
    for (dir, access) in [(around, Access::Look), (&dir, Access::Read)] {
        let entries = [Entry { who: user.into(), access }];
        acl::change(dir, &entries, &entries, &[], &mut |_| true)?;
    }
    Ok(())
}

/// Many programs make a file in the folder for temporary ones and move it to where it belongs. Its access list comes
/// along, and the user has to be in it.
fn show_moved(user: &str) -> io::Result<()> {
    let dir = real_path(&std::env::temp_dir()).map_err(|_| io::ErrorKind::NotFound)?;
    acl::change_from_now_on(&dir, &Entry { who: user.into(), access: Access::Change })
}

/// What was installed in the environment comes after the programs of the system, and the tools of the user last.
fn longer_path(dirs: &[PathBuf]) -> String {
    let var = |name| std::env::var_os(name).unwrap_or_default();
    let installed = [("APPDATA", "npm"), ("USERPROFILE", r".local\bin")];
    let installed = installed.map(|(name, dir)| PathBuf::from(var(name)).join(dir));
    let system = var("PATH");
    let all = std::env::split_paths(&system).chain(installed).chain(dirs.iter().cloned());
    let is_plain = |path: &PathBuf| !path.as_os_str().is_empty() && !path.to_string_lossy().contains('"');
    let joined = std::env::join_paths(all.filter(is_plain)).unwrap_or(system.clone());
    joined.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tools_come_after_the_system() {
        let path = longer_path(&[r"C:\Users\me\.local\bin".into(), "".into()]);
        assert!(path.ends_with(r";C:\Users\me\.local\bin"), "{path}");
        assert!(path.to_lowercase().contains(r"\system32;"));
    }
}
