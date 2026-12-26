//! Environments for terminals that can only change the project they were opened for. Each has an account of its
//! own on this computer. What that account may do is written into the access lists of the folders, and here is
//! written down where.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::capture::is_under;
use crate::git;
use crate::history::path_key;
use crate::storage::write_atomic;

/// The names of all our accounts begin with it. No other account is ever deleted.
pub const ACCOUNT_PREFIX: &str = "whereleft-";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Access {
    /// See that the folder is there, but not what is in it. Git and Node look at every folder above a project.
    Look,
    Read,
    Change,
    /// No changes, although the folder around it may be changed.
    Keep,
    /// Not even reading.
    Hide,
}

/// One line of an access list.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Entry {
    /// A security identifier, `S-1-...`.
    pub who: String,
    pub access: Access,
}

/// A folder or a file with entries of ours.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub path: PathBuf,
    pub entries: Vec<Entry>,
    /// All of them are there, and none that are not listed. Not so while they are being changed.
    pub is_settled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub path: PathBuf,
    /// Belongs to nobody. A terminal carries that of its own project, which keeps it out of the others.
    pub sid: String,
}

/// An environment variable.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Variable {
    pub name: String,
    /// Encrypted for the user: this is where keys go.
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Environment {
    pub name: String,
    pub account: String,
    /// Encrypted for the user.
    pub password: String,
    /// The account and the group it is in. Empty until both exist.
    pub user: String,
    pub group: String,
    /// The project is the whole of this drive.
    pub drive: Option<char>,
    /// Browsers and the like can be seen. This only works for programs that may also take pictures of the screen and
    /// get at the windows of others.
    pub shows_windows: bool,
    /// Such as `en-US`; `None` for that of the user.
    pub locale: Option<String>,
    /// Such as `Europe/Berlin`; `None` for that of the computer.
    pub time_zone: Option<String>,
    pub variables: Vec<Variable>,
    pub projects: Vec<Project>,
    /// This program and the console, which run under the account as well.
    pub programs: Vec<PathBuf>,
    /// Programs that lie in the user's own folder and may be used.
    pub tools: Vec<PathBuf>,
    pub writable: Vec<PathBuf>,
    pub hidden: Vec<PathBuf>,
    pub places: Vec<Place>,
}

/// The folders an environment has besides its projects.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DirList {
    Tools,
    Writable,
    Hidden,
}

/// What runs in an isolated terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Shell {
    #[default]
    PowerShell,
    Pwsh,
    Cmd,
    GitBash,
}

const SHELLS: [(Shell, &str); 4] = [
    (Shell::PowerShell, "powershell"),
    (Shell::Pwsh, "pwsh"),
    (Shell::Cmd, "cmd"),
    (Shell::GitBash, "git-bash"),
];

impl Shell {
    /// Only those of the system: what the user has installed alone is not there for the account.
    pub fn command(self) -> Vec<String> {
        let within = |name, path: &str| {
            let dir = std::env::var_os(name).map(PathBuf::from).unwrap_or_default();
            dir.join(path)
        };
        let old = within("SystemRoot", r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let new = within("ProgramFiles", r"PowerShell\7\pwsh.exe");
        // many tools for Node are scripts, which Windows does not run otherwise
        let options = ["-NoLogo", "-ExecutionPolicy", "RemoteSigned"].as_slice();
        let (program, args) = match self {
            Self::Pwsh if new.is_file() => (new, options),
            Self::PowerShell | Self::Pwsh => (old, options),
            Self::Cmd => (within("SystemRoot", r"System32\cmd.exe"), [].as_slice()),
            Self::GitBash => (within("ProgramFiles", r"Git\bin\bash.exe"), ["--login", "-i"].as_slice()),
        };
        let program = program.to_string_lossy().into_owned();
        std::iter::once(program).chain(args.iter().map(|arg| arg.to_string())).collect()
    }
}

impl fmt::Display for Shell {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let name = SHELLS.iter().find(|(shell, _)| shell == self).map(|(_, name)| *name);
        f.write_str(name.unwrap_or_default())
    }
}

impl FromStr for Shell {
    type Err = ();

    fn from_str(name: &str) -> Result<Self, ()> {
        SHELLS.iter().find(|(_, other)| *other == name).map(|(shell, _)| *shell).ok_or(())
    }
}

/// Why no isolated terminal can be opened in a folder.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Refusal {
    Missing,
    /// It holds a whole drive, the user's folder or something else that has to stay out of reach.
    TooMuch,
    System,
    Network,
    /// A file system without access lists.
    NoLists,
}

/// Folders that must not be opened to an environment, neither themselves nor from further up.
pub struct Protected {
    pub private: Vec<PathBuf>,
    pub system: Vec<PathBuf>,
}

impl Protected {
    pub fn current(data: &Path) -> Self {
        let var = |name| std::env::var_os(name).map(PathBuf::from).filter(|path| path.is_absolute());
        let home = var("USERPROFILE");
        let inside = |name| home.as_ref().map(|home| home.join(name));
        let private = [
            home.clone(),
            var("APPDATA"),
            var("LOCALAPPDATA"),
            var("ProgramData"),
            inside(".claude"),
            inside(".codex"),
            inside(".gemini"),
            inside(".ssh"),
            Some(data.to_path_buf()),
        ];
        let system = ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)"].map(var);
        // some of them may be links or short names
        Self {
            private: private.into_iter().flatten().map(|path| planned_path(&path)).collect(),
            system: system.into_iter().flatten().map(|path| planned_path(&path)).collect(),
        }
    }

    /// `dir` without links in it.
    pub fn refuse(&self, dir: &Path) -> Option<Refusal> {
        let is_or_holds = |path: &PathBuf| path_key(path) == path_key(dir) || is_under(path, dir);
        if self.system.iter().any(|system| is_under(dir, system)) {
            Some(Refusal::System)
        } else if dir.parent().is_none() || self.private.iter().chain(&self.system).any(is_or_holds) {
            Some(Refusal::TooMuch)
        } else {
            None
        }
    }
}

/// What has to be done to one place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub path: PathBuf,
    pub old: Vec<Entry>,
    pub new: Vec<Entry>,
}

impl Environment {
    pub fn is_ready(&self) -> bool {
        !self.user.is_empty() && !self.group.is_empty()
    }

    pub fn project(&self, dir: &Path) -> Option<&Project> {
        self.projects.iter().find(|project| path_key(&project.path) == path_key(dir))
    }

    pub fn dirs(&self, list: DirList) -> &[PathBuf] {
        match list {
            DirList::Tools => &self.tools,
            DirList::Writable => &self.writable,
            DirList::Hidden => &self.hidden,
        }
    }

    pub fn dirs_mut(&mut self, list: DirList) -> &mut Vec<PathBuf> {
        match list {
            DirList::Tools => &mut self.tools,
            DirList::Writable => &mut self.writable,
            DirList::Hidden => &mut self.hidden,
        }
    }

    /// Where the tools are, for `PATH`.
    pub fn program_dirs(&self) -> Vec<PathBuf> {
        let dir =
            |tool: &PathBuf| if tool.is_dir() { Some(tool.clone()) } else { tool.parent().map(Into::into) };
        self.tools.iter().filter_map(dir).collect()
    }

    /// Everything that has to be in access lists. `is_open` tells whether everybody can see a folder anyway.
    pub fn wanted(&self, is_open: &dyn Fn(&Path) -> bool) -> Vec<Place> {
        let mut wanted = Wanted::default();
        let group = |access| Entry { who: self.group.clone(), access };
        for project in &self.projects {
            // the group is for the first of the two checks Windows makes, the project for the second one
            let change = [group(Access::Change), Entry { who: project.sid.clone(), access: Access::Change }];
            let shared = git::shared_dir(&project.path);
            for dir in std::iter::once(&project.path).chain(&shared) {
                wanted.add(dir, &change);
                wanted.look(dir, &group(Access::Look), is_open);
            }
            // these are run by whoever uses the repository
            let hooks = git::own_dir(&project.path).or(shared).map(|git| git.join("hooks"));
            for hooks in hooks.iter().filter(|hooks| hooks.is_dir()) {
                wanted.add(hooks, &[group(Access::Keep)]);
            }
        }
        for tool in self.tools.iter().chain(&self.programs) {
            wanted.add(tool, &[group(Access::Read)]);
            wanted.look(tool, &group(Access::Look), is_open);
        }
        for dir in &self.writable {
            wanted.add(dir, &[Entry { who: self.user.clone(), access: Access::Change }]);
            wanted.look(dir, &group(Access::Look), is_open);
        }
        for dir in &self.hidden {
            wanted.add(dir, &[group(Access::Hide)]);
        }
        wanted.0.into_values().collect()
    }

    /// From what is there to what has to be.
    pub fn steps(&self, wanted: &[Place]) -> Vec<Step> {
        let find = |places: &[Place], path: &Path| {
            places.iter().find(|place| path_key(&place.path) == path_key(path)).cloned()
        };
        // first take away, then give
        let gone = self.places.iter().filter(|place| find(wanted, &place.path).is_none());
        let gone =
            gone.map(|place| Step { path: place.path.clone(), old: place.entries.clone(), new: vec![] });
        let changed = wanted.iter().filter_map(|place| {
            let old = find(&self.places, &place.path);
            let is_same = old.as_ref().is_some_and(|old| old.is_settled && old.entries == place.entries);
            let old = old.map(|old| old.entries).unwrap_or_default();
            (!is_same).then(|| Step { path: place.path.clone(), old, new: place.entries.clone() })
        });
        gone.chain(changed).collect()
    }

    /// Before the first change is made: from here on both the old and the new entries may be there.
    pub fn begin(&mut self, step: &Step) {
        let mut entries = [step.old.as_slice(), &step.new].concat();
        entries.sort();
        entries.dedup();
        self.put(Place { path: step.path.clone(), entries, is_settled: false });
    }

    pub fn finish(&mut self, step: &Step) {
        self.put(Place { path: step.path.clone(), entries: step.new.clone(), is_settled: true });
        self.places.retain(|place| !place.entries.is_empty());
    }

    fn put(&mut self, place: Place) {
        match self.places.iter_mut().find(|old| path_key(&old.path) == path_key(&place.path)) {
            Some(old) => *old = place,
            None => self.places.push(place),
        }
    }

    /// Projects that were being opened when the program or the computer stopped.
    pub fn unfinished(&self) -> Vec<PathBuf> {
        let is_open = |project: &&Project| {
            let place = self.places.iter().find(|place| path_key(&place.path) == path_key(&project.path));
            !place.is_some_and(|place| place.is_settled)
        };
        self.projects.iter().filter(is_open).map(|project| project.path.clone()).collect()
    }
}

/// One place per path, in order.
#[derive(Default)]
struct Wanted(BTreeMap<String, Place>);

impl Wanted {
    fn add(&mut self, path: &Path, entries: &[Entry]) {
        let empty = || Place { path: path.to_path_buf(), entries: vec![], is_settled: true };
        let place = self.0.entry(path_key(path)).or_insert_with(empty);
        place.entries.extend_from_slice(entries);
        place.entries.sort();
        place.entries.dedup();
    }

    fn look(&mut self, path: &Path, look: &Entry, is_open: &dyn Fn(&Path) -> bool) {
        for above in path.ancestors().skip(1).filter(|above| !is_open(above)) {
            self.add(above, std::slice::from_ref(look));
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Isolation {
    pub environments: Vec<Environment>,
}

#[cfg(test)]
pub static NOTHING: Isolation = Isolation { environments: Vec::new() };

impl Isolation {
    pub fn get(&mut self, account: &str) -> Option<&mut Environment> {
        self.environments.iter_mut().find(|environment| environment.account == account)
    }

    pub fn find(&self, account: &str) -> Option<&Environment> {
        self.environments.iter().find(|environment| environment.account == account)
    }

    /// `base` itself, or with the first number that is not taken.
    pub fn free_name(&self, base: &str) -> String {
        let is_free = |name: &String| self.environments.iter().all(|environment| environment.name != *name);
        let names = std::iter::once(base.to_string()).chain((2..).map(|i| format!("{base} {i}")));
        names.into_iter().find(is_free).unwrap_or_default()
    }

    pub fn save(&self, file: &Path) -> io::Result<()> {
        write_atomic(file, &serde_json::to_vec_pretty(self)?)
    }
}

/// The folders of Claude Code, Codex and agy when they were installed the usual way. The first program of that
/// name in `path` may be a script of the user's, with a key in it.
pub fn usual_tools(home: &Path, local: &Path, path: &[PathBuf]) -> Vec<PathBuf> {
    const PACKAGES: [&str; 2] = [r"node_modules\@anthropic-ai\claude-code", r"node_modules\@openai\codex"];
    let mut dirs = vec![];
    for (dir, program) in [(home.join(r".local\bin"), "claude.exe"), (local.join(r"agy\bin"), "agy.exe")] {
        if dir.join(program).is_file() {
            dirs.push(dir);
        }
    }
    let has_package = |dir: &&PathBuf| PACKAGES.iter().any(|package| dir.join(package).is_dir());
    dirs.extend(path.iter().filter(has_package).cloned());
    let mut seen = HashSet::new();
    dirs.retain(|dir| seen.insert(path_key(dir)));
    dirs
}

/// The same for a folder that may not have been made yet.
fn planned_path(path: &Path) -> PathBuf {
    real_path(path).unwrap_or_else(|_| match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => planned_path(parent).join(name),
        _ => path.to_path_buf(),
    })
}

/// The folder itself, without links, drive letters of `subst` and other names for it.
pub fn real_path(dir: &Path) -> Result<PathBuf, Refusal> {
    let real = fs::canonicalize(dir).map_err(|_| Refusal::Missing)?;
    let text = real.to_str().ok_or(Refusal::Missing)?;
    match text.strip_prefix(r"\\?\") {
        Some(plain) if plain.as_bytes().get(1) == Some(&b':') => Ok(plain.into()),
        _ => Err(Refusal::Network),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_are_found_where_they_were_installed_and_not_by_name() {
        let root = tempfile::tempdir().unwrap();
        let [home, local, wrappers, npm] =
            ["home", "local", "wrappers", "npm"].map(|dir| root.path().join(dir));
        assert_eq!(usual_tools(&home, &local, std::slice::from_ref(&wrappers)), [] as [PathBuf; 0]);
        for dir in [&home.join(r".local\bin"), &local.join(r"agy\bin"), &wrappers] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::create_dir_all(npm.join(r"node_modules\@openai\codex")).unwrap();
        for file in
            [home.join(r".local\bin\claude.exe"), local.join(r"agy\bin\agy.exe"), wrappers.join("claude.cmd")]
        {
            fs::write(file, "").unwrap();
        }
        let found =
            usual_tools(&home, &local, &[wrappers, npm.clone(), npm.join("..").join("npm"), npm.clone()]);
        assert_eq!(found[..3], [home.join(r".local\bin"), local.join(r"agy\bin"), npm]);
        assert_eq!(found.len(), 4);
    }

    const GROUP: &str = "S-1-5-21-1-1-1-1001";
    const USER: &str = "S-1-5-21-1-1-1-1000";

    fn environment() -> Environment {
        Environment { user: USER.into(), group: GROUP.into(), ..Environment::default() }
    }

    fn project(path: impl Into<PathBuf>, sid: &str) -> Project {
        Project { path: path.into(), sid: sid.into() }
    }

    fn entry(who: &str, access: Access) -> Entry {
        Entry { who: who.into(), access }
    }

    /// As short text, the path without what `root` is.
    fn show(places: &[Place], root: &Path) -> Vec<String> {
        let entry =
            |entry: &Entry| format!("{} {:?}", entry.who.replace("S-1-5-21-1-1-1-", ""), entry.access);
        let line = |place: &Place| {
            let path = place.path.strip_prefix(root).unwrap_or(&place.path).display().to_string();
            format!("{}: {}", path, place.entries.iter().map(entry).collect::<Vec<_>>().join(", "))
        };
        places.iter().map(line).collect()
    }

    #[test]
    fn a_project_gets_what_it_needs_and_its_hooks_stay() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        fs::create_dir_all(home.join("desk/app/.git/hooks")).unwrap();
        let mut environment = environment();
        environment.projects = vec![project(home.join(r"desk\app"), "P1"), project(home.join("desk"), "P2")];
        environment.tools = vec![home.join("tools")];
        environment.writable = vec![root.path().join("cache")];
        environment.hidden = vec![root.path().join("money")];
        // everything outside the user's folder can be seen by everybody
        let is_open = |path: &Path| path != home && !is_under(path, &home);
        let wanted = environment.wanted(&is_open);
        let expected = [
            "cache: 1000 Change",
            "home: 1001 Look",
            r"home\desk: P2 Change, 1001 Look, 1001 Change",
            r"home\desk\app: P1 Change, 1001 Change",
            r"home\desk\app\.git\hooks: 1001 Keep",
            r"home\tools: 1001 Read",
            "money: 1001 Hide",
        ];
        assert_eq!(show(&wanted, root.path()), expected);
        assert!(wanted.iter().all(|place| place.is_settled));
    }

    #[test]
    fn a_further_working_tree_reaches_its_repository() {
        let folder = tempfile::tempdir().unwrap();
        let root = real_path(folder.path()).unwrap();
        for dir in ["app/.git/hooks", "app/.git/worktrees/fix", "fix"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        let link = root.join("fix/.git");
        fs::write(&link, "gitdir: ../app/.git/worktrees/fix").unwrap();
        fs::write(root.join("app/.git/worktrees/fix/gitdir"), link.display().to_string()).unwrap();
        fs::write(root.join("app/.git/worktrees/fix/commondir"), "../..").unwrap();
        let mut environment = environment();
        environment.projects = vec![project(root.join("fix"), "P1")];
        let expected = [
            r"app\.git: P1 Change, 1001 Change",
            r"app\.git\hooks: 1001 Keep",
            "fix: P1 Change, 1001 Change",
        ];
        assert_eq!(show(&environment.wanted(&|_| true), &root), expected);
    }

    #[test]
    fn a_shell_has_a_name_and_a_program() {
        for (shell, name) in SHELLS {
            assert_eq!((shell.to_string().as_str(), name.parse()), (name, Ok(shell)));
            assert!(Path::new(&shell.command()[0]).is_absolute(), "{name}");
        }
        assert_eq!("wt".parse::<Shell>(), Err(()));
        assert!(Path::new(&Shell::Pwsh.command()[0]).is_file());
    }

    fn place(path: &str, entries: &[Entry]) -> Place {
        Place { path: path.into(), entries: entries.to_vec(), is_settled: true }
    }

    #[test]
    fn only_what_is_different_is_changed() {
        let (look, read) = (entry(GROUP, Access::Look), entry(GROUP, Access::Read));
        let (look, read) = (std::slice::from_ref(&look), std::slice::from_ref(&read));
        let mut environment = environment();
        environment.places = vec![place(r"C:\old", look), place(r"C:\a", look)];
        let wanted = [place(r"c:\A", look), place(r"C:\b", read)];
        let step = |path: &str, old: &[Entry], new: &[Entry]| Step {
            path: path.into(),
            old: old.to_vec(),
            new: new.to_vec(),
        };
        assert_eq!(environment.steps(&wanted), [step(r"C:\old", look, &[]), step(r"C:\b", &[], read)]);
        // while it is being changed both may be there
        let change = step(r"C:\a", look, read);
        environment.begin(&change);
        let both = [look, read].concat();
        assert_eq!(environment.places[1], Place { is_settled: false, ..place(r"C:\a", &both) });
        // a computer that stopped there does it again, whichever way it goes
        assert_eq!(environment.steps(&wanted)[1], step(r"c:\A", &both, look));
        environment.finish(&change);
        assert_eq!(environment.places[1], place(r"C:\a", read));
        environment.finish(&step(r"C:\a", read, &[]));
        assert_eq!(environment.places, [place(r"C:\old", look)]);
    }

    #[test]
    fn a_project_is_unfinished_until_all_of_it_is_done() {
        let mut environment = environment();
        environment.projects = vec![project(r"C:\a", "P1"), project(r"C:\b", "P2"), project(r"C:\c", "P3")];
        environment.places = vec![place(r"C:\A", &[entry("P1", Access::Change)])];
        environment
            .places
            .push(Place { is_settled: false, ..place(r"C:\b", &[entry("P2", Access::Change)]) });
        assert_eq!(environment.unfinished(), [PathBuf::from(r"C:\b"), r"C:\c".into()]);
        assert_eq!(environment.project(Path::new(r"c:\A\")).unwrap().sid, "P1");
    }

    #[test]
    fn folders_that_hold_too_much_are_refused() {
        let paths = |list: &[&str]| list.iter().map(PathBuf::from).collect();
        let private =
            [r"C:\Users\me", r"C:\Users\me\AppData\Local", r"C:\Users\me\.ssh", r"D:\data\whereleft"];
        let protected =
            Protected { private: paths(&private), system: paths(&[r"C:\Windows", r"C:\Program Files"]) };
        let refuse = |path: &str| protected.refuse(Path::new(path));
        for path in [r"C:\", r"E:\", r"C:\Users", r"c:\users\ME", r"C:\Users\me\AppData", r"D:\data"] {
            assert_eq!(refuse(path), Some(Refusal::TooMuch), "{path}");
        }
        assert_eq!(refuse(r"C:\Windows"), Some(Refusal::TooMuch));
        assert_eq!(refuse(r"C:\Windows\Temp\x"), Some(Refusal::System));
        for path in [r"C:\Users\me\Desktop\app", r"C:\Users\me2", r"E:\work", r"D:\data\app"] {
            assert_eq!(refuse(path), None, "{path}");
        }
    }

    #[test]
    fn the_real_path_has_no_links() {
        let root = tempfile::tempdir().unwrap();
        let (folder, link) = (root.path().join("Folder"), root.path().join("link"));
        fs::create_dir(&folder).unwrap();
        let mut make = std::process::Command::new("cmd");
        assert!(make.args(["/c", "mklink", "/J"]).arg(&link).arg(&folder).output().unwrap().status.success());
        assert_eq!(real_path(&link), real_path(&folder));
        assert!(real_path(&link).unwrap().ends_with("Folder"));
        assert_eq!(real_path(Path::new(r"C:\nope")), Err(Refusal::Missing));
    }

    #[test]
    fn what_was_saved_is_there_again() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("isolation.json");
        let mut environment =
            Environment { name: "默认环境".into(), account: "whereleft-1".into(), ..environment() };
        environment.projects = vec![project(r"E:\订单", "P1")];
        environment.places = vec![place(r"E:\订单", &[entry("P1", Access::Change)])];
        let mut all = Isolation { environments: vec![environment] };
        all.save(&file).unwrap();
        assert_eq!(crate::storage::load_or_default::<Isolation>(&file).value, all);
        assert!(all.get("whereleft-1").unwrap().is_ready() && all.get("whereleft-2").is_none());
    }
}
