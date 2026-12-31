//! The index never makes the vault folder (task #443; FR-VLT-04, NFR-REL-01, US-01):
//! with the drive gone, a folder at the vault's path on the disk below would be taken
//! for the vault. Only `.serat/` is made, below a root that is there.

use std::path::PathBuf;

use serat_core::IndexError;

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
    );
    let Err(RebuildFailed { error, kept }) = rebuilt else {
        panic!("rebuilt without a vault");
    };
    assert!(kept.is_none(), "nothing is left to serve from");
    f.refused(&error);
}

#[test]
fn a_file_where_serat_should_be_is_refused_and_left() {
    let f = Fixture::new();
    std::fs::write(&f.index, "a file").expect("in the way");
    let error = f.open().map(drop).expect_err("open");
    assert!(matches!(error, IndexError::Io { .. }), "{error:?}");
    assert_eq!(std::fs::read(&f.index).expect("kept"), b"a file");
}
