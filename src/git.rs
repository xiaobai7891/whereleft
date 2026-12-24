//! Which branch a folder is on, by reading the one small file that says so. Git itself is never run.

use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf, Prefix};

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
    use std::fs;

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
