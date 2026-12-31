//! A whole parse must cost in proportion to the note, not to its square
//! (NFR-PRF-04, FR-STR-04, FR-NAV-01; #396). A note is parsed on every save, so
//! anything that walks all blocks, items, links or tags once for each of them shows
//! here: the limit is far above a linear parse and far below a quadratic one.

use serat_core::{NoteParser, VaultPath};
use serat_parse::CommonMarkParser;
use std::time::{Duration, Instant};

const BYTES: usize = 1 << 20;
const LIMIT: Duration = Duration::from_secs(30);

#[test]
fn a_note_of_a_megabyte_parses_in_proportion_to_its_size() {
    let shapes = [
        ("tags in paragraphs", "#a\n\n"),
        ("links in paragraphs", "[[a]] ![[b]]\n\n"),
        ("links and tags in list items", "- [[a]] #b [c](d)\n"),
        ("tasks with fields", "- [ ] [[a]] [k:: v] #b\n"),
        ("headings", "# h [[a]] #b\n\ntext\n\n"),
    ];
    let path = VaultPath::new("note.md").expect("path");
    for (name, unit) in shapes {
        let text = unit.repeat(BYTES / unit.len());
        let started = Instant::now();
        let parsed = CommonMarkParser::new()
            .parse(&path, text.as_bytes())
            .expect("parse");
        let taken = started.elapsed();
        eprintln!("{name}: {taken:?}, {} blocks", parsed.blocks.len());
        assert!(parsed.blocks.len() > 1_000, "{name}");
        assert!(taken < LIMIT, "{name}: {taken:?}");
    }
}
