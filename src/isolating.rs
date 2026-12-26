//! Setting up environments for isolated terminals and taking them apart again. Everything is written down before
//! it is done, so that nothing is forgotten when the computer stops in the middle of it.

use std::fmt::Write;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_CANCELLED};

use crate::history::path_key;
use crate::isolated;
use crate::isolation::{
    ACCOUNT_PREFIX, DirList, Environment, Isolation, Project, Protected, Refusal, Step, real_path,
    usual_tools,
};
use crate::storage::{Paths, load_or_default, log};
use crate::win::{account, acl, error_code, launch, process, pty, secret};

/// Followed by a `Task`, for the copy of the program that is started as administrator.
pub const TASK: &str = "--isolation-task";

/// Is told how many files have been done and says whether to go on.
pub type Progress<'a> = &'a mut dyn FnMut(u64) -> bool;

/// Something that takes a while.
#[derive(Clone, Debug, PartialEq)]
pub enum Work {
    Creating,
    Removing,
    /// How many files of the folder have been done.
    Allowing(PathBuf, u64),
    TakingBack,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Trouble {
    Refused(Refusal),
    /// There is no such environment.
    Unknown,
    /// Some of its terminals are open.
    InUse,
    Cancelled,
    Os(u32),
}

impl From<io::Error> for Trouble {
    fn from(error: io::Error) -> Self {
        match error_code(&error) {
            code if code == ERROR_CANCELLED.0 => Self::Cancelled,
            code => Self::Os(code),
        }
    }
}

/// What may need an administrator.
#[derive(Serialize, Deserialize)]
enum Task {
    /// The password is encrypted for this computer.
    Create {
        account: String,
        password: String,
    },
    Remove {
        account: String,
    },
    Change(Vec<Step>),
}

impl Task {
    fn run(&self) -> io::Result<()> {
        let is_ours = |account: &str| account.starts_with(ACCOUNT_PREFIX);
        match self {
            Self::Create { account, password } if is_ours(account) => {
                account::create(account, &secret::reveal(password).ok_or(io::ErrorKind::InvalidData)?)
            }
            Self::Remove { account } if is_ours(account) => account::remove(account),
            Self::Create { .. } | Self::Remove { .. } => Err(io::ErrorKind::InvalidInput.into()),
            Self::Change(steps) => {
                steps.iter().try_for_each(|step| acl::change(&step.path, &step.old, &step.new, &mut |_| true))
            }
        }
    }

    fn run_as_admin(&self) -> io::Result<()> {
        if launch::is_admin() {
            return self.run();
        }
        match launch::run_as_admin(&[TASK.into(), serde_json::to_string(self)?])? {
            0 => Ok(()),
            code => Err(io::Error::from_raw_os_error(code as i32)),
        }
    }
}

/// The exit code of the copy that was started as administrator.
pub fn run_task(task: &str) -> i32 {
    let run = |task: Task| task.run();
    match serde_json::from_str(task).map_err(io::Error::from).and_then(run) {
        Ok(()) => 0,
        // whatever has no number is a mistake in the task itself
        Err(error) => Some(error_code(&error) as i32).filter(|code| *code != 0).unwrap_or(-1),
    }
}

/// The only one that writes `isolation.json`.
pub struct Isolating {
    paths: Paths,
    protected: Protected,
    /// What runs in the terminals before the shell does: this program and the console.
    pub programs: Vec<PathBuf>,
    /// Whether everybody can see a folder anyway.
    is_open: fn(&Path) -> bool,
    pub all: Isolation,
}

impl Isolating {
    pub fn load(paths: &Paths) -> Self {
        let loaded = load_or_default::<Isolation>(&paths.isolation());
        if loaded.recovered {
            log(paths, "isolation.json was unreadable");
        }
        let protected = Protected::current(&paths.root);
        let programs = std::env::current_exe().ok().into_iter().chain(copy_console(paths));
        let programs = programs.filter_map(|program| real_path(&program).ok()).collect();
        Self { paths: paths.clone(), protected, programs, is_open: acl::is_open, all: loaded.value }
    }

    fn save(&self) -> Result<(), Trouble> {
        Ok(self.all.save(&self.paths.isolation())?)
    }

    fn get(&mut self, account: &str) -> Result<&mut Environment, Trouble> {
        self.all.get(account).ok_or(Trouble::Unknown)
    }

    /// Returns the name of the account.
    pub fn create(&mut self, name: &str) -> Result<String, Trouble> {
        let is_taken = |account: &String| self.all.environments.iter().any(|other| other.account == *account);
        let account = loop {
            let account = format!("{ACCOUNT_PREFIX}{:04x}", secret::random::<1>()[0] & 0xffff);
            if !is_taken(&account) {
                break account;
            }
        };
        let password = new_password();
        let locked = |text: Option<String>| text.ok_or(io::Error::from(io::ErrorKind::Unsupported));
        self.all.environments.push(Environment {
            name: name.into(),
            account: account.clone(),
            password: locked(secret::protect(&password))?,
            drive: Some('W'),
            ..Environment::default()
        });
        self.save()?;
        let task = Task::Create {
            account: account.clone(),
            password: locked(secret::protect_for_computer(&password))?,
        };
        let created = task.run_as_admin().and_then(|()| account::ids(&account));
        match created {
            Ok((user, group)) => {
                let environment = self.get(&account)?;
                (environment.user, environment.group) = (user, group);
                self.save()?;
                Ok(account)
            }
            Err(error) => {
                self.all.environments.retain(|environment| environment.account != account);
                self.save()?;
                Err(error.into())
            }
        }
    }

    /// Together with everything that was entered anywhere. Its terminals have to be closed.
    pub fn remove(&mut self, account: &str, progress: Progress) -> Result<(), Trouble> {
        if self.is_in_use(account) {
            return Err(Trouble::InUse);
        }
        let environment = self.get(account)?;
        let projects = std::mem::take(&mut environment.projects);
        environment.tools.clear();
        environment.writable.clear();
        environment.hidden.clear();
        environment.programs.clear();
        let user = environment.user.clone();
        if environment.is_ready() {
            for project in &projects {
                hand_over(&project.path, &user);
            }
        }
        self.save()?;
        self.settle(account, progress)?;
        Task::Remove { account: account.into() }.run_as_admin()?;
        self.all.environments.retain(|environment| environment.account != account);
        self.save()
    }

    /// Whether one of its terminals is open.
    fn is_in_use(&self, account: &str) -> bool {
        let names = self.programs.iter().filter_map(|program| program.file_name()?.to_str());
        let running = process::pids_of(&names.collect::<Vec<_>>()).into_iter().filter_map(process::look_at);
        running
            .filter_map(|process| process.args)
            .any(|args| args.windows(2).any(|pair| pair[0] == isolated::OUTSIDE && pair[1] == account))
    }

    /// Lets the environment change this folder. Returns its real path.
    pub fn allow(&mut self, account: &str, dir: &Path, progress: Progress) -> Result<PathBuf, Trouble> {
        let dir = self.check(dir)?;
        let programs = self.programs.clone();
        let environment = self.get(account)?;
        environment.programs = programs;
        let is_new = environment.project(&dir).is_none();
        if is_new {
            environment.projects.push(Project { path: dir.clone(), sid: new_sid() });
            self.save()?;
        }
        // also when it is there already: the project may have become a repository in the meantime
        let settled = self.settle(account, progress);
        if settled.is_err() && is_new {
            self.withdraw(account, &dir)?;
        }
        settled.map(|()| dir)
    }

    /// A folder that may be opened to an environment, by its real path.
    pub fn check(&self, dir: &Path) -> Result<PathBuf, Trouble> {
        let dir = real_path(dir).map_err(Trouble::Refused)?;
        let refusal = self.protected.refuse(&dir).or((!acl::has_lists(&dir)).then_some(Refusal::NoLists));
        refusal.map_or(Ok(dir), |refusal| Err(Trouble::Refused(refusal)))
    }

    pub fn withdraw(&mut self, account: &str, dir: &Path) -> Result<(), Trouble> {
        let environment = self.get(account)?;
        environment.projects.retain(|project| path_key(&project.path) != path_key(dir));
        hand_over(dir, &environment.user);
        self.save()?;
        self.settle(account, &mut |_| true)
    }

    /// The folders with the usual tools that are not in the environment yet and can be.
    pub fn new_tools(&self, account: &str) -> Vec<PathBuf> {
        let var = |name| std::env::var_os(name).unwrap_or_default();
        // where npm puts programs unless told otherwise, which this copy of `PATH` may not know yet
        let npm = PathBuf::from(var("APPDATA")).join("npm");
        let path: Vec<PathBuf> = std::env::split_paths(&var("PATH")).chain([npm]).collect();
        let found = usual_tools(var("USERPROFILE").as_ref(), var("LOCALAPPDATA").as_ref(), &path);
        let known = self.all.find(account).map_or(&[][..], |environment| &environment.tools);
        let is_new = |dir: &PathBuf| !known.iter().any(|other| path_key(other) == path_key(dir));
        found.iter().filter_map(|dir| self.check(dir).ok()).filter(is_new).collect()
    }

    pub fn add(
        &mut self,
        account: &str,
        list: DirList,
        dir: &Path,
        progress: Progress,
    ) -> Result<(), Trouble> {
        let dir = self.check(dir)?;
        let dirs = self.get(account)?.dirs_mut(list);
        if dirs.iter().any(|other| path_key(other) == path_key(&dir)) {
            return Ok(());
        }
        dirs.push(dir.clone());
        let settled = self.settle(account, progress);
        if settled.is_err() {
            self.take_away(account, list, &dir)?;
        }
        settled
    }

    pub fn take_away(&mut self, account: &str, list: DirList, dir: &Path) -> Result<(), Trouble> {
        self.get(account)?.dirs_mut(list).retain(|other| path_key(other) != path_key(dir));
        self.settle(account, &mut |_| true)
    }

    /// What was made in there by any of the environments belongs to the user from now on.
    pub fn take_over(&self, dir: &Path) {
        for environment in self.all.environments.iter().filter(|environment| environment.is_ready()) {
            hand_over(dir, &environment.user);
        }
    }

    /// For what is in no access list.
    pub fn set(&mut self, account: &str, change: impl FnOnce(&mut Environment)) -> Result<(), Trouble> {
        change(self.get(account)?);
        self.save()
    }

    /// What was interrupted is undone. Does nothing if all is well.
    pub fn recover(&mut self) -> Result<(), Trouble> {
        let accounts: Vec<String> = self.all.environments.iter().map(|e| e.account.clone()).collect();
        for account in accounts {
            let environment = self.get(&account)?;
            if !environment.is_ready() {
                self.remove(&account, &mut |_| true)?;
                continue;
            }
            let unfinished = environment.unfinished();
            let is_settled = environment.places.iter().all(|place| place.is_settled);
            for dir in &unfinished {
                self.withdraw(&account, dir)?;
            }
            if unfinished.is_empty() && !is_settled {
                self.settle(&account, &mut |_| true)?;
            }
        }
        Ok(())
    }

    /// Makes the access lists what they have to be.
    pub fn settle(&mut self, account: &str, progress: Progress) -> Result<(), Trouble> {
        let is_open = self.is_open;
        let environment = self.get(account)?;
        let mut wanted = environment.wanted(&is_open);
        wanted.retain(|place| place.path.exists());
        let mut steps = environment.steps(&wanted);
        // a file may have been replaced by a new version of it, without our entries
        for place in wanted.iter().filter(|place| place.path.is_file()) {
            if !steps.iter().any(|step| step.path == place.path) {
                let entries = place.entries.clone();
                steps.push(Step { path: place.path.clone(), old: entries.clone(), new: entries });
            }
        }
        let mut done = 0;
        for (i, step) in steps.iter().enumerate() {
            self.get(account)?.begin(step);
            self.save()?;
            let mut last = 0;
            let mut report = |count| {
                last = count;
                progress(done + count)
            };
            match acl::change(&step.path, &step.old, &step.new, &mut report) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    self.get(account)?.finish(&Step { new: vec![], ..step.clone() });
                }
                Err(error) if is_denied(&error) && !launch::is_admin() => {
                    return self.settle_as_admin(account, &steps[i..]);
                }
                result => {
                    result?;
                    self.get(account)?.finish(step);
                }
            }
            done += last;
        }
        self.save()
    }

    /// All at once, for a single question from Windows.
    fn settle_as_admin(&mut self, account: &str, steps: &[Step]) -> Result<(), Trouble> {
        let environment = self.get(account)?;
        let steps: Vec<Step> = steps.iter().filter(|step| step.path.exists()).cloned().collect();
        steps.iter().for_each(|step| environment.begin(step));
        self.save()?;
        let task = Task::Change(steps);
        task.run_as_admin()?;
        let Task::Change(steps) = task else { unreachable!() };
        let environment = self.get(account)?;
        steps.iter().for_each(|step| environment.finish(step));
        self.save()
    }
}

/// The console of Windows Terminal can only be used from its own folder by itself. While it is in use it cannot be
/// replaced, and the older one does as well.
fn copy_console(paths: &Paths) -> Option<PathBuf> {
    let (from, to) = (pty::terminal_dir()?.join(pty::HOST), paths.root.join(pty::HOST));
    let version =
        |file: &Path| fs::metadata(file).ok().and_then(|file| Some((file.len(), file.modified().ok()?)));
    if version(&from) != version(&to) {
        let copied = fs::create_dir_all(&paths.root).and_then(|()| fs::copy(&from, &to));
        if let Err(error) = copied {
            log(paths, &format!("{}: {error}", pty::HOST));
        }
    }
    to.is_file().then_some(to)
}

fn is_denied(error: &io::Error) -> bool {
    error_code(error) == ERROR_ACCESS_DENIED.0
}

/// What the account has created belongs to the user from now on. Git refuses to work with files of others.
fn hand_over(dir: &Path, account: &str) {
    if let Ok(me) = account::current_user() {
        let _ = acl::hand_over(dir, account, &me);
    }
}

/// Looks like that of an account somewhere, but there is none.
fn new_sid() -> String {
    secret::random::<4>().iter().fold("S-1-5-21".into(), |mut sid, part| {
        let _ = write!(sid, "-{part}");
        sid
    })
}

fn new_password() -> String {
    // the end is for rules that ask for all kinds of characters
    let random: String = secret::random::<8>().iter().map(|part| format!("{part:08x}")).collect();
    format!("{random}-Aa1!")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::isolation::{Access, Entry};

    /// Another start of the program. The folders around the one of the test are real and stay as they are.
    fn again(paths: &Paths) -> Isolating {
        Isolating { programs: vec![], is_open: |_| true, ..Isolating::load(paths) }
    }

    /// With an environment that has made-up identifiers instead of an account.
    fn start(root: &Path) -> Isolating {
        let mut isolating = again(&Paths { root: root.join("data") });
        isolating.all.environments.push(Environment {
            account: "whereleft-test".into(),
            user: new_sid(),
            group: new_sid(),
            ..Environment::default()
        });
        isolating
    }

    #[test]
    fn a_new_version_of_a_program_gets_its_entries_again() {
        let root = tempfile::tempdir().unwrap();
        let mut isolating = start(root.path());
        let (dir, tool) = (root.path().join("app"), root.path().join("tool.exe"));
        fs::create_dir(&dir).unwrap();
        fs::write(&tool, "1").unwrap();
        isolating.programs = vec![real_path(&tool).unwrap()];
        let group = isolating.all.environments[0].group.clone();
        for version in ["2", "3"] {
            isolating.allow("whereleft-test", &dir, &mut |_| true).unwrap();
            assert!(list(&tool).contains(&group));
            fs::remove_file(&tool).unwrap();
            fs::write(&tool, version).unwrap();
            assert!(!list(&tool).contains(&group));
        }
    }

    fn entries(isolating: &Isolating) -> Vec<(PathBuf, usize, bool)> {
        let places = &isolating.all.environments[0].places;
        places.iter().map(|place| (place.path.clone(), place.entries.len(), place.is_settled)).collect()
    }

    /// How the folder looks to the program that shows access lists.
    fn list(path: &Path) -> String {
        let out = std::process::Command::new("icacls").arg(path).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[test]
    fn a_project_is_opened_once_and_closed_without_a_trace() {
        let root = tempfile::tempdir().unwrap();
        let mut isolating = start(root.path());
        let dir = real_path(root.path()).unwrap().join("app");
        fs::create_dir_all(dir.join("src")).unwrap();
        let before = list(&dir);

        assert_eq!(isolating.allow("whereleft-test", &dir, &mut |_| true), Ok(dir.clone()));
        let sid = isolating.all.environments[0].projects[0].sid.clone();
        assert!(list(&dir).contains(&sid) && list(&dir.join("src")).contains(&sid));
        assert!(isolating.all.environments[0].places.iter().all(|place| place.is_settled));
        // later there is a repository
        fs::create_dir_all(dir.join(".git/hooks")).unwrap();
        isolating.allow("whereleft-test", &dir, &mut |_| true).unwrap();
        assert_eq!(isolating.all.environments[0].projects.len(), 1);
        assert!(list(&dir.join(".git/hooks")).contains("(DENY)"));

        // another copy of the program finds all of it
        let mut isolating = again(&isolating.paths);
        isolating.recover().unwrap();
        assert_eq!(isolating.all.environments[0].projects.len(), 1);
        isolating.withdraw("whereleft-test", &dir).unwrap();
        assert_eq!((list(&dir), entries(&isolating)), (before, vec![]));
        assert!(!list(&dir.join(".git/hooks")).contains("(DENY)"));
    }

    #[test]
    fn further_folders_come_and_go() {
        let root = tempfile::tempdir().unwrap();
        let mut isolating = start(root.path());
        let dir = real_path(root.path()).unwrap().join("tools");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("tool.exe"), "").unwrap();
        let before = list(&dir);
        for kind in [DirList::Tools, DirList::Writable, DirList::Hidden] {
            // the second time changes nothing
            for _ in 0..2 {
                isolating.add("whereleft-test", kind, &dir, &mut |_| true).unwrap();
                assert_eq!(isolating.all.environments[0].dirs(kind), std::slice::from_ref(&dir));
            }
            assert_ne!(list(&dir), before);
            isolating.take_away("whereleft-test", kind, &dir).unwrap();
            assert_eq!((list(&dir), entries(&isolating)), (before.clone(), vec![]));
        }
        let missing = isolating.add("whereleft-test", DirList::Tools, &dir.join("nope"), &mut |_| true);
        assert_eq!(missing, Err(Trouble::Refused(Refusal::Missing)));
        assert_eq!(isolating.set("whereleft-gone", |_| ()), Err(Trouble::Unknown));
        isolating.set("whereleft-test", |environment| environment.drive = Some('Y')).unwrap();
        assert_eq!(again(&isolating.paths).all.environments[0].drive, Some('Y'));
    }

    #[test]
    fn stopping_takes_back_what_was_done() {
        let root = tempfile::tempdir().unwrap();
        let mut isolating = start(root.path());
        let dir = root.path().join("app");
        fs::create_dir(&dir).unwrap();
        for i in 0..250 {
            fs::write(dir.join(format!("{i}.txt")), "").unwrap();
        }
        let before = list(&dir);
        let stopped = isolating.allow("whereleft-test", &dir, &mut |_| false);
        assert_eq!(stopped, Err(Trouble::Cancelled));
        assert_eq!((list(&dir), entries(&isolating)), (before, vec![]));
        assert!(isolating.all.environments[0].projects.is_empty());
    }

    #[test]
    fn a_computer_that_stopped_in_the_middle_is_tidied_up() {
        let root = tempfile::tempdir().unwrap();
        let mut isolating = start(root.path());
        let dir = real_path(root.path()).unwrap().join("app");
        fs::create_dir(&dir).unwrap();
        let before = list(&dir);
        // written down and partly done, but never finished
        let environment = &mut isolating.all.environments[0];
        let entry = Entry { who: new_sid(), access: Access::Change };
        environment.projects.push(Project { path: dir.clone(), sid: entry.who.clone() });
        environment.begin(&Step { path: dir.clone(), old: vec![], new: vec![entry.clone()] });
        isolating.save().unwrap();
        acl::change(&dir, &[], &[entry], &mut |_| true).unwrap();

        let mut isolating = again(&isolating.paths);
        isolating.recover().unwrap();
        assert_eq!((list(&dir), entries(&isolating)), (before, vec![]));
        assert!(isolating.all.environments[0].projects.is_empty());
    }

    #[test]
    fn what_is_gone_is_forgotten() {
        let root = tempfile::tempdir().unwrap();
        let mut isolating = start(root.path());
        let dir = root.path().join("app");
        fs::create_dir(&dir).unwrap();
        let real = isolating.allow("whereleft-test", &dir, &mut |_| true).unwrap();
        fs::remove_dir(&dir).unwrap();
        assert_eq!(
            isolating.allow("whereleft-test", &dir, &mut |_| true),
            Err(Trouble::Refused(Refusal::Missing))
        );
        isolating.withdraw("whereleft-test", &real).unwrap();
        assert!(!entries(&isolating).iter().any(|(path, ..)| *path == real));
    }

    #[test]
    fn a_folder_with_our_own_files_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let mut isolating = start(root.path());
        isolating.save().unwrap();
        let refused = isolating.allow("whereleft-test", root.path(), &mut |_| true);
        assert_eq!(refused, Err(Trouble::Refused(Refusal::TooMuch)));
        assert!(isolating.all.environments[0].projects.is_empty());
    }

    #[test]
    fn only_accounts_of_ours_are_touched() {
        for task in [r#"{"Remove":{"account":"Guest"}}"#, r#"{"Create":{"account":"x","password":""}}"#, "x"]
        {
            assert_ne!(run_task(task), 0, "{task}");
        }
    }

    #[test]
    fn identifiers_and_passwords_are_new_every_time() {
        assert_ne!(new_sid(), new_sid());
        assert_eq!(new_sid().split('-').count(), 8);
        assert_ne!(new_password(), new_password());
        assert_eq!(new_password().len(), 69);
    }
}
