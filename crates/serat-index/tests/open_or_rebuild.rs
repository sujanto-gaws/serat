//! Cold start: detecting an index that cannot be used, and rebuilding it (I6).
//!
//! NFR-REL-02 and US-07. Its acceptance criterion — given a truncated index file, when
//! the app starts, then it detects the corruption and rebuilds automatically — is the
//! only one of P0's seven requirements that nothing had exercised.

mod support;

use std::fs;
use std::path::Path;
use std::sync::Mutex;

use serat_index::{IndexStatus, RebuildReason, open_or_rebuild, schema};
use support::{DiskVault, FakeVault, LineParser, vault_fixture};

/// Every status published, in order, so a test can assert what a consumer saw rather
/// than only where things ended up. The order is the requirement.
#[derive(Debug, Default)]
struct Recorder(Mutex<Vec<IndexStatus>>);

impl Recorder {
    fn sink(&self) -> impl Fn(IndexStatus) + '_ {
        move |status| {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(status);
        }
    }

    fn seen(&self) -> Vec<IndexStatus> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

fn open(dir: &Path, recorder: &Recorder) -> Result<Option<usize>, serat_core::IndexError> {
    let vault = vault_fixture();
    let parser = LineParser::default();
    let (handle, report) = open_or_rebuild(
        Path::new("C:/vaults/serat"),
        dir,
        &vault,
        &parser,
        &recorder.sink(),
    )?;
    handle.close()?;
    Ok(report.map(|report| report.notes))
}

/// Build a usable index the way the application would.
fn seed(dir: &Path) {
    let recorder = Recorder::default();
    open(dir, &recorder).expect("seed");
}

#[test]
fn an_absent_index_is_built_and_the_reason_says_so() {
    let dir = tempfile::tempdir().expect("temp");
    let recorder = Recorder::default();

    let notes = open(dir.path(), &recorder).expect("open");
    assert_eq!(notes, Some(3));
    assert_eq!(
        recorder.seen(),
        vec![
            IndexStatus::Opening,
            IndexStatus::Rebuilding {
                reason: RebuildReason::NoIndex
            },
            IndexStatus::Ready,
        ]
    );
}

#[test]
fn a_usable_index_is_opened_without_rebuilding() {
    let dir = tempfile::tempdir().expect("temp");
    seed(dir.path());

    let recorder = Recorder::default();
    let report = open(dir.path(), &recorder).expect("open");

    assert_eq!(report, None, "a usable index was rebuilt anyway");
    assert_eq!(
        recorder.seen(),
        vec![IndexStatus::Opening, IndexStatus::Ready],
        "a second open must not rebuild"
    );
}

#[test]
fn the_state_is_published_before_the_rebuild_rather_than_after() {
    // The constraint S1's measurements turned into a requirement. §3.4's t_usable waits
    // for the index state to be KNOWN, and Rebuilding settles that exactly as Ready
    // does — so publishing only after the rebuild would put a full reindex inside the
    // window budget, and on the vault that most needs the window up, the application
    // would report itself unusable for thirty seconds.
    //
    // Asserted by ordering rather than by timing: the status must be published while
    // the source has not yet been asked for anything.
    let dir = tempfile::tempdir().expect("temp");
    let vault = vault_fixture();
    let parser = LineParser::default();

    let published_before_any_work = Mutex::new(None::<bool>);
    let on_status = |status: IndexStatus| {
        if matches!(status, IndexStatus::Rebuilding { .. }) {
            let mut slot = published_before_any_work
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // The rebuild's first act is to enumerate; if it has not done so, no work
            // has started.
            *slot = Some(vault.entries_called() == 0);
        }
    };

    let (handle, _) = open_or_rebuild(
        Path::new("C:/vaults/serat"),
        dir.path(),
        &vault,
        &parser,
        &on_status,
    )
    .expect("open");
    handle.close().expect("close");

    assert_eq!(
        *published_before_any_work
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        Some(true),
        "Rebuilding was published after the rebuild had already started reading the \
         vault; a consumer waiting for the index state to be known would wait for the \
         whole rebuild"
    );
}

#[test]
fn a_truncated_index_is_detected_and_rebuilt() {
    // NFR-REL-02's acceptance criterion, and the one P0 requirement nothing had
    // exercised. One page, not a percentage: SQLite derives the page count from the
    // file length by integer division, so a cut smaller than a page is invisible to the
    // stamp (F-43, corrected twice).
    let dir = tempfile::tempdir().expect("temp");
    seed(dir.path());

    let path = serat_index::index_path(dir.path());
    let before = fs::metadata(&path).expect("stat").len();
    assert!(before > 8_192, "the fixture index is too small to truncate");

    let file = fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .expect("open");
    file.set_len(before - 4_096).expect("truncate one page");
    drop(file);

    let recorder = Recorder::default();
    let notes = open(dir.path(), &recorder).expect("open");

    assert_eq!(notes, Some(3), "the vault was not reindexed");
    let seen = recorder.seen();
    assert!(
        matches!(
            seen.as_slice(),
            [
                IndexStatus::Opening,
                IndexStatus::Rebuilding {
                    reason: RebuildReason::Corrupt
                },
                IndexStatus::Ready
            ]
        ),
        "a truncated index did not produce a corruption rebuild: {seen:?}"
    );
    assert_eq!(
        schema::inspect(&serat_index::index_path(dir.path())).expect("inspect"),
        serat_index::IndexState::Ready
    );
}

#[test]
fn a_file_that_is_not_a_database_is_rebuilt_rather_than_refused() {
    let dir = tempfile::tempdir().expect("temp");
    fs::create_dir_all(dir.path()).expect("mkdir");
    fs::write(
        serat_index::index_path(dir.path()),
        b"this is a text file that someone put here",
    )
    .expect("write");

    let recorder = Recorder::default();
    let notes = open(dir.path(), &recorder).expect("open");

    assert_eq!(notes, Some(3));
    assert!(recorder.seen().contains(&IndexStatus::Rebuilding {
        reason: RebuildReason::Corrupt
    }));
}

#[test]
fn a_schema_version_that_does_not_match_rebuilds_rather_than_migrates() {
    // ADR-0002. There is no migration path and a mismatch is not an error; it is the
    // ordinary way a new build meets an old index.
    let dir = tempfile::tempdir().expect("temp");
    seed(dir.path());
    {
        let conn = schema::open(&serat_index::index_path(dir.path())).expect("open");
        conn.execute_batch("PRAGMA user_version = 99;")
            .expect("bump");
    }

    let recorder = Recorder::default();
    open(dir.path(), &recorder).expect("open");
    assert!(recorder.seen().contains(&IndexStatus::Rebuilding {
        reason: RebuildReason::SchemaChanged
    }));
}

#[test]
fn a_version_17_index_is_rebuilt_with_the_version_18_indexes() {
    // ADR-0022 Amendment 2 (task #297): 18 widens ix_links_dst and adds the partial
    // ix_notes_not_local. The file is put back to 17's shape, so only a rebuild can give
    // it the new one.
    let dir = tempfile::tempdir().expect("temp");
    seed(dir.path());
    let path = serat_index::index_path(dir.path());
    {
        let conn = schema::open(&path).expect("open");
        conn.execute_batch(
            "DROP INDEX ix_notes_not_local;
             DROP INDEX ix_links_dst;
             CREATE INDEX ix_links_dst ON links(dst_note);
             PRAGMA user_version = 17;",
        )
        .expect("17");
    }

    let recorder = Recorder::default();
    let notes = open(dir.path(), &recorder).expect("open");
    assert_eq!(notes, Some(3));
    assert!(recorder.seen().contains(&IndexStatus::Rebuilding {
        reason: RebuildReason::SchemaChanged
    }));

    let conn = schema::open(&path).expect("open");
    let value = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).expect(sql) };
    assert_eq!(value("PRAGMA user_version"), schema::INDEX_VERSION);
    assert_eq!(
        value("SELECT count(*) FROM pragma_index_info('ix_links_dst')"),
        2
    );
    assert_eq!(
        value("SELECT count(*) FROM sqlite_master WHERE name = 'ix_notes_not_local'"),
        1
    );
}

/// Each file of a flat vault with its bytes and mtime.
fn vault_files(root: &Path) -> Vec<(std::path::PathBuf, Vec<u8>, std::time::SystemTime)> {
    let mut found: Vec<_> = fs::read_dir(root)
        .expect("read dir")
        .map(|entry| {
            let path = entry.expect("entry").path();
            let bytes = fs::read(&path).expect("read");
            let mtime = fs::metadata(&path).and_then(|m| m.modified());
            (path, bytes, mtime.expect("mtime"))
        })
        .collect();
    found.sort();
    found
}

#[test]
fn a_version_18_index_is_rebuilt_with_the_version_19_fields_index_and_no_file_changes() {
    // ADR-0022 Amendment 4 decision 1 (task #343): 19 puts on_task in ix_fields_note_key.
    // The file is put back to 18's shape, so only a rebuild can give it the new one. The
    // vault is real files on disk, apart from the index, and the rebuild leaves every one
    // of them alone (C-02).
    let root = tempfile::tempdir().expect("vault");
    fs::write(root.path().join("a.md"), "# A\n\n[[b]]\n").expect("a");
    fs::write(root.path().join("b.md"), "---\ntype: x\n---\nB\n").expect("b");
    let index = tempfile::tempdir().expect("index");
    let vault = DiskVault::new(root.path());
    let parser = LineParser::default();
    let recorder = Recorder::default();
    let reopen = || {
        let (handle, report) =
            open_or_rebuild(root.path(), index.path(), &vault, &parser, &recorder.sink())
                .expect("open");
        handle.close().expect("close");
        report.map(|report| report.notes)
    };
    assert_eq!(reopen(), Some(2));
    let path = serat_index::index_path(index.path());
    {
        let conn = schema::open(&path).expect("open");
        conn.execute_batch(
            "DROP INDEX ix_links_tag;
             DROP INDEX ix_fields_note_key;
             CREATE INDEX ix_fields_note_key ON fields(note_id, key, val_text);
             PRAGMA user_version = 18;",
        )
        .expect("18");
    }
    let before = vault_files(root.path());

    assert_eq!(reopen(), Some(2));
    assert!(recorder.seen().contains(&IndexStatus::Rebuilding {
        reason: RebuildReason::SchemaChanged
    }));
    assert_eq!(vault_files(root.path()), before);

    let conn = schema::open(&path).expect("open");
    let value = |sql: &str| -> String { conn.query_row(sql, [], |r| r.get(0)).expect(sql) };
    assert_eq!(
        value("SELECT CAST(user_version AS TEXT) FROM pragma_user_version"),
        schema::INDEX_VERSION.to_string()
    );
    assert_eq!(
        value(
            "SELECT group_concat(name, ',' ORDER BY seqno)
               FROM pragma_index_info('ix_fields_note_key')"
        ),
        "note_id,key,on_task,val_text"
    );
    assert_eq!(
        value(
            "SELECT group_concat(name, ',' ORDER BY seqno) FROM pragma_index_info('ix_links_tag')"
        ),
        "src_note,dst_fold"
    );
}

#[test]
fn an_interrupted_rebuild_is_finished_on_the_next_open() {
    // The property that makes a crash mid-rebuild recoverable: state stays 'building'
    // until the last step, so an index whose process died is rebuilt rather than
    // trusted.
    let dir = tempfile::tempdir().expect("temp");
    seed(dir.path());
    {
        let conn = schema::open(&serat_index::index_path(dir.path())).expect("open");
        conn.execute_batch("UPDATE index_meta SET state = 'building';")
            .expect("interrupt");
    }

    let recorder = Recorder::default();
    open(dir.path(), &recorder).expect("open");
    assert!(recorder.seen().contains(&IndexStatus::Rebuilding {
        reason: RebuildReason::Interrupted
    }));
}

#[test]
fn an_index_describing_a_tree_that_is_not_there_is_rebuilt() {
    // §3.4 step 5, as task #120 leaves it. The trigger is no longer that the recorded
    // root differs — that alone is `IndexState::RootChanged`, a value, and this vault
    // did not move so much as get its `.serat/` copied — but that not one path in the
    // index names a file under the root being opened.
    //
    // The root here is a directory that does not exist, so the probe finds nothing and
    // the verdict is unambiguous. The half this cannot reach is the *other* answer, a
    // root that changed and an index that still describes it, which needs a real tree
    // on real disk: `vault_identity.rs` (F-136's gap on this path).
    let dir = tempfile::tempdir().expect("temp");
    seed(dir.path());

    let vault = vault_fixture();
    let parser = LineParser::default();
    let recorder = Recorder::default();
    let (handle, report) = open_or_rebuild(
        Path::new("C:/vaults/somewhere-else"),
        dir.path(),
        &vault,
        &parser,
        &recorder.sink(),
    )
    .expect("open");
    handle.close().expect("close");

    assert!(report.is_some(), "an index from another vault was reused");
    assert!(recorder.seen().contains(&IndexStatus::Rebuilding {
        reason: RebuildReason::ForeignVault
    }));
}

#[test]
fn a_rebuild_that_fails_leaves_unavailable_rather_than_retrying() {
    // §7.1's rule applied to the index: a rebuild that fails will fail again, and an
    // indexer spinning on a vault the user cannot fix is worse than one that stops and
    // says so. The vault refuses to be enumerated at all, which is the one failure a
    // rebuild cannot skip past.
    let dir = tempfile::tempdir().expect("temp");
    let vault = FakeVault::with(&[]).refusing_to_enumerate();
    let parser = LineParser::default();
    let recorder = Recorder::default();

    let outcome = open_or_rebuild(
        Path::new("C:/vaults/serat"),
        dir.path(),
        &vault,
        &parser,
        &recorder.sink(),
    );

    assert!(
        outcome.is_err(),
        "a rebuild that could not run reported success"
    );
    let seen = recorder.seen();
    assert_eq!(
        seen.last(),
        Some(&IndexStatus::Unavailable),
        "a failed rebuild did not end in Unavailable: {seen:?}"
    );
    assert_eq!(
        seen.iter()
            .filter(|status| matches!(status, IndexStatus::Rebuilding { .. }))
            .count(),
        1,
        "the rebuild was retried; §7.1 says it must not be"
    );
}
