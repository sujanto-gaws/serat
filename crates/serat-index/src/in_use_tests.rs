//! A rebuild removes `index.db` only once nobody has it open (task #389). Linux would
//! remove an open file, so what is checked is the order: the file is still the same
//! while a connection is held, and the rebuild finishes after it is closed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serat_core::{
    IndexError, LoadedNote, NoteParser, NoteSource, ParsedNote, SourceEntry, VaultError, VaultPath,
};

use super::{Lease, Removal};

type Pause = (Sender<()>, Receiver<()>);

static PAUSES: Mutex<BTreeMap<PathBuf, Pause>> = Mutex::new(BTreeMap::new());

/// Called with each lease taken: holds the taker there once, if a test asked for it.
pub(super) fn taken(db: &Path) {
    let pause = PAUSES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(db);
    if let Some((reached, release)) = pause {
        let _ = reached.send(());
        let _ = release.recv_timeout(Duration::from_secs(30));
    }
}

/// Hold whoever next takes a lease on `db`, until the sender is used or dropped.
fn pause_next(db: &Path) -> (Receiver<()>, Sender<()>) {
    let (reached, at) = channel();
    let (release, wait) = channel();
    PAUSES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(db.to_path_buf(), (reached, wait));
    (at, release)
}

/// An empty vault.
struct Empty;

impl NoteSource for Empty {
    fn entries(&self) -> Result<Vec<SourceEntry>, VaultError> {
        Ok(Vec::new())
    }

    fn load(&self, path: &VaultPath) -> Result<LoadedNote, VaultError> {
        Err(VaultError::NotFound {
            path: path.as_str().to_owned(),
        })
    }
}

struct NoParser;

impl NoteParser for NoParser {
    fn parse(&self, _: &VaultPath, _: &[u8]) -> Result<ParsedNote, serat_core::ParseError> {
        Ok(ParsedNote::default())
    }
}

fn built() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    crate::rebuild::rebuild(&Empty, &NoParser, dir.path(), dir.path()).expect("build");
    let db = crate::index_path(dir.path());
    (dir, db)
}

#[cfg(unix)]
fn identity(db: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(db).ok().map(|m| m.ino())
}

#[cfg(not(unix))]
fn identity(db: &Path) -> Option<u64> {
    db.exists().then_some(0)
}

/// `open` leaves a connection open until what it returns is dropped, by `close`. A
/// rebuild started meanwhile must not remove the file, and must finish afterwards.
fn waits_for<T>(what: &str, dir: &Path, db: &Path, held: T, close: impl FnOnce(T)) {
    let before = identity(db);
    let (done, finished) = channel();
    let root = dir.to_path_buf();
    // Kept open, so that a new file cannot take the old one's inode number.
    #[cfg(unix)]
    let keep = std::fs::File::open(db).expect("open");
    let rebuild = std::thread::spawn(move || {
        let result = crate::rebuild::rebuild(&Empty, &NoParser, &root, &root);
        let _ = done.send(());
        result
    });
    assert!(
        finished.recv_timeout(Duration::from_millis(400)).is_err(),
        "{what}: the rebuild did not wait"
    );
    assert_eq!(identity(db), before, "{what}: removed while open");
    // New readers are refused while it waits, so that the wait ends.
    assert!(
        matches!(Lease::take(db), Err(IndexError::InUse { .. })),
        "{what}"
    );
    close(held);
    finished
        .recv_timeout(Duration::from_secs(20))
        .unwrap_or_else(|_| panic!("{what}: the rebuild never finished"));
    rebuild.join().expect("join").expect(what);
    #[cfg(unix)]
    assert_ne!(identity(db), before, "{what}: not rebuilt");
    #[cfg(unix)]
    drop(keep);
}

/// A connection that a call opens and closes by itself: the call is held in it.
fn waits_for_call(what: &str, call: impl FnOnce(PathBuf, PathBuf) + Send + 'static) {
    let (dir, db) = built();
    let (reached, release) = pause_next(&db);
    let (root, path) = (dir.path().to_path_buf(), db.clone());
    let caller = std::thread::spawn(move || call(root, path));
    reached
        .recv_timeout(Duration::from_secs(10))
        .unwrap_or_else(|_| panic!("{what}: no lease was taken"));
    waits_for(what, dir.path(), &db, caller, |caller| {
        drop(release);
        caller.join().expect(what);
    });
}

#[test]
fn a_reader_of_a_command_is_waited_for() {
    let (dir, db) = built();
    let reader = crate::read::Reader::open(&db).expect("reader");
    waits_for("reader", dir.path(), &db, reader, drop);
}

#[test]
fn a_search_connection_still_held_by_a_search_is_waited_for() {
    let (dir, db) = built();
    let conn = crate::read::SearchConn::open_with_generation(&db, Arc::new(AtomicU64::new(0)))
        .expect("search connection");
    waits_for("search", dir.path(), &db, conn, drop);
}

#[test]
fn a_tree_read_is_waited_for() {
    waits_for_call("tree", |_, db| {
        let _ = crate::tree::read_tree_rows(&db);
    });
}

#[test]
fn a_switcher_build_is_waited_for() {
    waits_for_call("switcher", |_, db| {
        let _ = crate::switcher::Corpus::from_index(&db);
    });
}

#[test]
fn the_index_check_is_waited_for() {
    waits_for_call("quick_check", |dir, _| {
        let _ = crate::check::quick_check(&dir);
    });
}

#[test]
fn a_reconciliation_round_is_waited_for() {
    let (dir, db) = built();
    let handle = crate::IndexHandle::open(dir.path()).expect("open");
    let reconciler = crate::external::Reconciler::new(&handle);
    drop(handle);
    let (reached, release) = pause_next(&db);
    let round = std::thread::spawn(move || {
        let path = VaultPath::new("a.md").expect("path");
        // Its writer is gone, as during a rebuild.
        let _ = reconciler.index_paths(&Empty, &NoParser, &|_, _| false, &[path]);
    });
    reached
        .recv_timeout(Duration::from_secs(10))
        .expect("no lease was taken");
    waits_for("reconciliation", dir.path(), &db, round, |round| {
        drop(release);
        round.join().expect("round");
    });
}

#[test]
fn a_reader_that_stays_fails_the_removal_with_the_file_untouched() {
    let (_dir, db) = built();
    let held = Lease::take(&db).expect("lease");
    let started = Instant::now();
    let error = Removal::take(&db, Duration::from_millis(200)).expect_err("held");
    assert!(started.elapsed() >= Duration::from_millis(200));
    assert!(
        error.to_string().contains("still being read (1 open)"),
        "{error}"
    );
    assert!(db.exists());
    // Readers are let in again.
    drop(Lease::take(&db).expect("lease"));
    drop(held);
    let removal = Removal::take(&db, Duration::ZERO).expect("free");
    assert!(Lease::take(&db).is_err());
    assert!(Removal::take(&db, Duration::ZERO).is_err());
    drop(removal);
    drop(Lease::take(&db).expect("lease"));
}

/// The replaced handle's writer and checkpointer are joined before the file goes: no
/// lease needed, and the writer held before its commit shows the order.
#[test]
fn the_replaced_handles_writer_is_waited_for() {
    let (dir, db) = built();
    let handle = crate::IndexHandle::open(dir.path()).expect("open");
    let gate = handle.commit_gate();
    let hold = gate.hold();
    handle
        .writer()
        .submit_blocking(serat_core::IndexOp::Remove {
            path: VaultPath::new("a.md").expect("path"),
        })
        .expect("submit");
    assert!(hold.wait_reached(Duration::from_secs(10)));
    let before = identity(&db);
    #[cfg(unix)]
    let keep = std::fs::File::open(&db).expect("open");
    let (done, finished) = channel();
    let root = dir.path().to_path_buf();
    let rebuild = std::thread::spawn(move || {
        let result = handle.rebuild_in_place(&|| {}, &Empty, &NoParser, &root, &crate::UNASKED);
        let _ = done.send(());
        result.map(|_| ())
    });
    assert!(finished.recv_timeout(Duration::from_millis(400)).is_err());
    assert_eq!(identity(&db), before, "removed under its writer");
    drop(hold);
    finished
        .recv_timeout(Duration::from_secs(20))
        .expect("the rebuild never finished");
    rebuild.join().expect("join").expect("rebuild");
    #[cfg(unix)]
    drop(keep);
}

#[test]
fn the_fts_probe_is_waited_for() {
    let (dir, db) = built();
    let probe = crate::FtsProbe::open(dir.path()).expect("probe");
    waits_for("fts probe", dir.path(), &db, probe, drop);
}

/// Claims nothing, so the queue only reads the index.
struct NoExtractor;

impl serat_core::AssetExtractor for NoExtractor {
    fn claims(&self, _: &str) -> Option<serat_core::ExtractorVersion> {
        None
    }

    fn extract(&self, _: &VaultPath, _: serat_core::ContentHash) -> serat_core::ExtractionOutcome {
        serat_core::ExtractionOutcome::Unavailable
    }

    fn is_current(&self, _: &str, _: serat_core::ContentHash) -> bool {
        true
    }
}

#[test]
fn the_extraction_queues_read_is_waited_for() {
    let (dir, db) = built();
    let handle = crate::IndexHandle::open(dir.path()).expect("open");
    let (reached, release) = pause_next(&db);
    let queue = crate::ExtractionQueue::start(
        dir.path(),
        handle.writer(),
        Arc::new(NoExtractor),
        crate::QueueOptions::default(),
    )
    .expect("queue");
    reached
        .recv_timeout(Duration::from_secs(10))
        .expect("no lease was taken");
    drop(handle);
    waits_for("extraction queue", dir.path(), &db, queue, |queue| {
        drop(release);
        queue.shutdown();
    });
}

/// The wait is given up before anything is stopped, so the old handle serves on. This
/// takes the whole [`super::LIMIT`].
#[test]
fn a_rebuild_that_gives_up_hands_the_old_handle_back() {
    let (dir, db) = built();
    let handle = crate::IndexHandle::open(dir.path()).expect("open");
    let held = Lease::take(&db).expect("lease");
    let failed = handle
        .rebuild_in_place(&|| {}, &Empty, &NoParser, dir.path(), &crate::UNASKED)
        .expect_err("a reader was there");
    assert!(
        matches!(failed.error, IndexError::InUse { .. }),
        "{:?}",
        failed.error
    );
    let mut handle = *failed.kept.expect("the old handle");
    serat_core::IndexWriter::flush(&handle.writer()).expect("the writer still runs");
    drop(held);
    handle.distrust();
    handle.close().expect("close");
    let next = crate::IndexHandle::open(dir.path()).expect("reopen");
    assert!(next.opened_after_unclean_shutdown(), "marked clean");
    let (next, _) = next
        .rebuild_in_place(&|| {}, &Empty, &NoParser, dir.path(), &crate::UNASKED)
        .expect("rebuild");
    next.close().expect("close");
    let last = crate::IndexHandle::open(dir.path()).expect("reopen");
    assert!(!last.opened_after_unclean_shutdown());
}

/// The folder is asked about once the readers are gone, and at a no the same writer
/// serves on over the same file (#455).
#[test]
fn a_rebuild_over_another_folder_removes_nothing() {
    let (dir, db) = built();
    let handle = crate::IndexHandle::open(dir.path()).expect("open");
    let writer = handle.writer_status();
    #[cfg(unix)]
    let before = identity(&db);
    let held = Lease::take(&db).expect("lease");
    let gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let letting_go = Arc::clone(&gone);
    let reader = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        letting_go.store(true, std::sync::atomic::Ordering::SeqCst);
        drop(held);
    });
    let refuse = || {
        assert!(
            gone.load(std::sync::atomic::Ordering::SeqCst),
            "asked early"
        );
        Err(IndexError::Vault {
            message: "not this folder".to_owned(),
        })
    };
    let asks = crate::OpenAsks {
        confirm: &refuse,
        closing: &|| false,
    };
    let failed = handle
        .rebuild_in_place(&|| {}, &Empty, &NoParser, dir.path(), &asks)
        .expect_err("refused");
    reader.join().expect("join");
    assert!(
        matches!(failed.error, IndexError::Vault { .. }),
        "{:?}",
        failed.error
    );
    let kept = *failed.kept.expect("the old handle");
    assert!(
        Arc::ptr_eq(&kept.writer_status(), &writer),
        "the writer was stopped"
    );
    serat_core::IndexWriter::flush(&kept.writer()).expect("the writer runs");
    #[cfg(unix)]
    assert_eq!(identity(&db), before);
    // Readers are let in again.
    drop(Lease::take(&db).expect("lease"));
    kept.close().expect("close");
}

/// Says of every file it is asked for whether the index could be removed just then.
struct Probing {
    db: PathBuf,
    free: Mutex<Vec<bool>>,
}

impl NoteSource for Probing {
    fn entries(&self) -> Result<Vec<SourceEntry>, VaultError> {
        Ok(Vec::new())
    }

    fn load(&self, path: &VaultPath) -> Result<LoadedNote, VaultError> {
        let free = Removal::take(&self.db, Duration::ZERO).is_ok();
        self.free.lock().expect("lock").push(free);
        Empty.load(path)
    }
}

#[test]
fn a_round_holds_no_connection_while_it_reads_files() {
    let (dir, db) = built();
    let handle = crate::IndexHandle::open(dir.path()).expect("open");
    let source = Probing {
        db,
        free: Mutex::new(Vec::new()),
    };
    let paths = ["a.md", "b.md"].map(|p| VaultPath::new(p).expect("path"));
    crate::external::Reconciler::new(&handle)
        .index_paths(&source, &NoParser, &|_, _| false, &paths)
        .expect("round");
    assert_eq!(*source.free.lock().expect("lock"), [true, true]);
    handle.close().expect("close");
}

#[test]
fn a_file_that_stays_held_leaves_the_old_index_in_service() {
    let (dir, db) = built();
    let mut handle = crate::IndexHandle::open(dir.path()).expect("open");
    // As a damaged index kept once before: that must not be forgotten.
    handle.distrust();
    let before = identity(&db);
    #[cfg(unix)]
    let keep = std::fs::File::open(&db).expect("open");
    let held = crate::rebuild::hold_against_removal(&db);

    let started = Instant::now();
    let failed = handle
        .rebuild_in_place(&|| {}, &Empty, &NoParser, dir.path(), &crate::UNASKED)
        .expect_err("held");
    assert!(started.elapsed() >= Duration::from_secs(2), "not retried");
    assert!(
        matches!(failed.error, IndexError::InUse { .. }),
        "{:?}",
        failed.error
    );
    let handle = failed.kept.expect("the old index");
    assert_eq!(identity(&db), before, "not the old file");
    assert!(!handle.opened_after_unclean_shutdown());
    serat_core::IndexWriter::flush(&handle.writer()).expect("a writer runs");
    drop(Lease::take(&db).expect("readers are let in"));
    handle.close().expect("close");
    let next = crate::IndexHandle::open(dir.path()).expect("reopen");
    assert!(next.opened_after_unclean_shutdown(), "marked clean");
    drop(held);
    #[cfg(unix)]
    drop(keep);
    next.close().expect("close");
}

#[test]
fn a_file_let_go_in_time_is_removed() {
    let (dir, db) = built();
    let handle = crate::IndexHandle::open(dir.path()).expect("open");
    let held = crate::rebuild::hold_against_removal(&db);
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        drop(held);
    });
    let (handle, _) = handle
        .rebuild_in_place(&|| {}, &Empty, &NoParser, dir.path(), &crate::UNASKED)
        .expect("rebuild");
    release.join().expect("join");
    handle.close().expect("close");
}

/// With no `-wal` left the side files go first, so `index.db` is still there.
#[test]
fn a_wal_that_stays_held_leaves_the_old_index_in_service() {
    let (dir, db) = built();
    let handle = crate::IndexHandle::open(dir.path()).expect("open");
    let held = crate::rebuild::hold_against_removal(&db.with_file_name("index.db-wal"));
    let failed = handle
        .rebuild_in_place(&|| {}, &Empty, &NoParser, dir.path(), &crate::UNASKED)
        .expect_err("held");
    assert!(db.exists());
    failed.kept.expect("the old index").close().expect("close");
    drop(held);
}

/// What is left when one file of the three cannot be removed, with an empty `-wal` and
/// with one that holds commits. Plain files: only the order is in question.
#[test]
fn index_db_goes_last_unless_the_wal_holds_commits() {
    // (the `-wal`'s bytes, the file held, the files left, whether index.db is one)
    for (wal, held, left) in [
        ("", "", &[""][..]),
        ("", "-wal", &["", "-wal"]),
        ("", "-shm", &["", "-wal", "-shm"]),
        ("frames", "", &["", "-wal", "-shm"]),
        ("frames", "-wal", &["-wal", "-shm"]),
        ("frames", "-shm", &["-shm"]),
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = |suffix: &str| dir.path().join(format!("index.db{suffix}"));
        std::fs::write(file(""), "db").expect("write");
        std::fs::write(file("-wal"), wal).expect("write");
        std::fs::write(file("-shm"), "shm").expect("write");
        let _held = crate::rebuild::hold_against_removal(&file(held));
        let failed = crate::rebuild::remove_index(&file("")).expect_err("held");
        let there: Vec<&str> = ["", "-wal", "-shm"]
            .into_iter()
            .filter(|suffix| file(suffix).exists())
            .collect();
        assert_eq!(there, left, "wal {wal:?}, {held:?} held");
        assert_eq!(failed.db_left, left.contains(&""), "wal {wal:?}, {held:?}");
    }
}

/// The real thing: a handle that shares reading and writing but not deletion.
#[cfg(windows)]
#[test]
fn a_file_opened_without_delete_sharing_leaves_the_old_index_in_service() {
    use std::os::windows::fs::OpenOptionsExt as _;
    const SHARE_READ_WRITE: u32 = 1 | 2;

    let (dir, db) = built();
    let handle = crate::IndexHandle::open(dir.path()).expect("open");
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ_WRITE)
        .open(&db)
        .expect("open");
    let failed = handle
        .rebuild_in_place(&|| {}, &Empty, &NoParser, dir.path(), &crate::UNASKED)
        .expect_err("held");
    assert!(
        matches!(failed.error, IndexError::InUse { .. }),
        "{:?}",
        failed.error
    );
    let handle = failed.kept.expect("the old index");
    drop(held);
    let (handle, _) = handle
        .rebuild_in_place(&|| {}, &Empty, &NoParser, dir.path(), &crate::UNASKED)
        .expect("rebuild");
    handle.close().expect("close");
}

/// A reader and a remover may spell one file differently: `canonicalize` gives Windows'
/// verbatim form and the vault's root does not have it. Nothing is read or written here,
/// so the two forms are tried on every platform.
#[test]
fn a_reader_is_seen_under_either_spelling_of_the_file() {
    for (verbatim, plain) in [
        (
            r"\\?\C:\spelled\.serat\index.db",
            r"C:\spelled\.serat\index.db",
        ),
        (
            r"\\?\UNC\host\share\.serat\index.db",
            r"\\host\share\.serat\index.db",
        ),
    ] {
        for (read, removed) in [(verbatim, plain), (plain, verbatim)] {
            let held = Lease::take(Path::new(read)).expect("lease");
            let error = Removal::take(Path::new(removed), Duration::ZERO).expect_err(read);
            assert!(error.to_string().contains("1 open"), "{error}");
            drop(held);
            let removal = Removal::take(Path::new(removed), Duration::ZERO).expect("free");
            assert!(Lease::take(Path::new(read)).is_err(), "{read}");
            drop(removal);
        }
    }
}

/// The same, with the spelling Windows really gives.
#[cfg(windows)]
#[test]
fn a_reader_of_the_canonical_path_is_seen() {
    let (dir, db) = built();
    let canonical = std::fs::canonicalize(&db).expect("canonical");
    assert!(canonical.to_string_lossy().starts_with(r"\\?\"));
    let plain = serat_core::verbatim::strip_verbatim(&canonical);
    let held = crate::read::Reader::open(&canonical).expect("reader");
    assert!(Removal::take(&plain, Duration::ZERO).is_err());
    drop(held);
    drop(Removal::take(&plain, Duration::ZERO).expect("free"));
    drop(dir);
}
