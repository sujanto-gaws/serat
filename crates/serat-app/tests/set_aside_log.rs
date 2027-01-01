//! TC-212 and TC-223 (#423 rule 2; FR-VLT-04, NFR-REL-01): a round in which one note is
//! set aside says so in one log line, with the number and the result code and no name.
//!
//! The line goes to stderr from the writer's thread, so the round runs in a child process
//! and the test reads what it wrote. Not in the lib tests, which spawn nothing (#189).

use std::path::Path;
use std::sync::{Arc, Mutex};

use serat_app::consumer::{ChangeNotifier, Indexer};
use serat_app::state::Events;
use serat_core::VaultPath;
use serat_index::IndexHandle;
use serat_vault::Vault;

const CHILD: &str = "SERAT_TEST_SET_ASIDE_CHILD";

/// Store `bad.md`, which the index refuses all but the row by name of, and a good note.
fn set_one_aside(dir: &Path) {
    let handle = IndexHandle::open(&dir.join(".serat")).expect("index");
    let conn = rusqlite::Connection::open(dir.join(".serat").join("index.db")).expect("db");
    let zeros = "0".repeat(64);
    conn.execute_batch(&format!(
        "CREATE TRIGGER t_bad BEFORE INSERT ON notes
         WHEN new.path = 'bad.md' AND new.hash <> '{zeros}'
         BEGIN SELECT RAISE(ABORT, 'refused'); END;"
    ))
    .expect("trigger");
    let notifier = Arc::new(ChangeNotifier::new(
        "v1".to_owned(),
        Arc::new(Events::default()),
    ));
    let vault = Arc::new(Vault::open(dir).expect("vault"));
    let indexer = Indexer::new(vault, Arc::new(Mutex::new(Some(handle))), notifier);
    let paths = ["bad.md", "good.md"].map(|name| {
        std::fs::write(dir.join(name), "# a note\n").expect("write");
        VaultPath::new(name).expect("path")
    });
    indexer.index_paths(&paths);
    let set_aside: i64 = conn
        .query_row(
            "SELECT count(*) FROM notes WHERE path = 'bad.md' AND hash = ?1",
            [&zeros],
            |row| row.get(0),
        )
        .expect("query");
    assert_eq!(set_aside, 1, "the note was not set aside");
}

#[test]
fn a_note_set_aside_is_logged_once_without_its_name() {
    if let Some(dir) = std::env::var_os(CHILD) {
        set_one_aside(Path::new(&dir));
        return;
    }
    let dir = tempfile::tempdir().expect("fixture");
    let child = std::process::Command::new(std::env::current_exe().expect("this test"))
        .args([
            "--exact",
            "a_note_set_aside_is_logged_once_without_its_name",
            "--nocapture",
        ])
        .env(CHILD, dir.path())
        .output()
        .expect("child");
    let said = String::from_utf8_lossy(&child.stderr);
    assert!(child.status.success(), "{said}");
    let lines: Vec<_> = said.lines().filter(|l| l.contains("set aside")).collect();
    assert_eq!(lines.len(), 1, "{said}");
    let code = lines[0]
        .strip_prefix("serat: index: 1 operations set aside, result code ")
        .expect("the line");
    assert!(code.parse::<i32>().is_ok(), "{code}");
    assert!(!said.contains("bad.md"), "{said}");
}
