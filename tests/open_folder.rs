//! Opens real windows. Best run in a virtual machine.
//! `cargo test --test open_folder -- --ignored`

use std::thread::sleep;
use std::time::Duration;

use whereleft::win::launch::{open, open_folder};
use whereleft::win::shell::open_folders;

/// The same as below, for a file. Windows asks with which program to open it.
#[test]
#[ignore = "opens windows"]
fn a_script_with_the_name_of_the_file_is_not_run() {
    let _com = whereleft::win::Com::start();
    let dir = tempfile::tempdir().unwrap();
    let (file, marker) = (dir.path().join("gradlew"), dir.path().join("ran.txt"));
    std::fs::write(&file, "not for Windows").unwrap();
    let script = format!("@echo ran> \"{}\"\r\n", marker.display());
    std::fs::write(dir.path().join("gradlew.bat"), script).unwrap();

    open(&file).unwrap();
    sleep(Duration::from_secs(5));
    assert!(!marker.exists(), "the script was run instead");
}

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
