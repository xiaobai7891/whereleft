//! Which branch a folder is on, by reading the one small file that says so. Git itself is never run.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf, Prefix};

use crate::isolation::real_path;

/// The branch, or the beginning of the commit when none is checked out. Can take long for a network path.
pub fn branch(dir: &Path) -> Option<String> {
    let git = dir.ancestors().find_map(git_dir)?;
    let head = read(&git.join("HEAD"))?;
    let head = head.trim();
    match head.strip_prefix("ref: ") {
        Some(name) => Some(name.strip_prefix("refs/heads/").unwrap_or(name).to_string()),
        None if head.len() >= 7 && head.bytes().all(|b| b.is_ascii_hexdigit()) => Some(head[..7].to_string()),
        None => None,
    }
}

/// The `.git` folder in there. A link to one does not count.
pub fn own_dir(dir: &Path) -> Option<PathBuf> {
    let git = dir.join(".git");
    fs::symlink_metadata(&git).is_ok_and(|git| git.is_dir()).then_some(git)
}

/// The `.git` folder of the repository this is a further working tree of. The repository has to know about it:
/// what a project says about itself is not enough.
pub fn shared_dir(dir: &Path) -> Option<PathBuf> {
    let link = dir.join(".git");
    let named = link.is_file().then(|| git_dir(dir)).flatten()?;
    let back = named.join(read(&named.join("gitdir"))?.trim());
    if fs::canonicalize(back).ok()? != fs::canonicalize(link).ok()? {
        return None;
    }
    let shared = real_path(&named.join(read(&named.join("commondir"))?.trim())).ok()?;
    let is_known = real_path(&named).ok()?.parent() == Some(&shared.join("worktrees"));
    is_known.then_some(shared)
}

/// Where git keeps its files for this folder, if it is the top of a working tree.
fn git_dir(dir: &Path) -> Option<PathBuf> {
    let git = dir.join(".git");
    if git.is_dir() {
        return Some(git);
    }
    // further working trees and submodules have a file that names the place
    let text = read(&git)?;
    let named = dir.join(text.trim().strip_prefix("gitdir: ")?);
    // the file came with the project: it must not make us sign in to a computer of its choice
    let start = named.components().next();
    let on_a_drive =
        matches!(start, Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)));
    (on_a_drive || start == dir.components().next()).then_some(named)
}

/// These files have a single short line. Whatever is longer is something else.
fn read(file: &Path) -> Option<String> {
    const LONGEST: u64 = 4096;
    let mut text = String::new();
    File::open(file).ok()?.take(LONGEST).read_to_string(&mut text).ok()?;
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, file: &str, text: &str) {
        let file = root.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    #[test]
    fn the_branch_is_found_from_anywhere_inside() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "app/.git/HEAD", "ref: refs/heads/feat/登录\n");
        write(root.path(), "app/src/ui/x.rs", "");
        for dir in ["app", "app/src/ui"] {
            assert_eq!(branch(&root.path().join(dir)).as_deref(), Some("feat/登录"));
        }
        // a repository inside another one
        write(root.path(), "app/lib/.git/HEAD", "ref: refs/heads/main");
        assert_eq!(branch(&root.path().join("app/lib")).as_deref(), Some("main"));
    }

    #[test]
    fn further_working_trees_have_a_branch_of_their_own() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "app/.git/worktrees/fix/HEAD", "ref: refs/heads/fix\n");
        let absolute = root.path().join("app/.git/worktrees/fix");
        write(root.path(), "fix/.git", &format!("gitdir: {}\n", absolute.display()));
        write(root.path(), "near/.git", "gitdir: ../app/.git/worktrees/fix\n");
        assert_eq!(branch(&root.path().join("fix")).as_deref(), Some("fix"));
        assert_eq!(branch(&root.path().join("near")).as_deref(), Some("fix"));
    }

    #[test]
    fn a_working_tree_shares_a_repository_only_if_both_say_so() {
        let root = tempfile::tempdir().unwrap();
        let path = |name: &str| root.path().join(name);
        write(root.path(), "app/.git/worktrees/fix/commondir", "../..\n");
        write(root.path(), "app/.git/worktrees/fix/gitdir", &format!("{}\n", path("fix/.git").display()));
        write(root.path(), "fix/.git", "gitdir: ../app/.git/worktrees/fix\n");
        assert_eq!(shared_dir(&path("fix")), real_path(&path("app/.git")).ok());
        assert_eq!((own_dir(&path("fix")), own_dir(&path("app"))), (None, Some(path("app/.git"))));
        assert_eq!(shared_dir(&path("app")), None);
        // a project that would like to be part of somebody else's repository
        write(root.path(), "other/.git", "gitdir: ../app/.git/worktrees/fix\n");
        assert_eq!(shared_dir(&path("other")), None);
        // and one that brings along what only the repository can say
        write(root.path(), "own/.git", "gitdir: tree\n");
        write(root.path(), "own/tree/gitdir", &format!("{}\n", path("own/.git").display()));
        write(root.path(), "own/tree/commondir", "../../app/.git\n");
        assert_eq!(shared_dir(&path("own")), None);
    }

    #[test]
    fn a_project_cannot_send_us_to_another_computer() {
        let root = tempfile::tempdir().unwrap();
        for place in
            [r"\\10.255.255.1\x\.git", "//10.255.255.1/x/.git", r"\\?\UNC\10.255.255.1\x", r"\\.\pipe\x"]
        {
            write(root.path(), "a/.git", &format!("gitdir: {place}"));
            assert_eq!(git_dir(&root.path().join("a")), None, "{place}");
        }
    }

    #[test]
    fn without_a_branch_it_is_the_commit_or_nothing() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "a/.git/HEAD", "fd29090c1e0000000000000000000000000000aa\n");
        assert_eq!(branch(&root.path().join("a")).as_deref(), Some("fd29090"));
        for (dir, head) in [("b", ""), ("c", "ref"), ("d", "ééééééééé")] {
            write(root.path(), &format!("{dir}/.git/HEAD"), head);
            assert_eq!(branch(&root.path().join(dir)), None, "{head}");
        }
        write(root.path(), "e/.git", "nonsense");
        write(root.path(), "f/.git/HEAD", &"a".repeat(1 << 20));
        assert_eq!(read(&root.path().join("f/.git/HEAD")).unwrap().len(), 4096);
        assert_eq!(branch(&root.path().join("gone/deeper")), None);
    }
}
