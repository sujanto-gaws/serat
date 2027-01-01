//! The extraction queue (ADR-0024 decision 4, architecture §7.5): fills the extraction
//! state of `assets` rows, off the writer thread, through [`AssetExtractor`].
//!
//! Serves: FR-BIN-07, FR-BIN-08, FR-BIN-09, FR-BIN-10, NFR-PRF-09, NFR-REL-03.
//!
//! **There is no list of work.** The pending set is the `assets` rows themselves, so
//! the queue is bounded by construction: it holds at most [`MAX_IN_FLIGHT`] claims,
//! and what is in memory beside them is the rows it was told to try later.
//!
//! **One writer (ADR-0001).** Each worker thread reads over its own short-lived
//! read-only connection and sends what it extracted to the writer in groups of at most
//! [`GROUP_BLOCKS`] blocks, waiting for each to commit. One gate lets a single group
//! into the writer's queue at a time, so a save waits behind one group at most,
//! however many assets are in flight.
//!
//! It opens no vault file and knows no format (§2.1): the extractor does both.

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::in_use::Leased;
use rusqlite::{Connection, OpenFlags};
use serat_core::{
    AssetExtractor, ContentHash, ExtractedBlock, ExtractedBlocks, ExtractionOutcome,
    ExtractorVersion, IndexCause, IndexError, IndexErrorKind, VaultPath,
};

use crate::read::READ_PRAGMAS;
use crate::schema::sqlite;
use crate::writer::{WriterHandle, Written};

/// The most assets in flight at once (ADR-0024 decision 4 item 2). `extract` runs on
/// the caller's thread, so this is also the most workers that run.
pub const MAX_IN_FLIGHT: usize = 4;

/// The most blocks in one write (decision 4 item 4).
pub const GROUP_BLOCKS: usize = 500;

/// The most text in one write. A save waits behind one group, and the writer's time
/// for a group follows its text far more than its rows. A block longer than this goes
/// alone: it has one locator and is not split.
pub const GROUP_BYTES: usize = 16 * 1024;

/// How many times one asset is tried in a session while it keeps being deferred. After
/// that it stays `pending` until the next open.
pub const MAX_ATTEMPTS: u32 = 4;

/// The delay after the first deferral. Each further one is four times the last.
const RETRY_AFTER: Duration = Duration::from_secs(2);

/// The least the queue pauses after a write that was not made, so that one that fails
/// at once cannot turn the pause into a busy loop.
const PAUSE_MIN: Duration = Duration::from_millis(100);
/// The pause starts at `retry_after` and doubles with each further write that was not
/// made, up to this, until a file's writes succeed.
const PAUSE_CAP: Duration = Duration::from_secs(60);

/// Why a write of the queue's did not happen.
#[derive(Debug)]
enum WriteError {
    /// [`Written::NotNow`].
    NotNow(Option<IndexCause>),
    /// What was read for the write could not be: the file's own failure.
    Unreadable(String),
    /// The write's own failure.
    Own(IndexError),
}

impl From<IndexError> for WriteError {
    fn from(error: IndexError) -> Self {
        Self::Own(error)
    }
}

/// Why no new extraction is made for the rest of the session. The queue keeps running:
/// what the cache answers is still served (ADR-0024 Amendment 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OffReason {
    /// The operating system cannot confine a worker here (NFR-SEC-03). Rows stay
    /// `pending`.
    ConfinementUnavailable,
}

/// Called once, from a worker thread, when extraction is first found to be off, with the
/// extractor's account of what failed.
pub type OnOff = Box<dyn Fn(OffReason, &str) + Send + Sync>;

/// How a queue is started.
pub struct QueueOptions {
    /// Supervising threads, clamped to 1..=[`MAX_IN_FLIGHT`].
    pub workers: usize,
    /// The first back-off of a deferred asset.
    pub retry_after: Duration,
    /// Told when extraction is found to be off.
    pub on_off: Option<OnOff>,
}

impl std::fmt::Debug for QueueOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QueueOptions")
            .field("workers", &self.workers)
            .field("retry_after", &self.retry_after)
            .finish_non_exhaustive()
    }
}

impl Default for QueueOptions {
    /// min(cores − 1, 4), at least one (architecture §2.2).
    fn default() -> Self {
        Self {
            workers: crate::incremental::parse_pool_threads().min(MAX_IN_FLIGHT),
            retry_after: RETRY_AFTER,
            on_off: None,
        }
    }
}

/// Which row a write is for. It applies only while the row is still `pending` with this
/// content and MIME type (decision 4 item 6), so a late result is discarded.
#[derive(Debug, Clone)]
pub(crate) struct Key {
    pub note_id: i64,
    /// `notes.hash` as claimed.
    pub hash: String,
    pub mime: String,
}

/// The last group's facts.
#[derive(Debug)]
pub(crate) struct Summary {
    pub extractor: ExtractorVersion,
    pub extracted_at: i64,
    pub page_count: Option<u32>,
    pub needs_ocr: bool,
    pub truncated: bool,
}

/// One transaction the writer makes for the queue.
#[derive(Debug)]
pub(crate) enum Write {
    /// Put rows back to `pending`: (note id, `notes.hash`).
    Requeue(Vec<(i64, String)>),
    /// Delete one group's worth of the rows an earlier run left. Answers `false`
    /// when there were none.
    Clear(Key),
    /// No extractor claims the file.
    Unavailable(Key),
    /// A failure that belongs to the file.
    Failed {
        key: Key,
        extractor: ExtractorVersion,
        extracted_at: i64,
        error: String,
    },
    /// Some of a document's blocks. `ord` is the first one's. `done` makes the row
    /// `extracted`.
    Blocks {
        key: Key,
        ord: u32,
        blocks: Vec<ExtractedBlock>,
        done: Option<Summary>,
    },
}

impl Write {
    /// Whether nothing more is to be written for the row once this has been.
    pub(crate) fn finishes(&self) -> bool {
        !matches!(self, Self::Clear(_) | Self::Blocks { done: None, .. })
    }

    /// Whether it is for the note `id`.
    #[cfg(any(test, feature = "test-hooks"))]
    pub(crate) fn is_for(&self, id: i64) -> bool {
        match self {
            Self::Requeue(rows) => rows.iter().any(|(note, _)| *note == id),
            Self::Clear(key)
            | Self::Unavailable(key)
            | Self::Failed { key, .. }
            | Self::Blocks { key, .. } => key.note_id == id,
        }
    }
}

/// How the writer tells the queue that there may be new rows. Its lock is held only to
/// read or bump a number, so the writer never waits for a claim.
#[derive(Debug, Default)]
pub(crate) struct Wake {
    epoch: Mutex<u64>,
    changed: Condvar,
}

impl Wake {
    pub(crate) fn wake(&self) {
        *lock(&self.epoch) += 1;
        self.changed.notify_all();
    }

    fn epoch(&self) -> u64 {
        *lock(&self.epoch)
    }

    /// Wait until woken since `seen`, or for `timeout`.
    fn wait(&self, seen: u64, timeout: Option<Duration>) {
        let epoch = lock(&self.epoch);
        match timeout {
            None => drop(self.changed.wait_while(epoch, |now| *now == seen)),
            Some(timeout) => drop(
                self.changed
                    .wait_timeout_while(epoch, timeout, |now| *now == seen),
            ),
        }
    }
}

/// A row [`Shared::reconcile`] looks at.
struct Settled {
    note_id: i64,
    hash: String,
    mime: String,
    state: String,
    extractor: Option<String>,
    version: Option<u32>,
    extracted: Option<String>,
    cut: bool,
}

/// How long the pause after `before` pauses in a row is.
fn pause_length(retry_after: Duration, before: u32) -> Duration {
    let factor = 2_u32.saturating_pow(before);
    retry_after
        .max(PAUSE_MIN)
        .saturating_mul(factor)
        .min(PAUSE_CAP)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug)]
struct Retry {
    attempts: u32,
    at: Instant,
}

/// A row whose last write was turned away. It goes behind every row that was not, and
/// the longest waiting of these goes first, so that one file cannot stop the others.
#[derive(Debug, Clone, Copy)]
struct TurnedAway {
    order: u64,
    /// The writer's commits then. More of them since mean the store works.
    commits: u64,
}

#[derive(Debug, Default)]
struct Claims {
    /// Whether the rows the registry disagrees with have been requeued.
    reconciled: bool,
    claimed: HashSet<i64>,
    /// By note id and hash: new bytes start afresh.
    deferred: HashMap<(i64, String), Retry>,
    /// Nothing is claimed before this: a write could not be made.
    paused_until: Option<Instant>,
    /// How many pauses in a row, which sets the length of the next.
    pauses: u32,
    turned_away: HashMap<(i64, String), TurnedAway>,
    /// Orders [`Claims::turned_away`].
    turns: u64,
    /// The writer's commits when [`Shared::reconcile`]'s write was last turned away,
    /// and how often it has counted.
    reconcile_turned_away: Option<u64>,
    reconcile_attempts: u32,
}

struct Shared {
    index: PathBuf,
    writer: WriterHandle,
    extractor: Arc<dyn AssetExtractor>,
    retry_after: Duration,
    on_off: Option<OnOff>,
    stop: AtomicBool,
    /// The idle work in progress, and any later one, is to end early.
    interrupt: AtomicBool,
    off: Mutex<Option<OffReason>>,
    claims: Mutex<Claims>,
    wake: Arc<Wake>,
    /// One group in the writer's queue at a time. Guards no data.
    gate: Mutex<()>,
}

struct Job {
    key: Key,
    path: VaultPath,
    hash: ContentHash,
}

enum Next {
    Run(Job),
    /// Nothing to claim until woken, or until this much time has passed.
    Wait(Option<Duration>),
    Exit,
}

/// See [`ExtractionQueue::idle_gate`].
pub struct IdleGate(Arc<Shared>);

impl std::fmt::Debug for IdleGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IdleGate")
    }
}

impl IdleGate {
    /// If the queue is idle, run `work` with the content hash of every asset the index
    /// holds, and claim nothing until it returns: no extraction runs beside it.
    ///
    /// A close and a stop wait for `work`, so it has to ask the function it is given
    /// between steps and return once that answers `true`.
    ///
    /// `None` once the queue is stopping, `Some(false)` if `work` was not run because
    /// the queue was busy or the index could not be read, which is not an empty set.
    pub fn run_if_idle(
        &self,
        work: impl FnOnce(&HashSet<ContentHash>, &dyn Fn() -> bool),
    ) -> Option<bool> {
        let claims = lock(&self.0.claims);
        if self.0.stopped() {
            return None;
        }
        if !self.0.idle(&claims) {
            return Some(false);
        }
        match self.0.asset_hashes() {
            Ok(hashes) => {
                work(&hashes, &|| {
                    self.0.stopped() || self.0.interrupt.load(Ordering::SeqCst)
                });
                Some(true)
            }
            Err(error) => {
                eprintln!("serat: extraction: {error}");
                Some(false)
            }
        }
    }
}

/// The queue of one open index.
pub struct ExtractionQueue {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

impl std::fmt::Debug for ExtractionQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExtractionQueue")
            .field("workers", &self.threads.len())
            .field("off", &self.off())
            .finish_non_exhaustive()
    }
}

impl ExtractionQueue {
    /// Start the queue over the index in `index_dir`. It returns at once.
    ///
    /// **Start it only when the index is `Ready` and the catch-up is complete**
    /// (decision 4 item 2). `writer` is that index's. Shut the queue down before the
    /// index is closed or rebuilt, and start another, with a new extractor, afterwards.
    ///
    /// # Errors
    ///
    /// [`IndexError::WriterStopped`] if the writer has gone, or no thread could be
    /// started.
    pub fn start(
        index_dir: &std::path::Path,
        writer: WriterHandle,
        extractor: Arc<dyn AssetExtractor>,
        options: QueueOptions,
    ) -> Result<Self, IndexError> {
        let wake = Arc::new(Wake::default());
        writer.watch_assets(Arc::clone(&wake))?;
        let shared = Arc::new(Shared {
            index: crate::index_path(index_dir),
            writer,
            extractor,
            retry_after: options.retry_after,
            on_off: options.on_off,
            stop: AtomicBool::new(false),
            interrupt: AtomicBool::new(false),
            off: Mutex::new(None),
            claims: Mutex::default(),
            wake,
            gate: Mutex::new(()),
        });
        let mut queue = Self {
            shared,
            threads: Vec::new(),
        };
        for n in 0..options.workers.clamp(1, MAX_IN_FLIGHT) {
            let shared = Arc::clone(&queue.shared);
            // On failure, dropping `queue` stops the threads already started.
            let thread = std::thread::Builder::new()
                .name(format!("serat-extract-queue-{n}"))
                .spawn(move || shared.run())
                .map_err(|_| IndexError::WriterStopped)?;
            queue.threads.push(thread);
        }
        Ok(queue)
    }

    /// Why new extraction is off, or `None`. Known only once a file has needed a
    /// worker.
    #[must_use]
    pub fn off(&self) -> Option<OffReason> {
        *lock(&self.shared.off)
    }

    /// How many assets are claimed.
    #[must_use]
    pub fn in_flight(&self) -> usize {
        lock(&self.shared.claims).claimed.len()
    }

    /// Whether nothing is claimed and nothing is left that this session will try,
    /// which is when the cache may be cleaned (decision 2). A row set aside because
    /// extraction is off counts as not to be tried. An index that cannot be read is not
    /// idle.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.shared.idle(&lock(&self.shared.claims))
    }

    /// A handle for work that no extraction may run beside, the cache clean-up. It
    /// outlives the queue, so it can be used without holding the queue.
    #[must_use]
    pub fn idle_gate(&self) -> IdleGate {
        IdleGate(Arc::clone(&self.shared))
    }

    /// Tell the work [`IdleGate::run_if_idle`] is running to end early, for a close.
    /// It takes no lock and does not wait. Stopping the queue says the same.
    pub fn interrupt_idle_work(&self) {
        self.shared.interrupt.store(true, Ordering::SeqCst);
    }

    /// Stop the extractor's workers and the queue's threads, and wait for them. What
    /// was in flight stays `pending`.
    pub fn shutdown(mut self) {
        self.stop();
    }

    /// [`ExtractionQueue::shutdown`] for a close that owes the cache clean-up
    /// (ADR-0024 decision 2). Returns the content hash of every asset the index holds
    /// if the stopped queue has nothing left that this session would try, and `None`
    /// if work is left or the index cannot be read.
    ///
    /// Idleness is judged after the threads are joined. A claim outlives the commit of
    /// its result, so a running queue can look busy with every row already written.
    #[must_use]
    pub fn shutdown_for_close(mut self) -> Option<HashSet<ContentHash>> {
        self.stop();
        if !self.shared.idle(&lock(&self.shared.claims)) {
            return None;
        }
        self.shared
            .asset_hashes()
            .inspect_err(|error| eprintln!("serat: extraction: {error}"))
            .ok()
    }

    fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.extractor.shutdown();
        self.shared.wake.wake();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

impl Drop for ExtractionQueue {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Shared {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn idle(&self, claims: &Claims) -> bool {
        claims.claimed.is_empty()
            && claims.reconciled
            && matches!(
                self.find(claims),
                Ok((None, None)) | Err(IndexError::WriterStopped)
            )
    }

    /// The content hash of every asset the index holds (decision 2).
    fn asset_hashes(&self) -> Result<HashSet<ContentHash>, IndexError> {
        let conn = self.read()?;
        let mut statement = conn
            .prepare("SELECT n.hash FROM assets a JOIN notes n ON n.id = a.note_id")
            .map_err(sqlite)?;
        let mut rows = statement.query([]).map_err(sqlite)?;
        let mut hashes = HashSet::new();
        while let Some(row) = rows.next().map_err(sqlite)? {
            let hex: String = row.get(0).map_err(sqlite)?;
            if let Ok(hash) = ContentHash::from_hex(&hex) {
                hashes.insert(hash);
            }
        }
        Ok(hashes)
    }

    fn run(&self) {
        loop {
            let seen = self.wake.epoch();
            match self.next() {
                Next::Run(job) => {
                    let id = job.key.note_id;
                    let key = (id, job.key.hash.clone());
                    // A panicking extractor costs one row, not a thread and a claim.
                    if catch_unwind(AssertUnwindSafe(|| self.extract(job))).is_err() {
                        self.defer(key, "the extractor panicked");
                    }
                    lock(&self.claims).claimed.remove(&id);
                }
                Next::Wait(timeout) => self.wake.wait(seen, timeout),
                Next::Exit => return,
            }
        }
    }

    fn next(&self) -> Next {
        // Held while reading, so two threads cannot claim one row. The writer never
        // takes it.
        let mut claims = lock(&self.claims);
        if self.stopped() {
            return Next::Exit;
        }
        // Nothing is read, from the cache either, for a write that cannot be made.
        if self.writer.holding() {
            return Next::Wait(Some(self.retry_after.max(PAUSE_MIN)));
        }
        if let Some(left) = claims
            .paused_until
            .and_then(|until| until.checked_duration_since(Instant::now()))
            && !left.is_zero()
        {
            return Next::Wait(Some(left));
        }
        if !claims.reconciled {
            match self.reconcile() {
                Ok(()) => claims.reconciled = true,
                Err(WriteError::Own(IndexError::WriterStopped)) => return Next::Exit,
                Err(error) => {
                    if let Some(wait) = self.reconcile_failed(&mut claims, error) {
                        return Next::Wait(Some(wait));
                    }
                    claims.reconciled = true;
                }
            }
        }
        match self.find(&claims) {
            Ok((Some(job), _)) => {
                claims.claimed.insert(job.key.note_id);
                Next::Run(job)
            }
            Ok((None, due)) => Next::Wait(due),
            Err(error) => {
                eprintln!("serat: extraction: {error}");
                Next::Wait(Some(self.retry_after))
            }
        }
    }

    fn read(&self) -> Result<Leased, IndexError> {
        let conn = Leased::new(&self.index, || {
            Connection::open_with_flags(
                &self.index,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .map_err(sqlite)
        })?;
        conn.execute_batch(READ_PRAGMAS).map_err(sqlite)?;
        Ok(conn)
    }

    /// The first claimable row in note id order, and how long until a deferred one is
    /// due.
    fn find(&self, claims: &Claims) -> Result<(Option<Job>, Option<Duration>), IndexError> {
        let conn = self.read()?;
        let mut statement = conn
            .prepare(
                "SELECT a.note_id, n.hash, a.mime, n.path
                   FROM assets a JOIN notes n ON n.id = a.note_id
                  WHERE a.extract_state = 'pending' AND n.local = 1
                  ORDER BY a.note_id",
            )
            .map_err(sqlite)?;
        let mut rows = statement.query([]).map_err(sqlite)?;
        let now = Instant::now();
        let mut due: Option<Duration> = None;
        let mut again: Option<(u64, Job)> = None;
        while let Some(row) = rows.next().map_err(sqlite)? {
            let key = Key {
                note_id: row.get(0).map_err(sqlite)?,
                hash: row.get(1).map_err(sqlite)?,
                mime: row.get(2).map_err(sqlite)?,
            };
            if claims.claimed.contains(&key.note_id) {
                continue;
            }
            if let Some(retry) = claims.deferred.get(&(key.note_id, key.hash.clone())) {
                if retry.attempts >= MAX_ATTEMPTS {
                    continue;
                }
                if retry.at > now {
                    let wait = retry.at - now;
                    due = Some(due.map_or(wait, |d| d.min(wait)));
                    continue;
                }
            }
            let path: String = row.get(3).map_err(sqlite)?;
            let (Ok(hash), Ok(path)) = (ContentHash::from_hex(&key.hash), VaultPath::new(&path))
            else {
                continue;
            };
            let turned_away = claims.turned_away.get(&(key.note_id, key.hash.clone()));
            let job = Job { key, path, hash };
            let Some(turned_away) = turned_away else {
                return Ok((Some(job), due));
            };
            if again
                .as_ref()
                .is_none_or(|(order, _)| turned_away.order < *order)
            {
                again = Some((turned_away.order, job));
            }
        }
        Ok((again.map(|(_, job)| job), due))
    }

    /// Every local asset that is not waiting to be extracted.
    fn settled_rows(&self) -> Result<Vec<Settled>, IndexError> {
        let conn = self.read()?;
        let mut statement = conn
            .prepare(
                "SELECT a.note_id, n.hash, a.mime, a.extract_state, a.extractor,
                        a.extractor_ver, a.content_hash, a.truncated
                   FROM assets a JOIN notes n ON n.id = a.note_id
                  WHERE a.extract_state <> 'pending' AND n.local = 1",
            )
            .map_err(sqlite)?;
        let rows = statement
            .query_map([], |row| {
                Ok(Settled {
                    note_id: row.get(0)?,
                    hash: row.get(1)?,
                    mime: row.get(2)?,
                    state: row.get(3)?,
                    extractor: row.get(4)?,
                    version: row.get(5)?,
                    extracted: row.get(6)?,
                    cut: row.get::<_, Option<bool>>(7)? == Some(true),
                })
            })
            .map_err(sqlite)?
            .collect::<Result<_, _>>()
            .map_err(sqlite)?;
        Ok(rows)
    }

    /// Requeue the rows that disagree with the registry (decision 4 item 3): a format
    /// that has gained an extractor or a newer version, and a failed or cut-short row
    /// whose cache entry no longer answers for it. A complete row is never asked about.
    fn reconcile(&self) -> Result<(), WriteError> {
        // Everything is read and the connection closed before the extractor is asked:
        // its answer may read the cache, and a rebuild waits for the lease (#389).
        let mut stale = Vec::new();
        for row in self.settled_rows()? {
            let Some(current) = self.extractor.claims(&row.mime) else {
                continue;
            };
            let outdated = row.state == "unavailable"
                || row.extractor.as_deref() != Some(current.name)
                || row.version != Some(current.version)
                || row.extracted.as_deref() != Some(row.hash.as_str())
                || ((row.state == "failed" || row.cut)
                    && ContentHash::from_hex(&row.hash)
                        .is_ok_and(|hash| !self.extractor.is_current(&row.mime, hash)));
            if outdated {
                stale.push((row.note_id, row.hash));
            }
        }
        for group in stale.chunks(GROUP_BLOCKS) {
            self.write(Write::Requeue(group.to_vec()))?;
        }
        Ok(())
    }

    fn extract(&self, job: Job) {
        let Job { key, path, hash } = job;
        // Asked whether or not a worker claims the type: the cache answers first, and
        // needs none (Amendment 3).
        let outcome = self.extractor.extract(&path, hash);
        let retry = (key.note_id, key.hash.clone());
        // Before any result: the old rows leave in groups too, so that no one write
        // holds the writer for a whole document.
        if !matches!(
            outcome,
            ExtractionOutcome::Deferred { .. } | ExtractionOutcome::Off { .. }
        ) {
            match self.clear(&key) {
                Ok(true) => {}
                Ok(false) => return,
                Err(error) => return self.failed_write(retry, error),
            }
        }
        let written = match outcome {
            ExtractionOutcome::Unavailable => self.write(Write::Unavailable(key)),
            ExtractionOutcome::Failed {
                extractor,
                extracted_at,
                error,
            } => self.write(Write::Failed {
                key,
                extractor,
                extracted_at,
                error,
            }),
            ExtractionOutcome::Extracted {
                extractor,
                extracted_at,
                page_count,
                needs_ocr,
                truncated,
                blocks,
            } => self.write_blocks(
                &key,
                blocks,
                Summary {
                    extractor,
                    extracted_at,
                    page_count,
                    needs_ocr,
                    truncated,
                },
            ),
            ExtractionOutcome::Deferred { error } => {
                // Shutting down is what deferred it: nothing to count.
                if !self.stop.load(Ordering::SeqCst) {
                    self.defer(retry, &error);
                }
                return;
            }
            ExtractionOutcome::Off { detail } => {
                // This row needs a worker. It is not tried again this session.
                lock(&self.claims).deferred.insert(
                    retry,
                    Retry {
                        attempts: MAX_ATTEMPTS,
                        at: Instant::now(),
                    },
                );
                self.turn_off(OffReason::ConfinementUnavailable, &detail);
                return;
            }
        };
        match written {
            Ok(()) => {
                let mut claims = lock(&self.claims);
                claims.pauses = 0;
                claims.deferred.remove(&retry);
                claims.turned_away.remove(&retry);
            }
            Err(error) => self.failed_write(retry, error),
        }
    }

    fn failed_write(&self, key: (i64, String), error: WriteError) {
        match error {
            WriteError::NotNow(cause) => self.turned_away(key, cause),
            WriteError::Unreadable(why) => self.defer(key, &why),
            WriteError::Own(IndexError::WriterStopped) => {
                self.stop.store(true, Ordering::SeqCst);
                self.wake.wake();
            }
            WriteError::Own(error) => self.defer(key, &error.to_string()),
        }
    }

    /// A write for the row was not made. That is no attempt on the file, and the
    /// whole queue pauses, unless the cause is none that is known and the writer has
    /// committed something since the last time: then the store works, the attempt
    /// counts, and the file waits by itself.
    fn turned_away(&self, key: (i64, String), cause: Option<IndexCause>) {
        let status = self.writer.status();
        let commits = status.commits();
        let mut claims = lock(&self.claims);
        claims.turns += 1;
        let turn = TurnedAway {
            order: claims.turns,
            commits,
        };
        let before = claims.turned_away.insert(key.clone(), turn);
        let counts = cause == Some(IndexCause::Other)
            && before.is_some_and(|before| commits > before.commits);
        if counts {
            drop(claims);
            status.file_at_fault();
            self.defer(key, "the index takes other writes and not this one");
        } else {
            self.pause(&mut claims);
        }
    }

    /// [`Shared::reconcile`] failed. How long to wait before it is tried again, or
    /// `None` to go on without it until the next open: its write has counted, by the
    /// rule for a file's, or failed for its row, [`MAX_ATTEMPTS`] times.
    fn reconcile_failed(&self, claims: &mut Claims, error: WriteError) -> Option<Duration> {
        let counts = match error {
            WriteError::NotNow(cause) => {
                let commits = self.writer.status().commits();
                let before = claims.reconcile_turned_away.replace(commits);
                let counts = cause == Some(IndexCause::Other)
                    && before.is_some_and(|before| commits > before);
                if !counts {
                    self.pause(claims);
                    return Some(self.retry_after.max(PAUSE_MIN));
                }
                self.writer.status().file_at_fault();
                true
            }
            WriteError::Own(error) => {
                eprintln!("serat: extraction: {error}");
                error.kind() == IndexErrorKind::Row
            }
            WriteError::Unreadable(why) => {
                eprintln!("serat: extraction: {why}");
                false
            }
        };
        if !counts {
            return Some(self.retry_after);
        }
        claims.reconcile_attempts += 1;
        if claims.reconcile_attempts >= MAX_ATTEMPTS {
            return None;
        }
        let factor = 4_u32.saturating_pow(claims.reconcile_attempts - 1);
        let wait = self.retry_after.saturating_mul(factor).max(PAUSE_MIN);
        claims.paused_until = Some(Instant::now() + wait);
        Some(wait)
    }

    fn pause(&self, claims: &mut Claims) {
        let now = Instant::now();
        // Several threads turned away at once are one pause.
        if claims.paused_until.is_some_and(|until| until > now) {
            return;
        }
        claims.paused_until = Some(now + pause_length(self.retry_after, claims.pauses));
        claims.pauses = claims.pauses.saturating_add(1);
    }

    /// Delete the rows an earlier run left. `false` if the queue is stopping first.
    fn clear(&self, key: &Key) -> Result<bool, WriteError> {
        while self.write_applied(Write::Clear(key.clone()))? {
            if self.stop.load(Ordering::SeqCst) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether the row was still the one the write was made for.
    fn write_applied(&self, write: Write) -> Result<bool, WriteError> {
        let _one = lock(&self.gate);
        match self.writer.write_extraction(write)? {
            Written::Done(applied) => Ok(applied),
            Written::NotNow(cause) => Err(WriteError::NotNow(cause)),
        }
    }

    fn write(&self, write: Write) -> Result<(), WriteError> {
        self.write_applied(write).map(|_| ())
    }

    /// Send the blocks a group at a time. Stops early, leaving the row `pending`, if
    /// the row has moved on or the queue is stopping.
    fn write_blocks(
        &self,
        key: &Key,
        mut blocks: ExtractedBlocks,
        summary: Summary,
    ) -> Result<(), WriteError> {
        let mut ord = 0;
        let mut ahead = blocks.next();
        loop {
            let mut group = Vec::new();
            let mut bytes = 0;
            while group.len() < GROUP_BLOCKS
                && let Some(block) = ahead.take()
            {
                let block = block.map_err(|e| {
                    WriteError::Unreadable(format!("the cache entry could not be read: {e}"))
                })?;
                if !group.is_empty() && bytes + block.text.len() > GROUP_BYTES {
                    ahead = Some(Ok(block));
                    break;
                }
                bytes += block.text.len();
                group.push(block);
                ahead = blocks.next();
            }
            let sent = u32::try_from(group.len()).unwrap_or(u32::MAX);
            let write = |done| Write::Blocks {
                key: key.clone(),
                ord,
                blocks: group,
                done,
            };
            if ahead.is_none() {
                return self.write(write(Some(summary)));
            }
            let applied = self.write_applied(write(None))?;
            if !applied || self.stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            ord = ord.saturating_add(sent);
        }
    }

    fn defer(&self, key: (i64, String), why: &str) {
        let mut claims = lock(&self.claims);
        let retry = claims.deferred.entry(key).or_insert(Retry {
            attempts: 0,
            at: Instant::now(),
        });
        retry.attempts += 1;
        let factor = 4_u32.saturating_pow(retry.attempts - 1);
        retry.at = Instant::now() + self.retry_after.saturating_mul(factor);
        eprintln!(
            "serat: extraction deferred ({why}), attempt {}",
            retry.attempts
        );
        drop(claims);
        // A sleeping thread has to learn the new due time.
        self.wake.wake();
    }

    fn turn_off(&self, reason: OffReason, detail: &str) {
        let first = lock(&self.off).replace(reason).is_none();
        if first && let Some(on_off) = &self.on_off {
            on_off(reason, detail);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TC-218: the pause starts at `retry_after`, doubles, and stops at the cap.
    #[test]
    fn the_pause_starts_at_two_seconds_and_doubles_to_a_minute() {
        let seconds = |before| pause_length(RETRY_AFTER, before).as_secs();
        let lengths: Vec<_> = (0..7).map(seconds).collect();
        assert_eq!(lengths, [2, 4, 8, 16, 32, 60, 60]);
        assert_eq!(pause_length(RETRY_AFTER, u32::MAX), PAUSE_CAP);
    }
}
