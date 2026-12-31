//! The extraction queue against a stub extractor (task #260; ADR-0024 decision 4).
//! FR-BIN-07, FR-BIN-09, FR-BIN-10, NFR-REL-03. The real child is driven through the
//! queue in `bench/budget/tests/extraction_queue.rs`, which may link serat-extract.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serat_core::{
    AssetExtractor, ContentHash, ExtractedBlock, ExtractionOutcome, ExtractorVersion, IndexOp,
    IndexWriter, NoteKind, NoteMeta, VaultPath,
};
use serat_index::extraction::{GROUP_BLOCKS, MAX_ATTEMPTS, MAX_IN_FLIGHT};
use serat_index::{ExtractionQueue, IndexHandle, OffReason, QueueOptions};

const PDF: &str = "application/pdf";

/// What the stub answers for a path, by its file stem.
#[derive(Clone, Copy)]
enum Answer {
    Blocks(usize),
    Failed,
    Deferred,
    Off,
    Panic,
}

#[derive(Default)]
struct Stub {
    version: u32,
    answers: Mutex<HashMap<String, Answer>>,
    calls: Mutex<Vec<(String, ContentHash)>>,
    /// While true, `extract` returns only an `Off`.
    held: Mutex<bool>,
    released: Condvar,
    running: AtomicUsize,
    peak: AtomicUsize,
    stale: AtomicBool,
    down: AtomicBool,
    /// `shutdown` lets a held `extract` finish with its answer instead of deferring.
    finishes_at_shutdown: AtomicBool,
}

impl Stub {
    fn new(version: u32) -> Arc<Self> {
        Arc::new(Self {
            version,
            ..Self::default()
        })
    }

    fn answer(&self, path: &str, answer: Answer) {
        self.answers
            .lock()
            .expect("answers")
            .insert(path.to_owned(), answer);
    }

    fn hold(&self, held: bool) {
        *self.held.lock().expect("held") = held;
        self.released.notify_all();
    }

    fn calls(&self, path: &str) -> usize {
        self.calls
            .lock()
            .expect("calls")
            .iter()
            .filter(|(p, _)| p == path)
            .count()
    }
}

fn version(version: u32) -> ExtractorVersion {
    ExtractorVersion {
        name: "pdf",
        version,
    }
}

impl AssetExtractor for Stub {
    fn claims(&self, mime: &str) -> Option<ExtractorVersion> {
        (mime == PDF).then(|| version(self.version))
    }

    fn extract(&self, path: &VaultPath, hash: ContentHash) -> ExtractionOutcome {
        let name = path.as_str().to_owned();
        self.calls.lock().expect("calls").push((name.clone(), hash));
        let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        let off = matches!(
            self.answers.lock().expect("answers").get(&name),
            Some(Answer::Off)
        );
        if !off {
            let held = self.held.lock().expect("held");
            drop(self.released.wait_while(held, |held| *held));
        }
        self.running.fetch_sub(1, Ordering::SeqCst);
        if self.down.load(Ordering::SeqCst) {
            return ExtractionOutcome::Deferred { error: "io".into() };
        }
        let answer = self.answers.lock().expect("answers").get(&name).copied();
        // As the real one: a type nothing claims is only answered from the cache.
        if answer.is_none() && !name.ends_with(".pdf") {
            return ExtractionOutcome::Unavailable;
        }
        let answer = answer.unwrap_or(Answer::Blocks(1));
        match answer {
            Answer::Blocks(count) => {
                let tag = hash.to_hex()[..2].to_owned();
                let version_no = self.version;
                ExtractionOutcome::Extracted {
                    extractor: version(self.version),
                    extracted_at: 7,
                    page_count: Some(3),
                    needs_ocr: false,
                    truncated: false,
                    blocks: Box::new((0..count).map(move |n| {
                        Ok(ExtractedBlock {
                            kind: "para",
                            heading_level: None,
                            text: format!("needle{tag} v{version_no} block{n}"),
                            locator: format!("p:{}", n + 1),
                            heading_path: Vec::new(),
                        })
                    })),
                }
            }
            Answer::Failed => ExtractionOutcome::Failed {
                extractor: version(self.version),
                extracted_at: 7,
                error: "malformed".into(),
            },
            Answer::Deferred => ExtractionOutcome::Deferred { error: "io".into() },
            Answer::Off => ExtractionOutcome::Off {
                detail: "no sandbox here".to_owned(),
            },
            Answer::Panic => panic!("a stub that panics"),
        }
    }

    fn is_current(&self, _: &str, _: ContentHash) -> bool {
        !self.stale.load(Ordering::SeqCst)
    }

    fn shutdown(&self) {
        if !self.finishes_at_shutdown.load(Ordering::SeqCst) {
            self.down.store(true, Ordering::SeqCst);
        }
        self.hold(false);
    }
}

/// A fixture directory on tmpfs where there is one, as serat-app's `test_temp_dir`
/// has it (`docs/05-testing/sigbus-105.md`): a WAL `-shm` mapping on a full disk can
/// kill the test binary. Exclusive locking is no alternative, because the queue reads
/// over connections of its own.
fn temp_dir() -> tempfile::TempDir {
    tempfile::tempdir_in("/dev/shm")
        .or_else(|_| tempfile::tempdir())
        .expect("temp")
}

/// The handle is declared first, so it closes before its directory goes.
struct Rig {
    handle: IndexHandle,
    _dir: tempfile::TempDir,
}

impl Rig {
    fn new() -> Self {
        let dir = temp_dir();
        let handle = IndexHandle::open(&dir.path().join(".serat")).expect("index");
        Self { _dir: dir, handle }
    }

    fn put(&self, path: &str, byte: u8) {
        self.handle
            .writer()
            .submit(IndexOp::UpsertAsset {
                meta: NoteMeta {
                    path: VaultPath::new(path).expect("path"),
                    hash: ContentHash::from_bytes([byte; 32]),
                    kind: NoteKind::Asset,
                    size: 1,
                    mtime_ms: 0,
                },
            })
            .expect("submit");
        self.handle.writer().flush().expect("flush");
    }

    fn start(&self, stub: &Arc<Stub>) -> ExtractionQueue {
        self.start_with(stub, QueueOptions::default())
    }

    fn start_with(&self, stub: &Arc<Stub>, options: QueueOptions) -> ExtractionQueue {
        ExtractionQueue::start(
            self.handle.index_dir(),
            self.handle.writer(),
            Arc::clone(stub) as Arc<dyn AssetExtractor>,
            QueueOptions {
                workers: MAX_IN_FLIGHT,
                retry_after: Duration::from_millis(5),
                ..options
            },
        )
        .expect("queue")
    }

    fn db(&self) -> Connection {
        Connection::open(serat_index::index_path(self.handle.index_dir())).expect("open")
    }

    /// `extract_state`, and the columns a test compares.
    fn row(&self, path: &str) -> (String, Option<u32>, Option<String>) {
        self.db()
            .query_row(
                "SELECT a.extract_state, a.extractor_ver, a.extract_error
                   FROM assets a JOIN notes n ON n.id = a.note_id WHERE n.path = ?1",
                [path],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("row")
    }

    fn state(&self, path: &str) -> String {
        self.row(path).0
    }

    fn hits(&self, term: &str) -> usize {
        self.db()
            .query_row(
                "SELECT count(*) FROM blocks_fts WHERE blocks_fts MATCH ?1",
                [term],
                |row| row.get::<_, i64>(0),
            )
            .expect("fts") as usize
    }
}

#[track_caller]
fn until(what: &str, done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "timed out: {what}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn twenty_pending_put_four_in_flight() {
    let rig = Rig::new();
    let stub = Stub::new(1);
    stub.hold(true);
    for n in 0..20 {
        rig.put(&format!("{n}.pdf"), n);
    }
    let queue = rig.start_with(
        &stub,
        QueueOptions {
            workers: 99,
            ..QueueOptions::default()
        },
    );
    until("four running", || stub.running.load(Ordering::SeqCst) == 4);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        (queue.in_flight(), stub.calls.lock().expect("calls").len()),
        (4, 4)
    );
    assert!(!queue.is_idle());
    // The writer is free while four extractions run.
    rig.put("later.png", 90);
    stub.hold(false);
    until("idle", || queue.is_idle());
    assert_eq!(stub.peak.load(Ordering::SeqCst), 4);
    for n in 0..20 {
        assert_eq!(rig.state(&format!("{n}.pdf")), "extracted");
    }
    // The stub claims no PNG and the real extractor would answer the same.
    assert_eq!(rig.state("later.png"), "unavailable");
}

#[test]
fn a_long_document_lands_in_groups_and_is_searchable_in_order() {
    let rig = Rig::new();
    let stub = Stub::new(1);
    let count = GROUP_BLOCKS * 2 + 1;
    stub.answer("long.pdf", Answer::Blocks(count));
    stub.answer("empty.pdf", Answer::Blocks(0));
    stub.answer("exact.pdf", Answer::Blocks(GROUP_BLOCKS));
    rig.put("long.pdf", 1);
    rig.put("empty.pdf", 2);
    rig.put("exact.pdf", 3);
    let queue = rig.start(&stub);
    until("idle", || queue.is_idle());
    let (blocks, last, locator): (i64, i64, String) = rig
        .db()
        .query_row(
            "SELECT count(*), max(b.ord), max(b.locator) FILTER (WHERE b.ord = ?1)
               FROM blocks b JOIN notes n ON n.id = b.note_id WHERE n.path = 'long.pdf'",
            [count as i64 - 1],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("blocks");
    assert_eq!(
        (blocks, last, locator),
        (count as i64, count as i64 - 1, format!("p:{count}"))
    );
    assert_eq!(rig.hits("needle01"), count);
    assert_eq!(rig.hits("needle03"), GROUP_BLOCKS);
    assert_eq!(rig.state("empty.pdf"), "extracted");
}

#[test]
fn new_bytes_are_extracted_again_and_a_late_result_is_discarded() {
    let rig = Rig::new();
    let stub = Stub::new(1);
    rig.put("a.pdf", 1);
    let queue = rig.start(&stub);
    until("first", || rig.state("a.pdf") == "extracted");

    // The writer wakes the queue: no restart.
    rig.put("a.pdf", 2);
    until("second", || rig.hits("needle02") == 1);
    assert_eq!(rig.hits("needle01"), 0);

    // Bytes that change while they are being read: only the newest result lands.
    stub.hold(true);
    rig.put("a.pdf", 3);
    until("reading", || stub.running.load(Ordering::SeqCst) == 1);
    rig.put("a.pdf", 4);
    stub.hold(false);
    until("newest", || rig.hits("needle04") == 1 && queue.is_idle());
    assert_eq!(rig.hits("needle03"), 0);
}

#[test]
fn a_new_version_and_a_stale_failure_are_asked_again_at_the_next_start() {
    let rig = Rig::new();
    let stub = Stub::new(1);
    stub.answer("bad.pdf", Answer::Failed);
    rig.put("good.pdf", 1);
    rig.put("bad.pdf", 2);
    let queue = rig.start(&stub);
    until("idle", || queue.is_idle());
    assert_eq!(
        rig.row("bad.pdf"),
        ("failed".into(), Some(1), Some("malformed".into()))
    );
    queue.shutdown();

    // Same version and a current cache: nothing is asked.
    let same = Stub::new(1);
    let queue = rig.start(&same);
    until("idle", || queue.is_idle());
    assert!(same.calls.lock().expect("calls").is_empty());
    queue.shutdown();

    // The cache no longer answers for the failure; the complete row is left alone.
    let lost = Stub::new(1);
    lost.stale.store(true, Ordering::SeqCst);
    let queue = rig.start(&lost);
    until("retried", || lost.calls("bad.pdf") == 1 && queue.is_idle());
    assert_eq!(lost.calls("good.pdf"), 0);
    assert_eq!(rig.state("bad.pdf"), "extracted");
    queue.shutdown();

    let newer = Stub::new(2);
    let queue = rig.start(&newer);
    until("upgraded", || {
        rig.row("good.pdf").1 == Some(2) && queue.is_idle()
    });
    assert_eq!((newer.calls("good.pdf"), newer.calls("bad.pdf")), (1, 1));
    assert_eq!(rig.hits("v1"), 0);
    assert_eq!(rig.hits("v2"), 2);
}

#[test]
fn a_deferred_asset_stays_pending_backs_off_and_is_given_up_for_the_session() {
    let rig = Rig::new();
    let stub = Stub::new(1);
    stub.answer("a.pdf", Answer::Deferred);
    rig.put("a.pdf", 1);
    rig.put("b.pdf", 2);
    let started = Instant::now();
    let queue = rig.start(&stub);
    until("given up", || queue.is_idle());
    // 5 ms, then 20 ms, then 80 ms.
    assert!(started.elapsed() >= Duration::from_millis(105));
    assert_eq!(stub.calls("a.pdf"), MAX_ATTEMPTS as usize);
    assert_eq!(rig.state("a.pdf"), "pending");
    assert_eq!(rig.state("b.pdf"), "extracted");
    queue.shutdown();

    let queue = rig.start(&Stub::new(1));
    until("next open", || rig.state("a.pdf") == "extracted");
    drop(queue);
}

#[test]
fn off_sets_aside_the_row_and_the_queue_serves_the_rest() {
    let rig = Rig::new();
    let stub = Stub::new(1);
    stub.answer("0.pdf", Answer::Off);
    stub.answer("1.pdf", Answer::Off);
    rig.put("0.pdf", 0);
    rig.put("1.pdf", 1);
    // Stands for a row the cache answers.
    rig.put("cached.pdf", 2);
    let told = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&told);
    let queue = rig.start_with(
        &stub,
        QueueOptions {
            on_off: Some(Box::new(move |reason, detail| {
                assert_eq!(detail, "no sandbox here");
                assert_eq!(reason, OffReason::ConfinementUnavailable);
                count.fetch_add(1, Ordering::SeqCst);
            })),
            ..QueueOptions::default()
        },
    );
    until("idle", || queue.is_idle());
    assert_eq!(queue.off(), Some(OffReason::ConfinementUnavailable));
    assert_eq!(told.load(Ordering::SeqCst), 1);
    assert_eq!(rig.state("cached.pdf"), "extracted");
    assert_eq!((stub.calls("0.pdf"), stub.calls("1.pdf")), (1, 1));
    assert_eq!(rig.state("0.pdf"), "pending");

    // A row that arrives later is still asked about, and the set-aside ones are not.
    rig.put("after.pdf", 3);
    until("later", || rig.state("after.pdf") == "extracted");
    assert_eq!((stub.calls("0.pdf"), stub.calls("1.pdf")), (1, 1));
}

#[test]
fn an_off_queue_is_not_idle_until_every_row_has_been_offered_to_the_cache() {
    let rig = Rig::new();
    let stub = Stub::new(1);
    stub.answer("0.pdf", Answer::Off);
    stub.hold(true);
    rig.put("0.pdf", 0);
    rig.put("1.pdf", 1);
    rig.put("2.pdf", 2);
    let queue = ExtractionQueue::start(
        rig.handle.index_dir(),
        rig.handle.writer(),
        Arc::clone(&stub) as Arc<dyn AssetExtractor>,
        QueueOptions {
            workers: 1,
            ..QueueOptions::default()
        },
    )
    .expect("queue");
    until("off, and on the next row", || {
        queue.off().is_some() && stub.calls("1.pdf") == 1
    });
    assert!(!queue.is_idle());
    assert_eq!(stub.calls("2.pdf"), 0);
    stub.hold(false);
    until("idle", || queue.is_idle());
    assert_eq!(rig.state("1.pdf"), "extracted");
    assert_eq!(rig.state("2.pdf"), "extracted");
}

#[test]
fn the_idle_gate_gives_every_assets_hash_and_holds_off_claims() {
    let rig = Rig::new();
    let stub = Stub::new(1);
    rig.put("a.pdf", 1);
    rig.put("b.pdf", 2);
    // Not claimable by the stub, still an asset whose cache entry must be kept.
    rig.put("c.png", 3);
    let queue = rig.start(&stub);
    let gate = queue.idle_gate();
    until("idle", || queue.is_idle());

    let mut live = None;
    let ran = gate.run_if_idle(|hashes, _| {
        live = Some(hashes.clone());
        rig.put("late.pdf", 4);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(stub.calls("late.pdf"), 0, "claimed beside the work");
    });
    assert_eq!(ran, Some(true));
    let expected = [1, 2, 3].map(|byte| ContentHash::from_bytes([byte; 32]));
    assert_eq!(live, Some(expected.into_iter().collect()));
    until("claimed afterwards", || stub.calls("late.pdf") == 1);

    stub.hold(true);
    rig.put("busy.pdf", 5);
    until("running", || stub.calls("busy.pdf") == 1);
    assert_eq!(gate.run_if_idle(|_, _| panic!("not idle")), Some(false));
    queue.shutdown();
    assert_eq!(gate.run_if_idle(|_, _| panic!("stopped")), None);
}

#[test]
fn an_interrupt_and_a_shutdown_end_long_idle_work() {
    for interrupt in [true, false] {
        let rig = Rig::new();
        let queue = rig.start(&Stub::new(1));
        let gate = queue.idle_gate();
        until("idle", || queue.is_idle());
        let (started, running) = std::sync::mpsc::channel();
        let work = std::thread::spawn(move || {
            gate.run_if_idle(|_, ended| {
                started.send(()).expect("test");
                until("to be told to end", ended);
            })
        });
        running.recv().expect("work");
        if interrupt {
            queue.interrupt_idle_work();
            assert_eq!(work.join().expect("work"), Some(true));
            queue.shutdown();
        } else {
            queue.shutdown();
            assert_eq!(work.join().expect("work"), Some(true));
        }
    }
}

#[test]
fn a_close_judges_idleness_after_the_claims_have_settled() {
    // The extraction held at the close finishes, or is cut short, as the queue stops.
    for finishes in [true, false] {
        let rig = Rig::new();
        rig.put("a.pdf", 1);
        let stub = Stub::new(1);
        stub.finishes_at_shutdown.store(finishes, Ordering::SeqCst);
        stub.hold(true);
        let queue = rig.start(&stub);
        until("the claim", || stub.calls("a.pdf") == 1);
        assert_eq!(queue.in_flight(), 1);
        let live = queue.shutdown_for_close();
        if finishes {
            assert_eq!(rig.state("a.pdf"), "extracted");
            let live = live.expect("nothing was left");
            assert!(live.contains(&ContentHash::from_bytes([1; 32])));
        } else {
            assert_eq!(rig.state("a.pdf"), "pending");
            assert_eq!(live, None, "work was left");
        }
    }
}

/// A write that fails for a reason of its own runs out of attempts, though SQLite
/// reports it like any other error (#430).
#[test]
fn a_write_that_always_fails_for_one_asset_is_given_up() {
    let rig = Rig::new();
    let stub = Stub::new(1);
    rig.put("a.pdf", 1);
    rig.put("b.pdf", 2);
    Connection::open(serat_index::index_path(rig.handle.index_dir()))
        .expect("connection")
        .execute_batch(
            "CREATE TRIGGER refuse BEFORE UPDATE OF extract_state ON assets
             WHEN new.extract_state = 'extracted'
              AND new.note_id = (SELECT id FROM notes WHERE path = 'a.pdf')
             BEGIN SELECT RAISE(ABORT, 'refused'); END",
        )
        .expect("trigger");
    let queue = rig.start(&stub);
    until("given up", || queue.is_idle());
    assert_eq!(stub.calls("a.pdf"), MAX_ATTEMPTS as usize);
    assert_eq!(rig.state("a.pdf"), "pending");
    assert_eq!(rig.state("b.pdf"), "extracted");
    queue.shutdown();
}

#[test]
fn a_panicking_extractor_costs_bounded_attempts_and_one_pending_row() {
    let rig = Rig::new();
    let stub = Stub::new(1);
    stub.answer("a.pdf", Answer::Panic);
    rig.put("a.pdf", 1);
    rig.put("b.pdf", 2);
    let queue = rig.start(&stub);
    until("given up", || queue.is_idle());
    assert_eq!(stub.calls("a.pdf"), MAX_ATTEMPTS as usize);
    assert_eq!(queue.in_flight(), 0);
    assert_eq!(rig.state("a.pdf"), "pending");
    assert_eq!(rig.state("b.pdf"), "extracted");
    // The threads that caught it still work.
    rig.put("c.pdf", 3);
    until("still running", || rig.state("c.pdf") == "extracted");
}

#[test]
fn text_leaves_and_arrives_in_bounded_groups() {
    let rig = Rig::new();
    let stub = Stub::new(1);
    let count = GROUP_BLOCKS * 3;
    stub.answer("long.pdf", Answer::Blocks(count));
    rig.put("long.pdf", 1);
    let queue = rig.start(&stub);
    until("first", || queue.is_idle());
    queue.shutdown();
    // A new version: the old rows go, over several writes, before the new ones.
    let newer = Stub::new(2);
    newer.answer("long.pdf", Answer::Blocks(3));
    let queue = rig.start(&newer);
    until("second", || {
        rig.row("long.pdf").1 == Some(2) && queue.is_idle()
    });
    assert_eq!((rig.hits("v1"), rig.hits("v2")), (0, 3));
}

#[test]
fn shutdown_mid_extraction_leaves_the_row_for_the_next_queue() {
    let rig = Rig::new();
    let stub = Stub::new(1);
    stub.hold(true);
    rig.put("a.pdf", 1);
    let queue = rig.start(&stub);
    until("reading", || stub.running.load(Ordering::SeqCst) == 1);
    // Releases the held call, which answers as a killed worker does.
    queue.shutdown();
    assert_eq!(rig.state("a.pdf"), "pending");

    let next = Stub::new(1);
    let _queue = rig.start(&next);
    until("extracted", || rig.state("a.pdf") == "extracted");
}

#[test]
fn a_rename_to_another_type_drops_the_text_and_asks_again() {
    let rig = Rig::new();
    let stub = Stub::new(1);
    rig.put("a.pdf", 1);
    let queue = rig.start(&stub);
    until("extracted", || rig.state("a.pdf") == "extracted");
    rig.handle
        .writer()
        .submit(IndexOp::Rename {
            from: VaultPath::new("a.pdf").expect("path"),
            to: VaultPath::new("a.png").expect("path"),
        })
        .expect("submit");
    rig.handle.writer().flush().expect("flush");
    until("unavailable", || rig.state("a.png") == "unavailable");
    assert_eq!(rig.hits("needle01"), 0);
    drop(queue);
}
