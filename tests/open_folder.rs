//! Opens a real File Explorer window. Best run in a virtual machine.
//! `cargo test --test open_folder -- --ignored`

use std::thread::sleep;
use std::time::Duration;

use whereleft::win::launch::open_folder;
use whereleft::win::shell::open_folders;

/// Windows completes a path without an extension to a program of that name, if there is one.
#[test]
#[ignore = "opens windows"]
fn a_script_with_the_name_of_the_folder_is_not_run() {
    let _com = whereleft::win::Com::start();
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap().to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let (folder, marker) = (format!(r"{root}\build"), format!(r"{root}\ran.txt"));
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(format!(r"{root}\build.bat"), format!("@echo ran> \"{marker}\"\r\n")).unwrap();

    open_folder(folder.as_ref()).unwrap();
    sleep(Duration::from_secs(5));
    assert!(!std::fs::exists(&marker).unwrap(), "the script was run instead");
    assert!(open_folders().iter().any(|open| open.ends_with("build")), "the folder was not opened");
}
