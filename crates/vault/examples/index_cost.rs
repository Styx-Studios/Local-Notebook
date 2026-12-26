//! What rebuilding the index costs on a big vault: the window does it on its own thread after every save.
//!
//! `cargo run --release -p localnotebook-vault --example index_cost [notes]` (2,000 notes by default, made up in memory).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use localnotebook_vault::{NoteFile, index};

fn main() {
    let notes: usize = std::env::args().nth(1).and_then(|arg| arg.parse().ok()).unwrap_or(2_000);
    let path = |at: usize| PathBuf::from(format!("vault/Folder {}/Note {at}.md", at % 40));
    let files: Vec<NoteFile> = (0..notes)
        .map(|at| NoteFile { path: path(at), name: format!("Note {at}"), relative_path: format!("Folder {}/Note {at}.md", at % 40), mtime_ms: 0 })
        .collect();
    // About 2.5 kB a note, with a frontmatter, a few tags and five links.
    let contents: BTreeMap<PathBuf, String> = (0..notes)
        .map(|at| {
            let mut text = format!("---\ntags: [area/{}, note]\naliases: [Alias {at}]\n---\n# Note {at}\n\n", at % 25);
            for paragraph in 1..=5 {
                text.push_str(&"A line of plain text, the way people write them in a note. ".repeat(8));
                text.push_str(&format!("See [[Note {}]] and #topic{}.\n\n", (at * 7 + paragraph * 131) % notes, paragraph));
            }
            (path(at), text)
        })
        .collect();
    let mut times: Vec<_> = (0..11)
        .map(|_| {
            let start = Instant::now();
            std::hint::black_box(index::build(&files, &contents));
            start.elapsed()
        })
        .collect();
    times.sort();
    println!("{notes} notes: median {:?}, best {:?}, worst {:?}", times[5], times[0], times[10]);
}
