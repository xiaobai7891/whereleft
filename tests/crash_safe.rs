//! Ends a process in the middle of saving, again and again. What was saved before has to survive.

use std::path::PathBuf;
use std::process::Command;
use std::thread::sleep;
use std::time::Duration;

use whereleft::capture::{Item, ItemKind};
use whereleft::snapshot::{SessionKey, Snapshot, Store};

const FOLDER: &str = "WHERELEFT_CRASH_TEST_DIR";

/// Not a test of its own: `killed_while_saving` runs it as the process to be ended.
#[test]
fn saving_forever() {
    let Some(dir) = std::env::var_os(FOLDER).map(PathBuf::from) else { return };
    let store = Store { dir };
    let mut seq = store.load_all().first().map_or(0, |latest| latest.seq + 1);
    loop {
        let item = |i: u32| Item {
            kind: ItemKind::App,
            path: format!(r"D:\apps\程序{i}\{seq}.exe").into(),
            name: format!("{seq}"),
        };
        let items = (0..200).map(item).collect();
        store
            .save(&Snapshot { version: 1, session: SessionKey { logon_ms: 7 }, seq, taken_ms: 0, items })
            .unwrap();
        store.prune().unwrap();
        seq += 1;
    }
}

#[test]
fn killed_while_saving() {
    let root = tempfile::tempdir().unwrap();
    let store = Store { dir: root.path().join("snapshots") };
    let mut latest = 0;
    for round in 0..20 {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "saving_forever"])
            .env(FOLDER, &store.dir)
            .spawn()
            .unwrap();
        sleep(Duration::from_millis(150 + round * 17));
        child.kill().unwrap();
        child.wait().unwrap();

        let all = store.load_all();
        let newest = all.first().unwrap_or_else(|| panic!("round {round}: nothing readable"));
        assert!(newest.seq >= latest, "round {round}: went back from {latest} to {}", newest.seq);
        assert_eq!(newest.items.len(), 200);
        assert!(all.len() <= 11, "round {round}: {} files", all.len());
        latest = newest.seq;
    }
    assert!(latest > 20, "only {latest} saves: the test did not test anything");
}
