//! Sets up isolated environments from the command line, for trying it in a virtual machine. Changes accounts
//! and access lists of this computer.

use std::path::Path;
use std::time::Instant;

use whereleft::isolating::{Isolating, TASK, Trouble, run_task};
use whereleft::storage::Paths;
use whereleft::terminal::{OpenMode, Terminal, build_launches, detect, isolate};
use whereleft::win::launch::spawn;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if let [TASK, task] = args[..] {
        std::process::exit(run_task(task));
    }
    let mut isolating = Isolating::load(&Paths::from_env());
    isolating.programs[0] = std::env::current_exe().expect("a program").with_file_name("whereleft.exe");
    let start = Instant::now();
    let mut files = 0;
    let mut progress = |count| {
        files = count;
        true
    };
    let result = match args[..] {
        ["create", name] => isolating.create(name).map(|account| println!("{account}")),
        ["remove", account] => isolating.remove(account, &mut progress),
        ["allow", account, dir] => {
            isolating.allow(account, Path::new(dir), &mut progress).map(|dir| println!("{}", dir.display()))
        }
        ["open", account, shell, ref dirs @ ..] => {
            let dirs: Vec<_> = dirs
                .iter()
                .map(|dir| isolating.allow(account, Path::new(dir), &mut progress).expect("a project"))
                .collect();
            let terminal = match shell {
                "cmd" => Terminal::Cmd,
                "git-bash" => Terminal::GitBash,
                _ => Terminal::WindowsTerminal { profile: None },
            };
            let (mode, found) = (OpenMode::NewTab, detect());
            let launches = build_launches(&terminal, mode, &dirs, &found).expect("a terminal");
            let (account, exe) = (account.to_string(), &isolating.programs[0]);
            let launches = isolate(launches, &terminal, &vec![Some(&account); dirs.len()], exe, &found);
            launches.iter().for_each(|launch| spawn(launch).expect("a start"));
            Ok(())
        }
        ["withdraw", account, dir] => isolating.withdraw(account, Path::new(dir)),
        ["stop", account, dir] => {
            // as if the power failed after a few files
            let mut fail = |_| std::process::exit(7);
            isolating.allow(account, Path::new(dir), &mut fail).map(|_| ())
        }
        ["recover"] => isolating.recover(),
        ["password", account] => {
            let environment = isolating.all.get(account).expect("an environment");
            println!("{}", whereleft::win::secret::reveal(&environment.password).expect("a password"));
            Ok::<(), Trouble>(())
        }
        _ => {
            for environment in &isolating.all.environments {
                println!("{} {} {}", environment.account, environment.user, environment.group);
                environment
                    .projects
                    .iter()
                    .for_each(|p| println!("  project {} {}", p.path.display(), p.sid));
                for place in &environment.places {
                    println!("  {} {} {:?}", place.is_settled, place.path.display(), place.entries);
                }
            }
            Ok(())
        }
    };
    println!("{result:?}, more than {files} files, {} ms", start.elapsed().as_millis());
}
