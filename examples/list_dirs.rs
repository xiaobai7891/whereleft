//! Prints every known folder, newest first: `time<TAB>path`.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

fn main() {
    let home = PathBuf::from(std::env::var_os("USERPROFILE").expect("USERPROFILE"));
    let config_dir = std::env::var_os("CLAUDE_CONFIG_DIR");
    let files = kj::history::find_history_files(&home, config_dir.as_deref().map(Path::new), &[]);
    let sources: Vec<_> = files
        .iter()
        .filter_map(|f| File::open(f).ok())
        .map(|f| kj::history::parse_history(BufReader::new(f)))
        .collect();
    for entry in kj::history::merge(&sources, &[]) {
        println!(
            "{}\t{}",
            entry.last_used_ms.unwrap_or(0),
            entry.path.display()
        );
    }
}
