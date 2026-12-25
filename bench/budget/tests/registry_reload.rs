//! A type note edited on disk is in force within one second (task #266; FR-STR-01,
//! FR-STR-02, US-10, NFR-PRF-03; ADR-0021 decisions 3 and 5).
//!
//! The 20k benchmark vault, the real watcher, its queue and the reconciler, composed
//! as serat-app's consumer composes them. There is no query compiler yet, so the
//! "dependent query" is what the executor will hold: the `spec_hash` it compiled
//! against, checked in a read snapshot, and the typed column a range predicate reads.
//!
//! The only test in this binary, so no other test loads the machine while it is timed.
//! One second is asserted on Linux and reported elsewhere (ADR-0019).

use std::sync::Arc;
use std::time::{Duration, Instant};

use budget::preset;
use rusqlite::Connection;
use serat_core::{ScalarKind, SchemaProvider};
use serat_index::external::Reconciler;
use serat_index::{IndexHandle, Reader, Staleness, index_path, rebuild, schema};
use serat_parse::CommonMarkParser;
use serat_vault::{Vault, Watcher, WatcherConfig, WorkQueue};

/// FR-STR-02.
const LIMIT: Duration = Duration::from_secs(1);
/// How long to wait before giving up where the limit is only reported.
const HANG: Duration = Duration::from_secs(60);

struct TempDir(std::path::PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `est` values of `project` notes held in the numeric column.
fn numeric_estimates(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT count(f.val_num) FROM fields f JOIN notes n ON n.id = f.note_id
          WHERE n.type = 'project' AND f.key = 'est' AND f.on_task = 0",
        [],
        |r| r.get(0),
    )
    .expect("count")
}

#[test]
fn a_type_note_edited_on_disk_reaches_dependent_queries_within_one_second() {
    let p = preset("20k").expect("preset");
    let work = TempDir(std::env::temp_dir().join(format!("budget-reload-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&work.0);
    let root = work.0.join("vault");
    vaultgen::generate(&vaultgen::Options {
        seed: vaultgen::DEFAULT_SEED,
        notes: p.notes,
        assets: p.assets,
        out: root.clone(),
        manifest: None,
        jobs: None,
        force: true,
        quiet: true,
    })
    .expect("generate");
    let vault = Vault::open(&root).expect("vault");
    let index = work.0.join("index");
    rebuild(&vault, &CommonMarkParser, &root, &index).expect("rebuild");

    let handle = IndexHandle::open(&index).expect("open");
    let reconciler = Reconciler::new(&handle);
    let reader = Reader::open(&index_path(&index)).expect("reader");
    let conn = schema::open(&index_path(&index)).expect("open");

    let before = reader.types().expect("types");
    let compiled = vec![(
        "project".to_owned(),
        before.spec_hash("project").map(str::to_owned),
    )];
    assert!(compiled[0].1.is_some(), "_types/Project.md declares it");
    assert_eq!(
        reader.check_types(&compiled, false).expect("check"),
        Staleness::Current
    );
    let typed = numeric_estimates(&conn);
    assert!(typed > 100, "enough rows to re-coerce: {typed}");

    let type_note = root.join("_types/Project.md");
    let original = std::fs::read_to_string(&type_note).expect("read");
    let edited = original.replace("name: est\n    type: number", "name: est\n    type: text");
    assert_ne!(edited, original, "the generator declares est as a number");

    let queue = Arc::new(WorkQueue::new());
    let watcher =
        Watcher::start(&vault, Arc::clone(&queue), WatcherConfig::default()).expect("watch");
    let limit = if cfg!(target_os = "linux") {
        LIMIT
    } else {
        HANG
    };
    let changed = Instant::now();
    std::fs::write(&type_note, edited).expect("write");
    loop {
        let left = limit.checked_sub(changed.elapsed()).unwrap_or_else(|| {
            panic!("the new declaration was not in force after {limit:?}");
        });
        let Some(first) = queue.pop_timeout(left) else {
            continue;
        };
        let mut paths = vec![first];
        paths.extend(queue.drain());
        // Returns once the writer has committed and re-coerced.
        reconciler
            .index_paths(&vault, &CommonMarkParser, &|_, _| false, &paths)
            .expect("index");
        if reader.check_types(&compiled, false).expect("check")
            == Staleness::Changed("project".to_owned())
        {
            break;
        }
    }
    let now = reader.types().expect("types");
    let est = now.type_spec("project").and_then(|t| t.field("est"));
    assert_eq!(est.map(|f| f.kind), Some(ScalarKind::Text));
    assert_eq!(numeric_estimates(&conn), 0, "rows follow the declaration");
    let took = changed.elapsed();
    println!("type note to new schema, {typed} values re-coerced: {took:?}");
    if cfg!(target_os = "linux") {
        assert!(took <= LIMIT, "{took:?}");
    }

    watcher.stop();
    handle.close().expect("close");
}
