//! The index never makes the vault folder (task #443; FR-VLT-04, NFR-REL-01, US-01):
//! with the drive gone, a folder at the vault's path on the disk below would be taken
//! for the vault. Only `.serat/` is made, below a root that is there.

use std::path::PathBuf;
#[cfg(unix)]
use std::time::{Duration, Instant};

use serat_core::IndexError;
#[cfg(unix)]
use serat_core::{
    IndexOp, IndexWriter, LoadedNote, NoteSource, SourceEntry, VaultError, VaultPath,
};

#[cfg(unix)]
use crate::external::Reconciler;
use crate::external::support::{DiskVault, LineParser};
use crate::incremental::IndexHandle;
#[cfg(unix)]
use crate::incremental::RebuildFailed;
#[cfg(unix)]
use crate::writer::DEFAULT_QUEUE_DEPTH;

struct Fixture {
    dir: tempfile::TempDir,
    root: PathBuf,
    index: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("fixture");
        let root = dir.path().join("vault");
        std::fs::create_dir(&root).expect("root");
        std::fs::write(root.join("a.md"), "# A\n").expect("note");
        let index = root.join(".serat");
        Self { dir, root, index }
    }

    /// The drive goes.
    fn away(&self) -> PathBuf {
        let away = self.dir.path().join("away");
        std::fs::rename(&self.root, &away).expect("move");
        away
    }

    fn open(&self) -> Result<IndexHandle, IndexError> {
        crate::open::open_or_rebuild(
            &self.root,
            &self.index,
            &DiskVault::new(&self.root),
            &LineParser::default(),
            &|_| {},
        )
        .map(|(handle, _)| handle)
    }

    /// The error is one of an index that cannot be had, which the application shows
    /// as unavailable, not one of a damaged index, which it would rebuild.
    fn refused(&self, error: &IndexError) {
        assert!(matches!(error, IndexError::Io { .. }), "{error:?}");
        assert!(!self.root.exists(), "the vault folder was made again");
    }
}

#[test]
fn an_ordinary_first_open_makes_serat() {
    let f = Fixture::new();
    f.open().expect("open").close().expect("close");
    assert!(f.index.join("index.db").is_file());
    f.open().expect("`.serat/` already there is no error");
}

#[test]
fn an_open_of_a_missing_vault_makes_no_folder() {
    let f = Fixture::new();
    f.away();
    f.refused(&f.open().map(drop).expect_err("open"));
    f.refused(&IndexHandle::open(&f.index).map(drop).expect_err("handle"));
    let rebuilt = crate::rebuild::rebuild(
        &DiskVault::new(&f.root),
        &LineParser::default(),
        &f.root,
        &f.index,
    );
    f.refused(&rebuilt.map(drop).expect_err("rebuild"));
}

#[test]
fn a_retry_after_the_vault_went_makes_no_folder_and_works_once_it_is_back() {
    let f = Fixture::new();
    f.open().expect("open").close().expect("close");
    let away = f.away();
    for _ in 0..2 {
        f.refused(&f.open().map(drop).expect_err("retry"));
    }
    std::fs::rename(away, &f.root).expect("return");
    f.open().expect("back");
}

/// The vault can go after the lock is taken and before the database is opened.
// Unix only: Windows refuses to rename a folder that holds an open file, the lock's.
#[cfg(unix)]
#[test]
fn a_vault_that_goes_once_the_lock_is_held_is_not_made_again() {
    let f = Fixture::new();
    let lock = crate::lock::IndexLock::acquire(&f.index).expect("lock");
    f.away();
    let opened = IndexHandle::open_locked(&f.index, DEFAULT_QUEUE_DEPTH, lock, None);
    f.refused(&opened.map(drop).expect_err("open"));
}

// Unix only, for the same reason: the open index holds its files.
#[cfg(unix)]
#[test]
fn a_rebuild_in_use_after_the_vault_went_makes_no_folder() {
    let f = Fixture::new();
    let handle = f.open().expect("open");
    f.away();
    let rebuilt = handle.rebuild_in_place(
        &|| {},
        &DiskVault::new(&f.root),
        &LineParser::default(),
        &f.root,
        &crate::UNASKED,
    );
    let Err(RebuildFailed { error, kept }) = rebuilt else {
        panic!("rebuilt without a vault");
    };
    assert!(kept.is_none(), "nothing is left to serve from");
    f.refused(&error);
}

#[cfg(unix)]
/// Every commit fails as on a full disk (`SQLITE_FULL`), until the writer holds the batch.
fn hold_a_removal(handle: &IndexHandle, path: &str) {
    handle.fault_injector().fail_every_commit_with(13);
    handle
        .writer()
        .submit_blocking(IndexOp::Remove {
            path: VaultPath::new(path).expect("path"),
        })
        .expect("submit");
    let (status, started) = (handle.writer_status(), Instant::now());
    while !status.holding() {
        assert!(started.elapsed() < Duration::from_secs(30), "not held");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(unix)]
fn note() -> VaultPath {
    VaultPath::new("a.md").expect("path")
}

#[cfg(unix)]
fn rows(index: &std::path::Path) -> i64 {
    crate::schema::open(&crate::index_path(index))
        .expect("reader")
        .query_row(
            "SELECT count(*) FROM notes WHERE path = 'a.md'",
            [],
            |row| row.get(0),
        )
        .expect("count")
}

/// While a round reads its first file, the writer comes to hold a batch and then the
/// drive goes. Before that nothing is held, so the round is stopped only at its send.
#[cfg(unix)]
struct Going<'a>(&'a Fixture, DiskVault, &'a IndexHandle);

#[cfg(unix)]
impl NoteSource for Going<'_> {
    fn entries(&self) -> Result<Vec<SourceEntry>, VaultError> {
        self.1.entries()
    }

    fn load(&self, path: &VaultPath) -> Result<LoadedNote, VaultError> {
        if self.0.root.exists() {
            hold_a_removal(self.2, "b.pdf");
            self.0.away();
        }
        self.1.load(path)
    }
}

/// A watcher's round that finds its file gone with the vault, while a batch is held
/// (#423): it queues no removal, and makes no folder.
#[cfg(unix)]
#[test]
fn a_round_with_a_batch_held_and_the_vault_gone_sends_nothing() {
    let f = Fixture::new();
    let handle = f.open().expect("open");
    handle.writer().flush().expect("stored");
    let round = Reconciler::new(&handle).index_paths(
        &Going(&f, DiskVault::new(&f.root), &handle),
        &LineParser::default(),
        &|_, _| false,
        &[note()],
    );
    assert_eq!(round.map(drop), Err(IndexError::Holding));
    handle.fault_injector().stop_failing();
    handle.writer().flush().expect("the held batch is stored");
    let away = f.dir.path().join("away");
    assert_eq!(rows(&away.join(".serat")), 1, "the note's row stays");
    assert!(!f.root.exists(), "the vault folder was made again");
}

/// A rebuild of an index that holds a batch, after the vault went: the batch goes with
/// the old writer and is written nowhere, and no folder is made.
#[cfg(unix)]
#[test]
fn a_rebuild_with_a_batch_held_and_the_vault_gone_writes_nothing() {
    let f = Fixture::new();
    let handle = f.open().expect("open");
    handle.writer().flush().expect("stored");
    hold_a_removal(&handle, "a.md");
    let away = f.away();

    let rebuilt = handle.rebuild_in_place(
        &|| {},
        &DiskVault::new(&f.root),
        &LineParser::default(),
        &f.root,
        &crate::UNASKED,
    );
    let Err(RebuildFailed { error, kept }) = rebuilt else {
        panic!("rebuilt without a vault");
    };
    assert!(kept.is_none());
    f.refused(&error);
    assert_eq!(
        rows(&away.join(".serat")),
        1,
        "the held removal was written"
    );
}

#[test]
fn a_file_where_serat_should_be_is_refused_and_left() {
    let f = Fixture::new();
    std::fs::write(&f.index, "a file").expect("in the way");
    let error = f.open().map(drop).expect_err("open");
    assert!(matches!(error, IndexError::Io { .. }), "{error:?}");
    assert_eq!(std::fs::read(&f.index).expect("kept"), b"a file");
}

/// The folder goes once the question was answered, while the writer stops, and an empty
/// one stands in its place: no `.serat/` is made there, which would then be taken for
/// the sign that it is the vault (#455, #399).
#[cfg(unix)]
#[test]
fn a_folder_that_goes_after_the_question_gets_no_serat() {
    let f = Fixture::new();
    let handle = f.open().expect("open");
    let gone = std::cell::Cell::new(false);
    let confirm = || {
        if !gone.replace(true) {
            f.away();
            std::fs::create_dir(&f.root).expect("empty");
            return Ok(());
        }
        if f.index.is_dir() {
            return Ok(());
        }
        Err(IndexError::Vault {
            message: "not recognised".to_owned(),
        })
    };
    let asks = crate::OpenAsks {
        confirm: &confirm,
        closing: &|| false,
    };
    let vault = DiskVault::new(&f.root);
    let rebuilt = handle.rebuild_in_place(&|| {}, &vault, &LineParser::default(), &f.root, &asks);
    let rebuilt = rebuilt.map(|(_, report)| report.notes);
    assert!(rebuilt.is_err(), "ready with {rebuilt:?} notes");
    assert!(!f.index.exists(), "`.serat/` made in the empty folder");
}
