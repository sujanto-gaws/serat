//! One note that panics the parser costs that note's contents and nothing else: not the
//! rebuild, the catch-up, the watcher's round, the save or the writer (#400; NFR-REL-01,
//! FR-VLT-01, FR-VLT-04).

mod support;

use std::fs;
use std::path::Path;

use serat_core::{IndexWriter as _, NoteParser, NoteSource, ParseError, ParsedNote, VaultPath};
use serat_index::external::{CatchUp, Reconciler};
use serat_index::{IndexHandle, rebuild};
use support::{DiskVault, LineParser, SpyEcho};

/// `LineParser`, panicking on any note that holds `PANIC`.
#[derive(Default)]
struct Panics(LineParser);

impl NoteParser for Panics {
    fn parse(&self, path: &VaultPath, bytes: &[u8]) -> Result<ParsedNote, ParseError> {
        assert!(
            !bytes.windows(5).any(|window| window == b"PANIC"),
            "the parser fails on this note"
        );
        self.0.parse(path, bytes)
    }
}

fn path(text: &str) -> VaultPath {
    VaultPath::new(text).expect("path")
}

fn write(root: &Path, relative: &str, body: &str) {
    fs::write(root.join(relative), body).expect("write");
}

/// Whether `note` is listed, and whether it has any block.
fn row(index: &Path, note: &str) -> Option<bool> {
    let conn = rusqlite::Connection::open(serat_index::index_path(index)).expect("open");
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM blocks b WHERE b.note_id = n.id) FROM notes n WHERE n.path = ?1",
        [note],
        |row| row.get(0),
    )
    .ok()
}

#[test]
fn a_note_that_panics_the_parser_is_listed_by_name_and_stops_nothing() {
    let dir = tempfile::tempdir().expect("temp");
    let root = dir.path().join("vault");
    let index = dir.path().join("index");
    fs::create_dir_all(&root).expect("mkdir");
    write(&root, "a.md", "# A\n");
    write(&root, "bad.md", "PANIC\n");
    write(&root, "z.md", "# Z\n");
    let source = DiskVault::new(&root);
    let parser = Panics::default();

    // A rebuild.
    rebuild(&source, &parser, &root, &index).expect("rebuild");
    assert_eq!(row(&index, "bad.md"), Some(false));
    assert_eq!(row(&index, "z.md"), Some(true));

    // A catch-up.
    let handle = IndexHandle::open(&index).expect("open");
    write(&root, "b.md", "PANIC\n");
    write(&root, "c.md", "# C\n");
    let entries = source.entries().expect("walk");
    let reconciler = Reconciler::new(&handle);
    let outcome = reconciler
        .catch_up(&source, &parser, &entries, CatchUp::PathsAndMtime, None)
        .expect("catch-up");
    assert_eq!(outcome.unparsed, 1, "{outcome:?}");
    assert_eq!(row(&index, "b.md"), Some(false));
    assert_eq!(row(&index, "c.md"), Some(true));

    // A watcher's round.
    write(&root, "d.md", "PANIC\n");
    write(&root, "e.md", "# E\n");
    let outcome = reconciler
        .index_paths(
            &source,
            &parser,
            &|_, _| false,
            &[path("d.md"), path("e.md")],
        )
        .expect("round");
    assert_eq!(outcome.unparsed, 1, "{outcome:?}");
    assert_eq!(row(&index, "d.md"), Some(false));
    assert_eq!(row(&index, "e.md"), Some(true));

    // A save that turns a good note into one, and the next save that mends it.
    let echo = SpyEcho::default();
    for (body, blocks) in [("PANIC\n", false), ("# mended\n", true)] {
        write(&root, "a.md", body);
        handle
            .apply(&source, &parser, &echo, &path("a.md"))
            .expect("apply");
        handle.writer().flush().expect("flush");
        assert_eq!(row(&index, "a.md"), Some(blocks));
        assert_eq!(fs::read_to_string(root.join("a.md")).expect("read"), body);
    }
    handle.close().expect("close");
}
