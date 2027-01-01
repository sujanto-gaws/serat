//! Task #394, architecture §3.4: a rebuild that failed leaves nothing held that would
//! block the next try.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serat_core::{
    LoadedNote, NoteParser, NoteSource, ParseError, ParsedNote, SourceEntry, VaultError, VaultPath,
};

use crate::IndexHandle;
use crate::in_use::Removal;
use crate::lock::IndexLock;

const FILES: [&str; 3] = ["index.db", "index.db-wal", "index.db-shm"];

struct Source {
    enumerates: bool,
}

impl NoteSource for Source {
    fn entries(&self) -> Result<Vec<SourceEntry>, VaultError> {
        if self.enumerates {
            return Ok(Vec::new());
        }
        Err(VaultError::NotFound {
            path: "the vault".to_owned(),
        })
    }

    fn load(&self, path: &VaultPath) -> Result<LoadedNote, VaultError> {
        Err(VaultError::NotFound {
            path: path.as_str().to_owned(),
        })
    }
}

const WHOLE: Source = Source { enumerates: true };
const BROKEN: Source = Source { enumerates: false };

struct NoParser;

impl NoteParser for NoParser {
    fn parse(&self, _: &VaultPath, _: &[u8]) -> Result<ParsedNote, ParseError> {
        Ok(ParsedNote::default())
    }
}

/// A file that cannot be removed until this drops: on Windows by a handle without
/// delete sharing, as another program holds one.
#[cfg(windows)]
fn hold(file: &Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt as _;
    const SHARE_READ_WRITE: u32 = 0x1 | 0x2;
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(SHARE_READ_WRITE)
        .open(file)
        .expect("hold")
}

#[cfg(not(windows))]
fn hold(file: &Path) -> crate::rebuild::Held {
    crate::rebuild::hold_against_removal(file)
}

/// Nothing of this process has one of the index's files open.
#[cfg(target_os = "linux")]
fn assert_no_file_is_open(index_dir: &Path) {
    let dir = std::fs::canonicalize(index_dir).expect("index dir");
    let open: Vec<PathBuf> = std::fs::read_dir("/proc/self/fd")
        .expect("fds")
        .filter_map(|fd| std::fs::read_link(fd.ok()?.path()).ok())
        .filter(|target| target.starts_with(&dir))
        .filter(|target| {
            let name = target.file_name().unwrap_or_default().to_string_lossy();
            let name = name.trim_end_matches(" (deleted)");
            FILES.contains(&name) || name == "index.lock"
        })
        .collect();
    assert!(open.is_empty(), "still open: {open:?}");
}

/// Windows refuses this open while anyone has the file open.
#[cfg(windows)]
fn assert_no_file_is_open(index_dir: &Path) {
    use std::os::windows::fs::OpenOptionsExt as _;
    for name in FILES.into_iter().chain(["index.lock"]) {
        let file = index_dir.join(name);
        if file.exists() {
            std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&file)
                .unwrap_or_else(|err| panic!("{name} is still open: {err}"));
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn assert_no_file_is_open(_: &Path) {}

fn assert_released(root: &Path, index_dir: &Path) {
    assert_no_file_is_open(index_dir);
    drop(IndexLock::acquire(index_dir).expect("the lock"));
    drop(Removal::take(&crate::index_path(index_dir), Duration::ZERO).expect("no reader is left"));
    // The cause is gone: the next try succeeds.
    let (handle, _) = open(root, index_dir, &WHOLE).expect("the next open");
    handle.close().expect("close");
}

fn open(
    root: &Path,
    index_dir: &Path,
    source: &Source,
) -> Result<(IndexHandle, Option<crate::rebuild::RebuildReport>), serat_core::IndexError> {
    crate::open_or_rebuild(root, index_dir, source, &NoParser, &|_| {})
}

fn built() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().expect("tempdir");
    let index_dir = root.path().join(".serat");
    let (handle, _) = open(root.path(), &index_dir, &WHOLE).expect("build");
    handle.close().expect("close");
    (root, index_dir)
}

/// Another `user_version`, at its place in the header, so that the next open rebuilds.
fn outdate(index_dir: &Path) {
    let db = crate::index_path(index_dir);
    let mut bytes = std::fs::read(&db).expect("index.db");
    bytes[60..64].copy_from_slice(&1_u32.to_be_bytes());
    std::fs::write(&db, bytes).expect("index.db");
}

#[test]
fn an_open_that_cannot_remove_a_file_holds_nothing_afterwards() {
    for name in FILES {
        let (root, index_dir) = built();
        outdate(&index_dir);
        let held = hold(&index_dir.join(name));
        assert!(open(root.path(), &index_dir, &WHOLE).is_err(), "{name}");
        drop(held);
        assert_released(root.path(), &index_dir);
    }
}

// The second look at the folder (serat-app), on every platform: a refusal under the lock
// comes before any index file is opened or removed, and gives the lock back.
#[test]
fn an_open_refused_under_the_lock_touches_no_index_file() {
    let (root, index_dir) = built();
    outdate(&index_dir);
    let files = || FILES.map(|name| std::fs::read(index_dir.join(name)).ok());
    let before = files();
    // Yes before the lock, no under it.
    let asked = std::cell::Cell::new(0);
    let refused = crate::open_or_rebuild_confirmed(
        root.path(),
        &index_dir,
        &WHOLE,
        &NoParser,
        &|_| {},
        None,
        &crate::OpenAsks {
            confirm: &|| {
                asked.set(asked.get() + 1);
                if asked.get() == 1 {
                    return Ok(());
                }
                Err(serat_core::IndexError::Io {
                    message: "another folder".to_owned(),
                })
            },
            closing: &|| false,
        },
    );
    assert!(
        matches!(&refused, Err(serat_core::IndexError::Io { message }) if message == "another folder"),
        "{:?}",
        refused.err()
    );
    assert_eq!(files(), before);
    assert_released(root.path(), &index_dir);
}

// Task #399: taking the lock makes `.serat/`, so the first question comes before it.
#[test]
fn an_open_refused_before_the_lock_makes_nothing() {
    let root = tempfile::tempdir().expect("temp");
    let index_dir = root.path().join(".serat");
    let refused = crate::open_or_rebuild_confirmed(
        root.path(),
        &index_dir,
        &WHOLE,
        &NoParser,
        &|_| {},
        None,
        &crate::OpenAsks {
            confirm: &|| {
                Err(serat_core::IndexError::Io {
                    message: "another folder".to_owned(),
                })
            },
            closing: &|| false,
        },
    );
    assert!(refused.is_err());
    assert!(!index_dir.exists(), "made before the question");
}

#[test]
fn an_open_whose_build_fails_holds_nothing_afterwards() {
    let (root, index_dir) = built();
    outdate(&index_dir);
    assert!(open(root.path(), &index_dir, &BROKEN).is_err());
    assert_released(root.path(), &index_dir);
}

#[test]
fn a_rebuild_in_place_that_cannot_remove_a_file_holds_nothing_afterwards() {
    for name in FILES {
        let (root, index_dir) = built();
        let (handle, _) = open(root.path(), &index_dir, &WHOLE).expect("open");
        let held = hold(&index_dir.join(name));
        let failed = handle
            .rebuild_in_place(&|| {}, &WHOLE, &NoParser, root.path(), &crate::UNASKED)
            .expect_err(name);
        // Given back or not, once it is dropped nothing is left of it.
        drop(failed);
        drop(held);
        assert_released(root.path(), &index_dir);
    }
}

#[test]
fn a_rebuild_in_place_whose_build_fails_gives_no_handle_and_holds_nothing() {
    let (root, index_dir) = built();
    let (handle, _) = open(root.path(), &index_dir, &WHOLE).expect("open");
    let failed = handle
        .rebuild_in_place(&|| {}, &BROKEN, &NoParser, root.path(), &crate::UNASKED)
        .expect_err("broken");
    assert!(failed.kept.is_none());
    assert_released(root.path(), &index_dir);
}
