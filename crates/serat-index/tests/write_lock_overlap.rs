//! A batch must wait for a briefly held write lock, not fail (task #420; FR-VLT-04,
//! NFR-REL-01, FR-NAV-02; ADR-0002, ADR-0015, ADR-0019).

mod support;

use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

use serat_core::{
    AssetExtractor, ContentHash, ExtractionOutcome, ExtractorVersion, IndexOp, IndexWriter,
    NoteKind, NoteMeta, VaultPath,
};
use serat_index::external::Reconciler;
use serat_index::extraction::MAX_ATTEMPTS;
use serat_index::{ExtractionQueue, IndexHandle, QueueOptions, rebuild, schema};
use support::{DiskVault, LineParser};

/// How long the other connection keeps the write lock: far inside the 5 s busy timeout.
const HELD: Duration = Duration::from_millis(300);

/// `apply::remove` reads (`declared_name`) before it writes, and SQLite does not call
/// the busy handler for a read transaction that asks for the write lock: the writer's
/// transaction has to take the lock at its start.
#[test]
fn a_deletion_batch_waits_for_a_briefly_held_write_lock() {
    let dir = tempfile::tempdir().expect("temp");
    let (root, index) = (dir.path().join("vault"), dir.path().join("index"));
    fs::create_dir_all(&root).expect("mkdir");
    fs::write(root.join("a.md"), "# A\n").expect("write");
    let parser = LineParser::default();
    let vault = DiskVault::new(&root);
    rebuild(&vault, &parser, &root, &index).expect("rebuild");
    let handle = IndexHandle::open(&index).expect("open");
    let reconciler = Reconciler::new(&handle);
    fs::remove_file(root.join("a.md")).expect("remove");

    let other = schema::open(&serat_index::index_path(&index)).expect("second connection");
    let (locked_tx, locked_rx) = mpsc::channel();
    let holder = std::thread::spawn(move || {
        other.execute_batch("BEGIN IMMEDIATE").expect("lock");
        locked_tx.send(()).expect("send");
        std::thread::sleep(HELD);
        other.execute_batch("ROLLBACK").expect("unlock");
    });
    locked_rx.recv().expect("locked");

    let started = Instant::now();
    let path = VaultPath::new("a.md").expect("path");
    let result = reconciler.index_paths(&vault, &parser, &|_, _| false, &[path]);
    let took = started.elapsed();
    holder.join().expect("holder");
    let outcome = result.unwrap_or_else(|e| {
        panic!("failed after {took:?} with the lock held {HELD:?} and a 5 s busy timeout: {e}")
    });
    assert_eq!(outcome.removed, 1);
}

/// A second connection that holds the write lock until told to let go.
fn hold_the_write_lock(index: &std::path::Path) -> (mpsc::Sender<()>, std::thread::JoinHandle<()>) {
    let other = schema::open(&serat_index::index_path(index)).expect("second connection");
    let (locked_tx, locked_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        other.execute_batch("BEGIN IMMEDIATE").expect("lock");
        locked_tx.send(()).expect("send");
        let _ = release_rx.recv();
        other.execute_batch("ROLLBACK").expect("unlock");
    });
    locked_rx.recv().expect("locked");
    (release_tx, holder)
}

/// Longer than the writer's busy timeout, so that its first try has failed.
const PAST_THE_BUSY_TIMEOUT: Duration = Duration::from_millis(5600);

fn notes(index: &std::path::Path) -> i64 {
    schema::open(&serat_index::index_path(index))
        .expect("reader")
        .query_row("SELECT count(*) FROM notes", [], |row| row.get(0))
        .expect("count")
}

/// An index of one note, open, with the lock then held by another and the note's
/// removal submitted, nobody waiting for it.
struct Submitted {
    _dir: tempfile::TempDir,
    index: std::path::PathBuf,
    handle: IndexHandle,
    release: mpsc::Sender<()>,
    holder: std::thread::JoinHandle<()>,
}

fn removal_submitted_under_a_lock() -> Submitted {
    removal_submitted_after(|_| {})
}

/// The same, with `before` run on the handle while the lock is still free.
fn removal_submitted_after(before: impl FnOnce(&IndexHandle)) -> Submitted {
    let dir = tempfile::tempdir().expect("temp");
    let (root, index) = (dir.path().join("vault"), dir.path().join("index"));
    fs::create_dir_all(&root).expect("mkdir");
    fs::write(root.join("a.md"), "# A\n").expect("write");
    rebuild(
        &DiskVault::new(&root),
        &LineParser::default(),
        &root,
        &index,
    )
    .expect("rebuild");
    let handle = IndexHandle::open(&index).expect("open");
    before(&handle);
    let (release, holder) = hold_the_write_lock(&index);
    let path = VaultPath::new("a.md").expect("path");
    handle
        .writer()
        .submit_blocking(IndexOp::Remove { path })
        .expect("submit");
    Submitted {
        _dir: dir,
        index,
        handle,
        release,
        holder,
    }
}

/// A batch that failed with nobody waiting is tried again without another command.
#[test]
fn a_failed_batch_is_committed_once_the_lock_is_free_with_nothing_else_happening() {
    let submitted = removal_submitted_under_a_lock();
    std::thread::sleep(PAST_THE_BUSY_TIMEOUT);
    assert_eq!(
        notes(&submitted.index),
        1,
        "the lock did not hold the batch"
    );
    submitted.release.send(()).expect("release");
    submitted.holder.join().expect("holder");

    // The next try starts after at most the longest wait between two.
    let deadline = Instant::now() + Duration::from_secs(20);
    while notes(&submitted.index) != 0 {
        assert!(Instant::now() < deadline, "the batch was not tried again");
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(submitted.handle);
}

/// Closing does not wait out the busy timeout for a batch that is held up.
#[test]
fn closing_with_a_batch_held_up_does_not_wait_out_the_busy_timeout() {
    let submitted = removal_submitted_under_a_lock();
    std::thread::sleep(PAST_THE_BUSY_TIMEOUT);
    let started = Instant::now();
    // It reports the batch it could not write.
    assert!(submitted.handle.close().is_err());
    let took = started.elapsed();
    submitted.release.send(()).expect("release");
    submitted.holder.join().expect("holder");
    assert!(took < Duration::from_secs(3), "closing took {took:?}");
}

/// What checkpoint.rs says of a save during its `RESTART`, which holds the write lock
/// while it waits for a reader: the save waits for it (#420).
#[test]
fn a_save_during_a_restart_checkpoint_waits_for_it() {
    let dir = tempfile::tempdir().expect("temp");
    let (root, index) = (dir.path().join("vault"), dir.path().join("index"));
    fs::create_dir_all(&root).expect("mkdir");
    for name in ["a.md", "b.md"] {
        fs::write(root.join(name), "# A\n").expect("write");
    }
    rebuild(
        &DiskVault::new(&root),
        &LineParser::default(),
        &root,
        &index,
    )
    .expect("rebuild");
    let handle = IndexHandle::open(&index).expect("open");
    let writer = handle.writer();
    let remove = |name| IndexOp::Remove {
        path: VaultPath::new(name).expect("path"),
    };

    // A reader on the snapshot before the next commit keeps the RESTART waiting.
    let reader = schema::open(&serat_index::index_path(&index)).expect("reader");
    reader
        .execute_batch("BEGIN; SELECT count(*) FROM notes")
        .expect("pin");
    writer.submit_blocking(remove("a.md")).expect("submit");
    writer.flush().expect("flush");

    let other = schema::open(&serat_index::index_path(&index)).expect("checkpointer");
    let restart = std::thread::spawn(move || {
        other.busy_timeout(Duration::from_secs(3)).expect("timeout");
        other
            .query_row("PRAGMA wal_checkpoint(RESTART)", [], |row| {
                row.get::<_, i64>(0)
            })
            .expect("checkpoint")
    });
    std::thread::sleep(Duration::from_millis(200));
    let started = Instant::now();
    writer.submit_blocking(remove("b.md")).expect("submit");
    writer.flush().expect("a save during a RESTART");
    let waited = started.elapsed();
    assert_eq!(
        restart.join().expect("restart"),
        1,
        "the reader did not stop it"
    );
    assert!(
        waited > Duration::from_millis(400),
        "the save did not overlap the RESTART: {waited:?}"
    );
}

/// A save queued behind a batch that is waiting for the lock, and then a close: the
/// close waits for the batch in progress, not for the queued save's too.
#[test]
fn closing_with_a_save_queued_behind_a_waiting_batch_waits_for_one_timeout() {
    let submitted = removal_submitted_under_a_lock();
    // Into the first batch's 5 s wait.
    std::thread::sleep(Duration::from_secs(1));
    let path = VaultPath::new("b.md").expect("path");
    submitted
        .handle
        .writer()
        .submit_blocking(IndexOp::Remove { path })
        .expect("submit");
    let started = Instant::now();
    assert!(submitted.handle.close().is_err());
    let took = started.elapsed();
    submitted.release.send(()).expect("release");
    submitted.holder.join().expect("holder");
    // About 4.5 s: the rest of the first wait and two brief ones. A second full wait
    // would make it 9 s.
    assert!(took < Duration::from_secs(7), "closing took {took:?}");
}

/// A watcher round whose first removal is already waiting for the lock, its next one and
/// its flush behind it, and then a close: the flush gets no second full wait.
#[test]
fn closing_behind_a_rounds_flush_waits_for_one_timeout() {
    let submitted = removal_submitted_under_a_lock();
    // Into the first batch's 5 s wait.
    std::thread::sleep(Duration::from_secs(1));
    let writer = submitted.handle.writer();
    let path = VaultPath::new("b.md").expect("path");
    writer
        .submit_blocking(IndexOp::Remove { path })
        .expect("submit");
    let flush = std::thread::spawn(move || writer.flush());
    // So that the flush is queued before the close.
    std::thread::sleep(Duration::from_millis(200));
    let started = Instant::now();
    assert!(submitted.handle.close().is_err());
    let took = started.elapsed();
    assert!(flush.join().expect("flush").is_err());
    submitted.release.send(()).expect("release");
    submitted.holder.join().expect("holder");
    // About 4.3 s; a second full wait would make it 9 s.
    assert!(took < Duration::from_secs(7), "closing took {took:?}");
}

/// A batch that is waiting for the lock, a command with its own transaction queued
/// behind it, then a close: neither the command nor the close gets a second full wait
/// for that batch (#430).
fn closes_after_one_timeout(submitted: Submitted, queue_command: impl FnOnce(&IndexHandle)) {
    queue_command(&submitted.handle);
    // So that the command is queued before the close. There is nothing to wait on for
    // that: a command arriving after the close is refused at once, and the test then
    // passes without testing anything. 200 ms is ample for a thread to send it, and the
    // batch ahead of it is still waiting for seconds yet.
    std::thread::sleep(Duration::from_millis(200));
    let started = Instant::now();
    assert!(submitted.handle.close().is_err());
    let took = started.elapsed();
    submitted.release.send(()).expect("release");
    submitted.holder.join().expect("holder");
    // About 4.3 s; a second full wait would make it 9 s.
    assert!(took < Duration::from_secs(7), "closing took {took:?}");
}

#[test]
fn closing_behind_a_link_resolve_waits_for_one_timeout() {
    let submitted = removal_submitted_under_a_lock();
    // Into the batch's 5 s wait.
    std::thread::sleep(Duration::from_secs(1));
    let writer = submitted.handle.writer();
    let command = std::thread::spawn(move || writer.resolve_links().map(drop));
    closes_after_one_timeout(submitted, |_| {});
    assert!(command.join().expect("command").is_err());
}

#[test]
fn closing_behind_a_bulk_load_start_waits_for_one_timeout() {
    let submitted = removal_submitted_under_a_lock();
    std::thread::sleep(Duration::from_secs(1));
    let writer = submitted.handle.writer();
    let command = std::thread::spawn(move || writer.begin_bulk_load().map(drop));
    closes_after_one_timeout(submitted, |_| {});
    assert!(command.join().expect("command").is_err());
}

#[test]
fn closing_behind_a_bulk_load_end_waits_for_one_timeout() {
    let mut triggers = Vec::new();
    let submitted = removal_submitted_after(|handle| {
        triggers = handle.writer().begin_bulk_load().expect("begin");
    });
    std::thread::sleep(Duration::from_secs(1));
    let writer = submitted.handle.writer();
    let command = std::thread::spawn(move || writer.end_bulk_load(triggers));
    closes_after_one_timeout(submitted, |_| {});
    assert!(command.join().expect("command").is_err());
}

/// An extractor that answers once told to, so that its first write can be timed.
#[derive(Default)]
struct HeldExtractor {
    /// Whether it has been asked, and whether it may answer.
    state: Mutex<(bool, bool)>,
    changed: Condvar,
    calls: AtomicUsize,
}

impl HeldExtractor {
    fn wait_until_asked(&self) {
        let state = self.state.lock().expect("state");
        let (state, timeout) = self
            .changed
            .wait_timeout_while(state, Duration::from_secs(20), |state| !state.0)
            .expect("state");
        drop(state);
        assert!(!timeout.timed_out(), "the extractor was not asked");
    }

    fn answer(&self) {
        self.state.lock().expect("state").1 = true;
        self.changed.notify_all();
    }
}

impl AssetExtractor for HeldExtractor {
    fn claims(&self, _: &str) -> Option<ExtractorVersion> {
        Some(ExtractorVersion {
            name: "held",
            version: 1,
        })
    }

    fn extract(&self, _: &VaultPath, _: ContentHash) -> ExtractionOutcome {
        let mut state = self.state.lock().expect("state");
        state.0 = true;
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.changed.notify_all();
        drop(self.changed.wait_while(state, |state| !state.1));
        ExtractionOutcome::Unavailable
    }

    fn is_current(&self, _: &str, _: ContentHash) -> bool {
        true
    }

    fn shutdown(&self) {
        self.answer();
    }
}

/// A batch held up, and behind it the queue's one asset, claimed and not yet answered.
fn removal_submitted_with_an_extraction_in_flight(
    extractor: &Arc<HeldExtractor>,
    retry_after: Duration,
) -> (Submitted, ExtractionQueue) {
    let mut queue = None;
    let submitted = removal_submitted_after(|handle| {
        handle
            .writer()
            .submit(IndexOp::UpsertAsset {
                meta: NoteMeta {
                    path: VaultPath::new("x.pdf").expect("path"),
                    hash: ContentHash::from_bytes([1; 32]),
                    kind: NoteKind::Asset,
                    size: 1,
                    mtime_ms: 0,
                },
            })
            .expect("asset");
        handle.writer().flush().expect("flush");
        queue = Some(
            ExtractionQueue::start(
                handle.index_dir(),
                handle.writer(),
                extractor.clone(),
                QueueOptions {
                    retry_after,
                    ..QueueOptions::default()
                },
            )
            .expect("queue"),
        );
        extractor.wait_until_asked();
    });
    (submitted, queue.expect("queue"))
}

#[test]
fn closing_behind_an_extraction_write_waits_for_one_timeout() {
    let extractor = Arc::new(HeldExtractor::default());
    let (submitted, queue) =
        removal_submitted_with_an_extraction_in_flight(&extractor, Duration::from_secs(2));
    std::thread::sleep(Duration::from_secs(1));
    closes_after_one_timeout(submitted, |_| extractor.answer());
    drop(queue);
}

fn extract_state(index: &std::path::Path) -> String {
    schema::open(&serat_index::index_path(index))
        .expect("reader")
        .query_row("SELECT extract_state FROM assets", [], |row| row.get(0))
        .expect("state")
}

/// More tries than an asset is given, each of them behind the batch.
fn wait_past_the_attempts(extractor: &HeldExtractor) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while extractor.calls.load(Ordering::SeqCst) < 2 * MAX_ATTEMPTS as usize {
        let calls = extractor.calls.load(Ordering::SeqCst);
        assert!(Instant::now() < deadline, "given up after {calls} tries");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A batch the writer cannot commit is no attempt on a file waiting behind it (#430).
#[test]
fn a_lock_that_outlasts_the_attempts_leaves_the_asset_to_be_extracted() {
    let extractor = Arc::new(HeldExtractor::default());
    let (submitted, queue) =
        removal_submitted_with_an_extraction_in_flight(&extractor, Duration::from_millis(5));
    extractor.answer();
    wait_past_the_attempts(&extractor);
    assert_eq!(extract_state(&submitted.index), "pending");
    submitted.release.send(()).expect("release");
    submitted.holder.join().expect("holder");

    let deadline = Instant::now() + Duration::from_secs(20);
    while extract_state(&submitted.index) == "pending" {
        assert!(
            Instant::now() < deadline,
            "the asset was not tried after the lock"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(queue);
    drop(submitted.handle);
}

#[test]
fn closing_while_the_queue_is_paused_does_not_wait_out_the_busy_timeout() {
    let extractor = Arc::new(HeldExtractor::default());
    let (submitted, queue) =
        removal_submitted_with_an_extraction_in_flight(&extractor, Duration::from_secs(2));
    extractor.answer();
    // Past the batch's first wait, so the queue has been turned away and is pausing.
    std::thread::sleep(PAST_THE_BUSY_TIMEOUT);
    let started = Instant::now();
    queue.shutdown();
    assert!(submitted.handle.close().is_err());
    let took = started.elapsed();
    submitted.release.send(()).expect("release");
    submitted.holder.join().expect("holder");
    assert!(took < Duration::from_secs(3), "closing took {took:?}");
}
