//! Writes an index of every drive into a folder: `find <folder> <threads>`.

use std::path::{Path, PathBuf};
use std::time::Instant;

use whereleft::index::file::{Base, Stamp};
use whereleft::index::places::{Places, USUAL};
use whereleft::index::walk::walk;
use whereleft::win::volume::{Drive, Root, drives};

fn build(drive: Drive, to: &Path, threads: usize) -> std::io::Result<()> {
    let start = Instant::now();
    let root = Root::open(&PathBuf::from(format!(r"{}:\", drive.letter)))?;
    let journal = root.journal()?;
    let rules: Vec<String> = USUAL.iter().map(|rule| rule.to_string()).collect();
    let places = Places::new(&rules, &[], &[], |_| None);
    let tree = walk(&root, &places, threads, &|_| true)?.expect("nobody ends it");
    let walked = start.elapsed();
    let folders: usize = tree.batches.iter().map(|batch| batch.dirs.len()).sum();
    let files: usize = tree.batches.iter().map(|batch| batch.files.len()).sum();
    let stamp = Stamp { serial: drive.serial, journal: journal.id, usn: journal.next, places: places.mark() };
    let file = to.join(format!("{}.idx", drive.letter));
    Base::write(tree, stamp, &file)?;
    println!(
        "{}: {files} files and {folders} folders, {:.1} s to walk, {:.1} s in all, {} MB",
        drive.letter,
        walked.as_secs_f32(),
        start.elapsed().as_secs_f32(),
        file.metadata()?.len() >> 20
    );
    Ok(())
}

fn main() {
    let to = PathBuf::from(std::env::args().nth(1).expect("a folder"));
    let threads = std::env::args().nth(2).and_then(|count| count.parse().ok()).unwrap_or(4);
    let start = Instant::now();
    for drive in drives() {
        if let Err(error) = build(drive, &to, threads) {
            println!("{}: {error}", drive.letter);
        }
    }
    println!("{:.1} s for all drives", start.elapsed().as_secs_f32());
}
