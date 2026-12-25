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
}

#[derive(Default)]
struct Stub {
    version: u32,
    answers: Mutex<HashMap<String, Answer>>,
    calls: Mutex<Vec<(String, ContentHash)>>,
    /// While true, `extract` does not return.
    held: Mutex<bool>,
    released: Condvar,
    running: AtomicUsize,
    peak: AtomicUsize,
    stale: AtomicBool,
    down: AtomicBool,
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
        let held = self.held.lock().expect("held");
        drop(self.released.wait_while(held, |held| *held));
        self.running.fetch_sub(1, Ordering::SeqCst);
        if self.down.load(Ordering::SeqCst) {
            return ExtractionOutcome::Deferred { error: "io".into() };
        }
        let answer = self
            .answers
            .lock()
            .expect("answers")
            .get(&name)
            .copied()
            .unwrap_or(Answer::Blocks(1));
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
            Answer::Off => ExtractionOutcome::Off,
        }
    }

    fn is_current(&self, _: &str, _: ContentHash) -> bool {
        !self.stale.load(Ordering::SeqCst)
    }

    fn shutdown(&self) {
        self.down.store(true, Ordering::SeqCst);
        self.hold(false);
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    handle: IndexHandle,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp");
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
fn five_pending_put_four_in_flight() {
    let rig = Rig::new();
    let stub = Stub::new(1);
    stub.hold(true);
    for n in 0..5 {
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
    rig.put("later.png", 9);
    stub.hold(false);
    until("idle", || queue.is_idle());
    assert_eq!(stub.peak.load(Ordering::SeqCst), 4);
    for n in 0..5 {
        assert_eq!(rig.state(&format!("{n}.pdf")), "extracted");
    }
    assert_eq!(rig.state("later.png"), "unavailable");
    assert_eq!(stub.calls("later.png"), 0);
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
fn off_stops_the_queue_and_says_why() {
    let rig = Rig::new();
    let stub = Stub::new(1);
    stub.answer("0.pdf", Answer::Off);
    rig.put("0.pdf", 0);
    let told = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&told);
    let queue = rig.start_with(
        &stub,
        QueueOptions {
            on_off: Some(Box::new(move |reason| {
                assert_eq!(reason, OffReason::ConfinementUnavailable);
                count.fetch_add(1, Ordering::SeqCst);
            })),
            ..QueueOptions::default()
        },
    );
    until("off", || told.load(Ordering::SeqCst) == 1);
    assert_eq!(queue.off(), Some(OffReason::ConfinementUnavailable));
    until("idle", || queue.is_idle());
    let calls = stub.calls.lock().expect("calls").len();
    rig.put("after.pdf", 1);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(stub.calls.lock().expect("calls").len(), calls);
    assert_eq!(rig.state("0.pdf"), "pending");
    assert_eq!(rig.state("after.pdf"), "pending");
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
