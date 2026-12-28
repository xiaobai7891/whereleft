//! Writes an index of every drive into a folder, or searches the ones that are there and says how long that takes:
//! `find <folder>` or `find <folder> <text>...`.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

use whereleft::index::Volume;
use whereleft::index::file::{Base, Stamp};
use whereleft::index::places::{Places, USUAL};
use whereleft::index::walk::walk;
use whereleft::query::find::{Known, Query, find};
use whereleft::win::volume::{Drive, Root, drives};

const THREADS: usize = 4;

fn top(drive: Drive) -> PathBuf {
    PathBuf::from(format!(r"{}:\", drive.letter))
}

fn build(drive: Drive, file: &Path) -> io::Result<()> {
    let start = Instant::now();
    let root = Root::open(&top(drive))?;
    let journal = root.journal()?;
    let rules: Vec<String> = USUAL.iter().map(|rule| rule.to_string()).collect();
    let places = Places::new(&rules, &[], &[], |_| true, |_| None);
    let tree = walk(&root, &places, THREADS, false, &|_| true)?.expect("nobody ends it");
    let walked = start.elapsed();
    let folders: usize = tree.batches.iter().map(|batch| batch.dirs.len()).sum();
    let files: usize = tree.batches.iter().map(|batch| batch.files.len()).sum();
    let stamp = Stamp { serial: drive.serial, journal: journal.id, usn: journal.next, places: places.mark() };
    Base::write(tree, stamp, file)?;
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
    let mut args = std::env::args().skip(1);
    let to = PathBuf::from(args.next().expect("a folder"));
    let file = |drive: Drive| to.join(format!("{}.idx", drive.letter));
    let texts: Vec<String> = args.collect();
    if texts.is_empty() {
        for drive in drives() {
            if let Err(error) = build(drive, &file(drive)) {
                println!("{}: {error}", drive.letter);
            }
        }
        return;
    }
    let start = Instant::now();
    let open = |drive: Drive| Some(Volume::new(top(drive), Base::open(&file(drive)).ok()?));
    let volumes: Vec<Volume> = drives().into_iter().filter_map(open).collect();
    println!("opened in {} ms", start.elapsed().as_millis());
    let known = Known::default();
    let volumes: Vec<_> = volumes.iter().map(|volume| (volume, &known)).collect();
    for text in texts {
        let query = Query { text: text.clone(), ..Query::default() };
        for round in ["first", "again"] {
            let start = Instant::now();
            let hits = find(&volumes, &query, 200, &|| false).expect("nobody ends it");
            let found = start.elapsed();
            let rows = hits.rows(&volumes);
            println!(
                "{text}, {round}: {} of {} in main places, {:.1} ms and {:.1} ms for the first rows",
                hits.main,
                hits.total,
                found.as_secs_f32() * 1_000.0,
                (start.elapsed() - found).as_secs_f32() * 1_000.0
            );
            for row in rows.iter().take(if round == "again" { 5 } else { 0 }) {
                println!("    {}", row.path.display());
            }
        }
    }
}
