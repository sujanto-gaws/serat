//! The single-writer actor (ADR-0001).
//!
//! One thread owns the only write connection. Everything else sends it messages. There
//! is no lock ordering to reason about, no poisoned handle after a panic, and exactly
//! one queue whose depth is the backpressure signal.
//!
//! # The shape, stated honestly
//!
//! The channel is not the whole interface. [`WriterHandle::flush`] is a barrier, and a
//! barrier is synchronisation — so the real shape is *one writer, asynchronous, with an
//! explicit and expensive barrier*, not an interface with no synchronisation left in
//! it. The barrier must never appear on the save path, where blocking would put the
//! index back on the keystroke path (design goal 2).
//!
//! The test that keeps this design honest: **if a message needs a reply, the channel is
//! a lie and you have a mutex with extra steps.** [`IndexOp`]'s four variants need
//! none. A fifth that did would be the signal to redesign rather than to add a return
//! channel.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rusqlite::{Connection, Transaction, TransactionBehavior};
use serat_core::{IndexCause, IndexError, IndexErrorKind, IndexOp, IndexWriter, VaultPath};

use crate::apply;
use crate::checkpoint::{Bounds, Checkpointer, WalHealth, WalObserver, WriterHook, tune_writer};
use crate::extraction::{Wake, Write};
use crate::registry::{self, Registry, Step};
use crate::schema::{self, sqlite};
use crate::set_aside::{self, Stored};

/// How many operations may wait for the writer.
///
/// Bounded, so a producer that outruns the writer is refused rather than allowed to
/// grow memory without limit. Refusal is [`IndexError::QueueFull`], which is
/// backpressure and not a fault.
pub const DEFAULT_QUEUE_DEPTH: usize = 4_096;

/// How many operations one transaction may carry.
///
/// A transaction per note would fsync per note; one transaction for everything would
/// hold a write lock for the length of a rebuild and lose all of it on a crash.
///
/// Batching is one of the tunables, and the obvious one. It was **not** what made the
/// writer dominate at P0 — that was SQL text being re-prepared inside per-row loops
/// (F-324), which no batch size would have reached. If the writer dominates again,
/// probe inside `commit()` before reaching for this number: *which phase* and *which
/// line* are different questions. (Open design question 1 is answered, not open; see
/// architecture §2.2.)
pub const BATCH_SIZE: usize = 512;

/// Rerun `ANALYZE` when a batch touched more than this share of the notes table.
///
/// Architecture §4.3: without statistics the planner prefers `ix_notes_kind`, which
/// matches nearly every row, over `ix_notes_type`, and every typed query degrades into
/// a full scan.
const ANALYZE_FRACTION: f64 = 0.05;

enum Command {
    Apply(Box<IndexOp>),
    /// Drain everything queued before this, then answer.
    Flush(SyncSender<Result<(), IndexError>>),
    /// Run ANALYZE now, regardless of what the batch counter says.
    Analyze(SyncSender<Result<(), IndexError>>),
    /// Mark the index ready and record the vault it was built from.
    MarkReady(String, i64, SyncSender<Result<(), IndexError>>),
    /// Record that a catch-up that began at this wall-clock time (ms) has completed.
    CaughtUp(i64, SyncSender<Result<(), IndexError>>),
    /// Capture and drop the blocks_fts triggers and ix_links_unresolved before a bulk
    /// load (F-373).
    BeginBulkLoad(SyncSender<Result<Vec<String>, IndexError>>),
    /// Rebuild the FTS index in one pass and restore what BeginBulkLoad dropped.
    EndBulkLoad(Vec<String>, SyncSender<Result<(), IndexError>>),
    /// Resolve every link whose target is now present.
    ResolveLinks(SyncSender<Result<usize, IndexError>>),
    /// One transaction for the extraction queue (ADR-0024 decision 4), after anything
    /// in hand. Answers whether the row was still the one it was made for.
    Extraction(Box<Write>, SyncSender<Result<Written, IndexError>>),
    /// Wake the extraction queue after each commit that may have left a row `pending`.
    WatchAssets(Arc<Wake>),
    /// Commit anything in hand, then have the next open rebuild the index: the close
    /// of one known to be damaged (#423).
    CloseDistrusted(SyncSender<Result<(), IndexError>>),
    /// Commit anything in hand, checkpoint, and mark the index as cleanly closed.
    CloseClean(SyncSender<Result<bool, IndexError>>),
    /// Apply anything in hand and end the loop.
    ///
    /// An explicit message rather than relying on every sender being dropped: handles
    /// are cloneable, so "the channel closed" means "the last clone went", and a
    /// caller holding one while asking the actor to stop would wait forever. That is
    /// not hypothetical — the rebuild holds a handle for the whole run and shuts the
    /// actor down at the end of it.
    Stop,
}

/// What one committed batch touched, as the writer already had it in hand.
///
/// Built after `COMMIT` returned, only when a [`CommitObserver`] is installed, and from
/// the batch's own ops: no extra read, no extra statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommittedBatch {
    /// How many [`IndexOp`]s the transaction carried. Never zero.
    pub ops: usize,
    /// Every path the batch named, in op order: an op's own path, and for a rename the
    /// path it left as well as the one it reached. Not deduplicated.
    pub paths: Vec<serat_core::VaultPath>,
}

/// Called by the writer after each non-bulk batch has committed (ADR-0020 decision 3).
///
/// Called once per committed batch that applied at least one [`IndexOp`], once when
/// a type has been re-coerced (naming its type note), and once when an asset's
/// extraction state changes (naming the asset), outside a
/// `begin_bulk_load` .. `end_bulk_load` bracket, **after** SQLite's `COMMIT` returned,
/// so a read connection opened inside the call sees the batch. Never called for a
/// barrier-only turn, a bulk-load batch or a batch that failed and was left in hand
/// (it reports when a later commit succeeds with it).
///
/// It runs **on the writer thread** and the writer holds no lock while it runs. The
/// writer is stalled for as long as it takes, and a call that waits on the writer
/// deadlocks it, so an observer must be quick and must never call
/// [`WriterHandle::flush`], `close`, [`WriterHandle::close_clean`],
/// [`WriterHandle::submit_blocking`] or anything else that waits on this writer, nor
/// take a lock that a thread waiting on the writer may hold. A panic in the observer
/// is caught and discarded: the writer outlives it.
///
/// One late case: if `COMMIT` succeeds but restoring `synchronous` after a clean close
/// then fails, the batch stays in hand, is applied again by the next commit and is
/// reported then, late and not lost.
///
/// Installed once, on [`ActorOptions`], and carried by `IndexHandle` so that the actor a
/// runtime rebuild starts reports to the same observer.
#[derive(Clone)]
pub struct CommitObserver(Arc<dyn Fn(CommittedBatch) + Send + Sync>);

impl CommitObserver {
    /// Wrap a callback.
    #[must_use]
    pub fn new(f: impl Fn(CommittedBatch) + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }
}

impl std::fmt::Debug for CommitObserver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CommitObserver(..)")
    }
}

fn report(observer: &CommitObserver, pending: &[IndexOp]) {
    let mut paths = Vec::with_capacity(pending.len());
    for op in pending {
        if let IndexOp::Rename { from, .. } = op {
            paths.push(from.clone());
        }
        paths.push(op.path().clone());
    }
    let batch = CommittedBatch {
        ops: pending.len(),
        paths,
    };
    announce(observer, batch);
}

fn announce(observer: &CommitObserver, batch: CommittedBatch) {
    // The writer must survive its observer (ADR-0001: no poisoned writer).
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (observer.0)(batch)));
}

/// What the writer thread consults on each commit.
#[derive(Debug, Default)]
struct CommitHooks {
    observer: Option<CommitObserver>,
    gate: CommitGate,
}

/// Holds a batch between its statements and its `COMMIT`, for tests (task #175).
///
/// Behind the `test-hooks` feature (and `cfg(test)`) it can hold; otherwise it is an
/// inert (a shared allocation holding nothing) and the writer's call into it does
/// nothing. Every actor has one
/// ([`IndexActor::commit_gate`]); a handle produced by a runtime rebuild has its own,
/// so fetch it again after one.
#[derive(Debug, Clone, Default)]
pub struct CommitGate(
    #[cfg_attr(not(any(test, feature = "test-hooks")), allow(dead_code))] Arc<GateState>,
);

#[derive(Debug, Default)]
struct GateState {
    #[cfg(any(test, feature = "test-hooks"))]
    state: std::sync::Mutex<GateFlags>,
    #[cfg(any(test, feature = "test-hooks"))]
    changed: std::sync::Condvar,
}

#[cfg(any(test, feature = "test-hooks"))]
#[derive(Debug, Default)]
struct GateFlags {
    held: bool,
    reached: bool,
}

/// While alive, the next commit that gets as far as its `COMMIT` waits there.
#[cfg(any(test, feature = "test-hooks"))]
#[derive(Debug)]
pub struct CommitHold(Arc<GateState>);

#[cfg(any(test, feature = "test-hooks"))]
impl CommitGate {
    /// Hold the next batch between its last statement and its `COMMIT` until the returned
    /// guard is dropped. The transaction stays open meanwhile, so other connections see
    /// the pre-batch state, which is what makes "nothing announced before the commit"
    /// provable without a race.
    ///
    /// While a hold is outstanding the writer cannot finish: `close`, `shutdown` and
    /// dropping the actor all block until the hold is dropped, so drop it first.
    #[must_use]
    pub fn hold(&self) -> CommitHold {
        let mut flags = lock(&self.0.state);
        flags.held = true;
        flags.reached = false;
        CommitHold(Arc::clone(&self.0))
    }
}

#[cfg(any(test, feature = "test-hooks"))]
impl CommitHold {
    /// Block until the writer is parked at the hold, or `timeout` passes. Returns
    /// whether it is parked.
    #[must_use]
    pub fn wait_reached(&self, timeout: std::time::Duration) -> bool {
        let flags = lock(&self.0.state);
        let (flags, _) = self
            .0
            .changed
            .wait_timeout_while(flags, timeout, |flags| !flags.reached)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        flags.reached
    }
}

#[cfg(any(test, feature = "test-hooks"))]
impl Drop for CommitHold {
    fn drop(&mut self) {
        lock(&self.0.state).held = false;
        self.0.changed.notify_all();
    }
}

#[cfg(any(test, feature = "test-hooks"))]
fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl CommitGate {
    /// Writer thread: park here while a hold is in force.
    fn wait_before_commit(&self) {
        #[cfg(any(test, feature = "test-hooks"))]
        {
            let mut flags = lock(&self.0.state);
            if !flags.held {
                return;
            }
            flags.reached = true;
            self.0.changed.notify_all();
            while flags.held {
                flags = self
                    .0
                    .changed
                    .wait(flags)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        }
    }
}

/// What is wrong with one writer, in a value any thread can read without SQLite
/// (architecture 3.1.2, rule 6). One for each writer; the writer thread writes it.
#[derive(Debug, Default)]
pub struct WriterStatus {
    holding: AtomicBool,
    refused_saves: AtomicU64,
    /// Batches and extraction writes committed, for the queue's counting.
    commits: AtomicU64,
    damaged: AtomicBool,
    /// Which of `troubles` are set, so that clearing one that is not takes no lock.
    set: AtomicU8,
    troubles: Mutex<Troubles>,
    /// What the held batch's last try answered.
    held: Mutex<Option<IndexError>>,
    /// The notes of which not even the row by name could be stored, until a later
    /// operation for each is committed (rule 2 of #423). Written by the writer thread;
    /// the `Reconciler` reads it, and sends an operation for each that a round covers.
    unstored: Mutex<BTreeSet<VaultPath>>,
}

/// The failures that have not been followed by a success of their own kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Troubles {
    /// A batch could not be committed and is held.
    pub batch: Option<Trouble>,
    /// A re-coercion met a lock or a store that cannot be used.
    pub recoercion: Option<Trouble>,
    /// A write of the extraction queue's did.
    pub extraction: Option<Trouble>,
    /// An operation was set aside and not even the row by name could be stored, so the
    /// note is in no list (rule 2). The cause is `Other`.
    pub unstored: Option<Trouble>,
}

/// What became of one of the extraction queue's writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Written {
    /// Committed. Whether the row was still the one the write was made for.
    Done(bool),
    /// Not written, for a reason that says nothing certain about what was to be: the
    /// batch the writer holds could not be committed (`None`, #430), or the write
    /// itself met a lock or a store that cannot be used (#423).
    NotNow(Option<IndexCause>),
}

/// One of [`Troubles`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trouble {
    /// The first failure.
    pub since: Instant,
    /// The latest failure's.
    pub cause: IndexCause,
}

impl WriterStatus {
    /// Whether the writer holds a batch it has not been able to commit (#423). While
    /// it does, [`IndexWriter::submit`] refuses, and a caller with work of its own
    /// should wait: the writer goes on trying, at most 5 s apart.
    #[must_use]
    pub fn holding(&self) -> bool {
        self.holding.load(Ordering::SeqCst)
    }

    /// How many submits were refused because of that. It only grows.
    #[must_use]
    pub fn refused_saves(&self) -> u64 {
        self.refused_saves.load(Ordering::SeqCst)
    }

    /// Whether the writer has met damage.
    #[must_use]
    pub fn damaged(&self) -> bool {
        self.damaged.load(Ordering::SeqCst)
    }

    /// The paths of the notes that are in no list, as the writer has them now.
    pub(crate) fn unstored(&self) -> BTreeSet<VaultPath> {
        self.unstored
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Of those, the ones a round over `paths` covers: each path itself and what is
    /// beneath it. The lock is held for these lookups, not for a copy of the list.
    pub(crate) fn unstored_at(&self, paths: &[VaultPath]) -> BTreeSet<String> {
        let unstored = self.unstored.lock().unwrap_or_else(PoisonError::into_inner);
        let mut covered = BTreeSet::new();
        for path in paths {
            // What starts with the path's text stands together, from the path on; a
            // sibling such as `a.md` for `a` is among it.
            let starting = unstored
                .range(path.clone()..)
                .map_while(|listed| Some((listed, listed.as_str().strip_prefix(path.as_str())?)));
            covered.extend(
                starting
                    .filter(|(_, rest)| rest.is_empty() || rest.starts_with('/'))
                    .map(|(listed, _)| listed.as_str().to_owned()),
            );
        }
        covered
    }

    /// What has failed and not yet succeeded again.
    #[must_use]
    pub fn troubles(&self) -> Troubles {
        *self.troubles.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn commits(&self) -> u64 {
        self.commits.load(Ordering::SeqCst)
    }

    fn committed(&self) {
        self.commits.fetch_add(1, Ordering::SeqCst);
    }

    /// A failure the queue counts against its file: search is not behind then.
    pub(crate) fn file_at_fault(&self) {
        self.trouble(Which::Extraction, None);
    }

    /// Note damage, wherever the writer meets it.
    fn met<T>(&self, result: &Result<T, IndexError>) {
        if let Err(error) = result
            && error.kind() == IndexErrorKind::Damaged
        {
            self.damaged.store(true, Ordering::SeqCst);
        }
    }

    /// `failed`: start the trouble of `which`, or keep its start and take this cause.
    /// `None`: it is over.
    fn trouble(&self, which: Which, failed: Option<IndexCause>) {
        let bit = 1 << which as u8;
        if failed.is_none() && self.set.load(Ordering::SeqCst) & bit == 0 {
            return;
        }
        let mut troubles = self.troubles.lock().unwrap_or_else(PoisonError::into_inner);
        let slot = match which {
            Which::Batch => &mut troubles.batch,
            Which::Recoercion => &mut troubles.recoercion,
            Which::Extraction => &mut troubles.extraction,
            Which::Unstored => &mut troubles.unstored,
        };
        *slot = failed.map(|cause| Trouble {
            since: slot.map_or_else(Instant::now, |trouble| trouble.since),
            cause,
        });
        if failed.is_some() {
            self.set.fetch_or(bit, Ordering::SeqCst);
        } else {
            self.set.fetch_and(!bit, Ordering::SeqCst);
        }
    }
}

fn lock_held(status: &WriterStatus) -> std::sync::MutexGuard<'_, Option<IndexError>> {
    status.held.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One of the slots of [`Troubles`].
#[derive(Debug, Clone, Copy)]
enum Which {
    Batch,
    Recoercion,
    Extraction,
    Unstored,
}

/// A handle to the writer. Cloneable, shareable, cheap.
#[derive(Debug, Clone)]
pub struct WriterHandle {
    tx: SyncSender<Command>,
    status: Arc<WriterStatus>,
}

impl IndexWriter for WriterHandle {
    fn submit(&self, op: IndexOp) -> Result<(), IndexError> {
        if self.holding() {
            self.status.refused_saves.fetch_add(1, Ordering::SeqCst);
            return Err(IndexError::Holding);
        }
        self.tx
            .try_send(Command::Apply(Box::new(op)))
            .map_err(|err| match err {
                TrySendError::Full(_) => IndexError::QueueFull {
                    depth: DEFAULT_QUEUE_DEPTH,
                },
                TrySendError::Disconnected(_) => IndexError::WriterStopped,
            })
    }

    fn flush(&self) -> Result<(), IndexError> {
        self.round_trip(Command::Flush)
    }
}

impl WriterHandle {
    /// Queue the writer's stop behind what is queued, without waiting: a close that
    /// lands in the middle of a producer's work.
    #[cfg(test)]
    pub(crate) fn queue_stop(&self) {
        assert!(self.tx.try_send(Command::Stop).is_ok());
    }

    /// What the held batch failed with, without trying it again.
    pub(crate) fn held_error(&self) -> IndexError {
        lock_held(&self.status)
            .clone()
            .unwrap_or(IndexError::Holding)
    }

    /// [`WriterStatus::holding`].
    #[must_use]
    pub fn holding(&self) -> bool {
        self.status.holding()
    }

    /// What is wrong with this writer, if anything.
    #[must_use]
    pub fn status(&self) -> Arc<WriterStatus> {
        Arc::clone(&self.status)
    }

    /// Send a command that carries a reply channel and wait for its answer.
    fn round_trip(
        &self,
        make: impl FnOnce(SyncSender<Result<(), IndexError>>) -> Command,
    ) -> Result<(), IndexError> {
        let (reply, answer) = sync_channel(1);
        self.tx
            .send(make(reply))
            .map_err(|_| IndexError::WriterStopped)?;
        answer.recv().map_err(|_| IndexError::WriterStopped)?
    }

    /// Queue an operation, waiting if the queue is full.
    ///
    /// The counterpart to [`IndexWriter::submit`], which refuses instead. Refusing is
    /// right on the watcher path, where a dropped path is rediscovered by a rescan.
    /// It is wrong during a rebuild, where nothing will ever mention this file again
    /// and dropping it means quietly indexing part of the vault. It is not on the
    /// trait because that would offer every caller a way to block, and the save path
    /// must never take it (design goal 2).
    ///
    /// # Errors
    ///
    /// [`IndexError::WriterStopped`] if the writer has gone.
    pub fn submit_blocking(&self, op: IndexOp) -> Result<(), IndexError> {
        self.tx
            .send(Command::Apply(Box::new(op)))
            .map_err(|_| IndexError::WriterStopped)
    }

    /// Drop the `blocks_fts` triggers and `ix_links_unresolved`, returning their
    /// definitions.
    ///
    /// Step 2 of the rebuild sequence in `schema/001_init.sql`. The definitions come
    /// out of `sqlite_master` rather than from a second copy of the DDL, so what is
    /// restored is identical to what was delivered by construction rather than by a
    /// test that has to catch a stale copy.
    ///
    /// Loading through the triggers costs about 6x at 26,000 blocks: 2.1 s live against
    /// 0.32 s dropped-and-rebuilt, reproduced independently at 5.8x. The search index
    /// is identical either way, which is what makes the faster shape a free choice
    /// rather than a trade.
    ///
    /// `ix_links_unresolved` is the same trade for a different reason (F-373, task
    /// #82): it is a per-row obligation SQLite discharges on every insert into
    /// `links`, and no branch inside `apply::apply` can decline it. Measured at
    /// 11.5 s of a 20k rebuild's writer time.
    ///
    /// # Errors
    ///
    /// [`IndexError::WriterStopped`], or whatever SQLite says.
    pub fn begin_bulk_load(&self) -> Result<Vec<String>, IndexError> {
        let (reply, answer) = sync_channel(1);
        self.tx
            .send(Command::BeginBulkLoad(reply))
            .map_err(|_| IndexError::WriterStopped)?;
        answer.recv().map_err(|_| IndexError::WriterStopped)?
    }

    /// Rebuild the FTS index in one pass and put back everything
    /// [`WriterHandle::begin_bulk_load`] dropped.
    ///
    /// # Errors
    ///
    /// As [`WriterHandle::begin_bulk_load`]. A failure here leaves the index without
    /// its triggers and `ix_links_unresolved`, which is why the caller must not mark
    /// it ready.
    pub fn end_bulk_load(&self, triggers: Vec<String>) -> Result<(), IndexError> {
        self.round_trip(|reply| Command::EndBulkLoad(triggers, reply))
    }

    /// Point every link at the note it names, where that note now exists.
    ///
    /// Necessarily a second pass: a link can name a note that has not been inserted
    /// yet, and `links.dst_note` is a foreign key. Returns how many resolved.
    ///
    /// # Errors
    ///
    /// As [`WriterHandle::begin_bulk_load`].
    pub fn resolve_links(&self) -> Result<usize, IndexError> {
        let (reply, answer) = sync_channel(1);
        self.tx
            .send(Command::ResolveLinks(reply))
            .map_err(|_| IndexError::WriterStopped)?;
        answer.recv().map_err(|_| IndexError::WriterStopped)?
    }

    /// End the session: apply everything queued, checkpoint the WAL into the database
    /// file and, only if that completed, durably set `index_meta.clean_close`. Returns
    /// whether it was set; `false` (a reader pinned the WAL) means the next open will
    /// treat this shutdown as unclean, which costs a little work and loses nothing.
    ///
    /// A barrier, called once per session at close, never on the save path.
    ///
    /// # Errors
    ///
    /// [`IndexError::WriterStopped`], or whatever SQLite says.
    pub fn close_clean(&self) -> Result<bool, IndexError> {
        let (reply, answer) = sync_channel(1);
        self.tx
            .send(Command::CloseClean(reply))
            .map_err(|_| IndexError::WriterStopped)?;
        answer.recv().map_err(|_| IndexError::WriterStopped)?
    }

    /// End the session of an index known to be damaged: apply what is queued, if it
    /// can be, and have the next open rebuild. Waits for a lock only as a close does.
    ///
    /// # Errors
    ///
    /// Whatever kept the mark from being written. The next open then checks the index
    /// as after any close without the clean-close marker.
    pub(crate) fn close_distrusted(&self) -> Result<(), IndexError> {
        self.round_trip(Command::CloseDistrusted)
    }

    /// Make one of the extraction queue's writes and wait for its commit.
    pub(crate) fn write_extraction(&self, write: Write) -> Result<Written, IndexError> {
        let (reply, answer) = sync_channel(1);
        self.tx
            .send(Command::Extraction(Box::new(write), reply))
            .map_err(|_| IndexError::WriterStopped)?;
        answer.recv().map_err(|_| IndexError::WriterStopped)?
    }

    /// Have `wake` told of new assets.
    pub(crate) fn watch_assets(&self, wake: Arc<Wake>) -> Result<(), IndexError> {
        self.tx
            .send(Command::WatchAssets(wake))
            .map_err(|_| IndexError::WriterStopped)
    }

    /// Run `ANALYZE` and wait for it.
    ///
    /// # Errors
    ///
    /// [`IndexError::WriterStopped`] if the writer is gone; whatever SQLite says
    /// otherwise.
    pub fn analyze(&self) -> Result<(), IndexError> {
        self.round_trip(Command::Analyze)
    }

    /// Mark the index usable, after a rebuild has committed everything. Also sets
    /// `clean_close`: a finished rebuild owes nothing, and the connection's close
    /// checkpoints it.
    ///
    /// # Errors
    ///
    /// As [`WriterHandle::analyze`].
    pub fn mark_ready(&self, vault_root: &str, caught_up_from_ms: i64) -> Result<(), IndexError> {
        self.round_trip(|reply| Command::MarkReady(vault_root.to_owned(), caught_up_from_ms, reply))
    }

    /// Commit everything queued, then record `index_meta.caught_up_from_ms`: the one
    /// UPDATE that ends a catch-up that ran to completion (task #66). Call it only
    /// then; a catch-up that did not finish must not advance the window.
    ///
    /// # Errors
    ///
    /// As [`WriterHandle::analyze`].
    #[doc(hidden)]
    pub fn set_caught_up_from(&self, started_at_ms: i64) -> Result<(), IndexError> {
        self.round_trip(|reply| Command::CaughtUp(started_at_ms, reply))
    }
}

/// The writer thread and the connection it owns.
#[derive(Debug)]
pub struct IndexActor {
    handle: WriterHandle,
    join: Option<JoinHandle<()>>,
    // Read back only by tests, through `fault_injector()`. Kept as a real field
    // rather than a `#[cfg(test)]` one: it is the same `FaultInjector` `commit`
    // consults on every run in every build, not a test-only shim, so a production
    // build genuinely never reads it back -- only ever hands a clone to the writer
    // thread at construction. The allow is for that write-only shape, not for
    // sloppiness.
    #[cfg_attr(not(test), allow(dead_code))]
    fault: FaultInjector,
    /// The WAL checkpointer (task #56), stopped after the writer. `None` for an
    /// in-memory database, or when its connection could not be opened, in which case
    /// SQLite's own auto-checkpoint stays on.
    pub(crate) checkpointer: Option<Checkpointer>,
    health: Arc<WalHealth>,
    #[cfg_attr(not(any(test, feature = "test-hooks")), allow(dead_code))]
    gate: CommitGate,
}

/// How an [`IndexActor`] is started, beyond its connection and queue depth.
#[derive(Debug, Clone)]
pub struct ActorOptions {
    /// How many operations may wait for the writer.
    pub capacity: usize,
    /// Whether to start the checkpointer and turn the writer's auto-checkpoint off.
    /// Off only for `p1-save-tail`'s diagnostic runs of the old behaviour.
    pub checkpointer: bool,
    /// The checkpointer's thresholds; the ruled values unless a test shrinks them.
    pub bounds: Bounds,
    /// Called from the writer's WAL hook with each commit's frame count. For the
    /// benchmarks. When the checkpointer is off this *replaces* SQLite's auto-checkpoint,
    /// so the observer is responsible for any checkpoint it wants.
    pub wal_observer: Option<WalObserver>,
    /// Called after each committed non-bulk batch (ADR-0020 decision 3). Default none.
    pub commit_observer: Option<CommitObserver>,
}

impl Default for ActorOptions {
    fn default() -> Self {
        Self {
            capacity: DEFAULT_QUEUE_DEPTH,
            checkpointer: true,
            bounds: Bounds::default(),
            wal_observer: None,
            commit_observer: None,
        }
    }
}

impl IndexActor {
    /// Open (or create) the index at `path` and start the writer.
    ///
    /// # Errors
    ///
    /// [`IndexError::Sqlite`] if the database cannot be opened or bootstrapped.
    pub fn open(path: &Path) -> Result<Self, IndexError> {
        let conn = schema::open(path)?;
        schema::bootstrap_if_empty(&conn)?;
        Ok(Self::with_connection(conn))
    }

    /// Start a writer over an already-open connection.
    #[must_use]
    pub fn with_connection(conn: Connection) -> Self {
        Self::with_capacity(conn, DEFAULT_QUEUE_DEPTH)
    }

    /// Start a writer whose queue holds at most `capacity` operations.
    ///
    /// Exists because the default depth makes the refusal path unreachable in a test:
    /// a test that submits fewer operations than the queue holds never fills it, so it
    /// cannot tell a blocking producer from a dropping one. That is how the first
    /// version of this crate's own regression test failed to catch the bug it was
    /// written for (F-19, F-35).
    ///
    /// # Panics
    ///
    /// Panics if `capacity` is zero.
    #[must_use]
    pub fn with_capacity(conn: Connection, capacity: usize) -> Self {
        Self::with_options(
            conn,
            ActorOptions {
                capacity,
                ..ActorOptions::default()
            },
        )
    }

    /// As [`IndexActor::with_capacity`], with the checkpointer's switches and thresholds.
    ///
    /// Sets the writer's pragmas (task #56, §2.2, §3.1.1): `journal_size_limit` 16 MiB,
    /// `cache_size` 16 MiB, and, when the checkpointer starts, `wal_autocheckpoint = 0`,
    /// because the checkpointer is what checkpoints now.
    ///
    /// # Panics
    ///
    /// Panics if `options.capacity` is zero.
    #[must_use]
    pub fn with_options(mut conn: Connection, options: ActorOptions) -> Self {
        assert!(
            options.capacity > 0,
            "a writer queue with no capacity accepts nothing"
        );
        let (tx, rx) = sync_channel(options.capacity);
        let fault = FaultInjector::default();
        let actor_fault = fault.clone();
        let health = Arc::new(WalHealth::default());

        let db_path = conn
            .path()
            .filter(|path| !path.is_empty() && *path != ":memory:")
            .map(std::path::PathBuf::from);
        let checkpointer = match (&db_path, options.checkpointer) {
            (Some(path), true) => Checkpointer::start(path, options.bounds, Arc::clone(&health)),
            _ => None,
        };
        // The pragma installs SQLite's hook as NULL, so it is set before the writer
        // thread installs the checkpointer's hook. Pragma failures degrade rather than
        // panic: a writer that kept SQLite's own auto-checkpoint is slower on the hub
        // save, and is still correct.
        let autocheckpoint_off = tune_writer(&conn, checkpointer.is_some());
        let hook = match (&checkpointer, options.wal_observer) {
            (Some(checkpointer), observer) if autocheckpoint_off => {
                Some(checkpointer.writer_hook(observer))
            }
            (Some(_), _) => None,
            (None, Some(observer)) => Some(WriterHook::observer_only(observer)),
            (None, None) => None,
        };
        let hook_health = Arc::clone(&health);
        let gate = CommitGate::default();
        let hooks = CommitHooks {
            observer: options.commit_observer,
            gate: gate.clone(),
        };
        let busy_health = Arc::clone(&health);
        let status = Arc::new(WriterStatus::default());
        let session_status = Arc::clone(&status);
        let join = std::thread::Builder::new()
            .name("serat-index-writer".to_owned())
            .spawn(move || {
                if let Some(hook) = hook {
                    hook.install(&mut conn, &hook_health);
                }
                run(
                    conn,
                    &rx,
                    &actor_fault,
                    &hooks,
                    &busy_health,
                    Arc::clone(&session_status),
                );
                // Nothing is held by a writer that has stopped: with its end of the
                // channel closed first, a submit is told that it has.
                drop(rx);
                session_status.holding.store(false, Ordering::SeqCst);
                session_status.trouble(Which::Batch, None);
            })
            .expect("spawn the index writer");

        Self {
            handle: WriterHandle { tx, status },
            join: Some(join),
            fault,
            checkpointer,
            health,
            gate,
        }
    }

    /// The seam that holds a batch before its `COMMIT`, for tests.
    #[cfg(any(test, feature = "test-hooks"))]
    #[must_use]
    pub fn commit_gate(&self) -> CommitGate {
        self.gate.clone()
    }

    /// What the checkpointer knows: the pinned-WAL fact and its counters. Safe to read
    /// from any thread; touches no connection.
    #[must_use]
    pub fn wal_health(&self) -> Arc<WalHealth> {
        Arc::clone(&self.health)
    }

    /// A handle to make this actor's *next* commit fail once, for tests.
    ///
    /// Scoped to this one actor (task #28). The seam used to be a single
    /// process-wide static, which raced every other test in the same binary that
    /// also drove a commit: cargo runs a crate's unit tests concurrently by
    /// default, so a test elsewhere with its own `IndexActor` could reach
    /// `commit` first and consume the flag this test had just set, before this
    /// actor's own writer thread ever saw it. Reproduced once in some runs and
    /// not others, which is exactly the shape a shared global produces and a
    /// per-instance one cannot. Owned by the actor instead, so setting it can
    /// only ever race *this* actor's own writer thread — the ordering the test
    /// is actually trying to prove.
    ///
    /// Not itself `#[cfg(test)]`: `pub(crate)` already keeps it out of every
    /// other crate, and its seams ([`FaultInjector::fail_until_a_flush_fails`],
    /// [`FaultInjector::fail_every_commit`], [`FaultInjector::hold`]) — the only
    /// methods that can make it do anything — are the part gated to tests and
    /// `test-hooks`. A production
    /// build has no caller for this one, which is the same write-only shape as
    /// the field it reads; see the `allow` there.
    #[cfg_attr(not(any(test, feature = "test-hooks")), allow(dead_code))]
    pub(crate) fn fault_injector(&self) -> FaultInjector {
        self.fault.clone()
    }

    /// A handle to send work on.
    #[must_use]
    pub fn handle(&self) -> WriterHandle {
        self.handle.clone()
    }

    /// Drain the queue and stop the thread.
    ///
    /// # Errors
    ///
    /// [`IndexError::WriterStopped`] if it had already died.
    pub fn shutdown(mut self) -> Result<(), IndexError> {
        self.handle.flush()?;
        self.stop();
        Ok(())
    }

    /// Stop the checkpointer thread and wait for it. `IndexHandle::close` calls this
    /// before `CloseClean`; idempotent.
    pub(crate) fn stop_checkpointer(&mut self) {
        if let Some(mut checkpointer) = self.checkpointer.take() {
            checkpointer.stop();
        }
    }

    fn stop(&mut self) {
        // Send Stop rather than dropping the sender. Handles are clones, so the
        // channel only closes when the last one goes, and a caller that still holds
        // one while shutting the actor down would block here for ever.
        let _ = self.handle.tx.send(Command::Stop);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        // After the writer, so its last commit's signal is not sent into a stopped
        // thread. The checkpointer is stopped on vault close, not left to the process.
        if let Some(mut checkpointer) = self.checkpointer.take() {
            checkpointer.stop();
        }
    }
}

impl Drop for IndexActor {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The writer loop.
///
/// Collects up to [`BATCH_SIZE`] operations, applies them in one transaction, and
/// answers any barrier that arrives. A batch ends when the queue is empty, the batch
/// is full, or a command needs an answer — so a quiet vault commits immediately and a
/// rebuild commits in batches.
fn run(
    conn: Connection,
    rx: &Receiver<Command>,
    fault: &FaultInjector,
    hooks: &CommitHooks,
    health: &Arc<WalHealth>,
    status: Arc<WriterStatus>,
) {
    let mut pending: Vec<IndexOp> = Vec::with_capacity(BATCH_SIZE);
    let mut session = Session {
        stale: true,
        status,
        ..Session::default()
    };
    // Whether the blocks_fts triggers are currently off, which is the writer's only
    // signal that it is inside a rebuild rather than serving saves. Set by
    // BeginBulkLoad and cleared by EndBulkLoad, so a writer that never sees either --
    // the incremental path -- keeps the opportunistic ANALYZE it was designed for.
    let mut bulk_load = false;
    // A command taken off the channel while draining a batch that cannot be folded
    // into it. Held here rather than pushed back, because a channel has no way to
    // un-receive and dropping it would lose a caller's barrier.
    let mut deferred: Option<Command> = None;

    loop {
        // Between commands, one re-coercion transaction at a time, so a save waits
        // for at most the one in progress (ADR-0021 Amendment 1 §4).
        let waiting = match deferred.take() {
            Some(command) => Some(command),
            // With no command to prompt it, the writer's own work: a failed batch
            // first, then a re-coercion.
            None => {
                let batch = session.commit_retry.map(|(at, _)| at);
                let recoercion = (session.stale && !session.closed && !bulk_load)
                    .then(|| session.retry_at.unwrap_or_else(Instant::now));
                match batch.or(recoercion) {
                    Some(at) => {
                        match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                            Ok(command) => Some(command),
                            Err(RecvTimeoutError::Disconnected) => None,
                            Err(RecvTimeoutError::Timeout) => {
                                let _busy = health.writer_turn_guard();
                                if batch.is_some() {
                                    // Nobody waits for it: it stays pending if it fails.
                                    fault.set_answering(false);
                                    let _ = retry_commit(
                                        &conn,
                                        &mut pending,
                                        &mut session,
                                        bulk_load,
                                        fault,
                                        hooks,
                                    );
                                } else {
                                    recoercion_turn(&conn, &mut session, fault, hooks);
                                }
                                continue;
                            }
                        }
                    }
                    None => None,
                }
            }
        };
        let next = match waiting {
            Some(command) => command,
            None => match rx.recv() {
                Ok(command) => command,
                // Every sender dropped: apply whatever is in hand and stop. Discarding
                // a queued change at shutdown would leave the index disagreeing with
                // the disk.
                Err(_) => {
                    // (No busy guard here: the final commit after every sender dropped
                    // runs outside a turn, and the checkpointer is stopping anyway.)
                    // Nobody is waiting on this commit, whatever the last turn's
                    // `continue` arm left `answering` as.
                    fault.set_answering(false);
                    let _ =
                        closing_commit(&conn, &mut pending, &mut session, bulk_load, fault, hooks);
                    return;
                }
            },
        };

        // Work in flight until this turn's commit and reply are done (task #183): an idle
        // WAL checkpoint does not start inside it.
        let _busy = health.writer_turn_guard();
        fault.wait_if_held();
        // Every command but an `Apply` has a caller waiting on a reply, including the
        // ones that commit in their own arm and `continue` (resolve, bulk load, close).
        fault.set_answering(!matches!(next, Command::Apply(_)));

        let mut barrier: Option<(SyncSender<Result<(), IndexError>>, Barrier)> = None;
        match next {
            Command::Apply(op) => pending.push(*op),
            Command::Flush(reply) => barrier = Some((reply, Barrier::None)),
            Command::Analyze(reply) => barrier = Some((reply, Barrier::Analyze)),
            Command::MarkReady(root, from, reply) => {
                barrier = Some((reply, Barrier::MarkReady(root, from)));
            }
            Command::CaughtUp(from, reply) => barrier = Some((reply, Barrier::CaughtUp(from))),
            // These three answer with something other than `()`, so they are handled
            // here and not through the Barrier path. Each drains the batch first, and
            // only one of the three drains is load-bearing — which is worth naming,
            // because the version of this comment that claimed all three were guarding
            // the same hazard was wrong.
            //
            // ResolveLinks is the one. Link rows still pending when the resolve pass
            // runs stay unresolved, and there is no second pass to catch them.
            //
            // The other two repair themselves, from opposite ends. Without the drain,
            // BeginBulkLoad lets pending rows commit after the triggers come off, so
            // their FTS rows are missing — and then end_bulk_load issues 'rebuild',
            // which regenerates the whole index from `blocks` and restores exactly
            // those rows. EndBulkLoad without the drain lets them commit after the
            // triggers are back, so the triggers create their FTS rows correctly.
            // They become load-bearing the moment the sequence changes: if 'rebuild'
            // moves, or the triggers are restored later, neither repair happens.
            //
            // On the success path none of the three is entered with work in hand at
            // all: every iteration of this loop ends in a commit, and these arms are
            // reached either as an iteration's first command or from `deferred`. The
            // route that does reach them is a failed commit — `commit` clears `pending`
            // at its end, so an error before that returns through `?` with the batch
            // still held, which is the IndexFault case §3.4 exists for.
            //
            // An earlier version asserted that could not happen. The assertion was
            // false on exactly that route and panicked the writer in every debug build,
            // at the moment the index was already in trouble. An assertion is a claim
            // about all paths; a test claims less and is therefore safe to get partly
            // wrong. FaultInjector is the seam that makes the real route testable.
            Command::BeginBulkLoad(reply) => {
                let result = drain(&conn, &mut pending, &mut session, bulk_load, fault, hooks)
                    .and_then(|()| begin_bulk_load(&conn));
                // Only once the triggers are actually off. Setting it before would
                // suppress ANALYZE for a bulk load that failed to start.
                bulk_load = result.is_ok();
                session.status.met(&result);
                let _ = reply.send(result);
                continue;
            }
            Command::EndBulkLoad(triggers, reply) => {
                let result = drain(&conn, &mut pending, &mut session, bulk_load, fault, hooks)
                    .and_then(|()| end_bulk_load(&conn, &triggers))
                    .and_then(|()| coerce_after_load(&conn, &mut session));
                // Cleared either way: a failed end_bulk_load leaves the index without
                // its triggers and the caller must not mark it ready, but the writer
                // is no longer bulk loading and must not keep suppressing ANALYZE.
                bulk_load = false;
                session.status.met(&result);
                let _ = reply.send(result);
                continue;
            }
            Command::CloseDistrusted(reply) => {
                // The batch gets its one brief try; the mark is written either way.
                let _ = closing_commit(&conn, &mut pending, &mut session, bulk_load, fault, hooks);
                let result = fault
                    .take_mark()
                    .and_then(|()| schema::mark_for_rebuild(&conn));
                let _ = schema::wait_for_locks(&conn, false);
                session.status.met(&result);
                let _ = reply.send(result);
                continue;
            }
            Command::CloseClean(reply) => {
                let result =
                    closing_commit(&conn, &mut pending, &mut session, bulk_load, fault, hooks)
                        // With a gap the next opening has to read what has changed.
                        .and_then(|()| match session.gap {
                            true => Ok(false),
                            false => schema::end_session(&conn),
                        });
                // A handle clone may still send work: it waits as usual.
                let result = schema::wait_for_locks(&conn, false).and(result);
                if matches!(result, Ok(true)) {
                    session.closed = true;
                }
                session.status.met(&result);
                let _ = reply.send(result);
                continue;
            }
            // ResolveLinks, Analyze and EndBulkLoad write outside `commit()`, so they do not
            // re-open the clean marker the way a commit after a clean close does. Nothing
            // calls them after `close_clean` today; one that did would need the same latch.
            Command::ResolveLinks(reply) => {
                let result = drain(&conn, &mut pending, &mut session, bulk_load, fault, hooks)
                    .and_then(|()| resolve_links(&conn));
                session.status.met(&result);
                let _ = reply.send(result);
                continue;
            }
            // In its own transaction, never folded into a batch of notes: a failure is
            // the queue's alone.
            Command::Extraction(write, reply) => {
                let result = match drain(&conn, &mut pending, &mut session, bulk_load, fault, hooks)
                {
                    // The failure is the batch's, and `commit` has reported it.
                    Err(_) => Ok(Written::NotNow(None)),
                    Ok(()) if session.closed || bulk_load => Err(IndexError::WriterStopped),
                    Ok(()) => extraction_write(&conn, &write, &session.status, fault, hooks),
                };
                session.status.met(&result);
                let _ = reply.send(result);
                continue;
            }
            Command::WatchAssets(wake) => {
                session.assets = Some(wake);
                continue;
            }
            Command::Stop => {
                let _ = closing_commit(&conn, &mut pending, &mut session, bulk_load, fault, hooks);
                return;
            }
        }

        // Take whatever else is already waiting, so a burst becomes one transaction.
        // Past the batch size while the batch is held (#423): each further command
        // would otherwise be a try of its own, each may wait for the lock, and a close
        // behind a queue of them would wait for all.
        while barrier.is_none() && (pending.len() < BATCH_SIZE || session.commit_retry.is_some()) {
            match rx.try_recv() {
                Ok(Command::Apply(op)) => pending.push(*op),
                Ok(Command::Flush(reply)) => barrier = Some((reply, Barrier::None)),
                Ok(Command::Analyze(reply)) => barrier = Some((reply, Barrier::Analyze)),
                Ok(Command::MarkReady(root, from, reply)) => {
                    barrier = Some((reply, Barrier::MarkReady(root, from)));
                }
                Ok(Command::CaughtUp(from, reply)) => {
                    barrier = Some((reply, Barrier::CaughtUp(from)));
                }
                Ok(Command::Stop) => {
                    let _ =
                        closing_commit(&conn, &mut pending, &mut session, bulk_load, fault, hooks);
                    return;
                }
                Ok(other) => {
                    deferred = Some(other);
                    break;
                }
                Err(_) => break,
            }
        }

        // This commit waits only briefly for a lock if the batch has failed already,
        // whoever waits for it, or if nobody does and closing is what comes next:
        // closing would otherwise wait out this commit's whole timeout behind the one
        // before it.
        let briefly = session.commit_retry.is_some()
            || (barrier.is_none()
                && matches!(
                    deferred,
                    Some(Command::CloseClean(_) | Command::CloseDistrusted(_))
                ));
        fault.set_answering(barrier.is_some());
        let mut result = if briefly {
            retry_commit(&conn, &mut pending, &mut session, bulk_load, fault, hooks)
        } else {
            commit(&conn, &mut pending, &mut session, bulk_load, fault, hooks)
        };
        fault.set_answering(false);

        // A save stream must not starve the re-coercion.
        if barrier.is_none() && session.stale && !bulk_load && result.is_ok() {
            recoercion_turn(&conn, &mut session, fault, hooks);
        }

        if let Some((reply, extra)) = barrier {
            // A barrier answers for a settled index.
            while result.is_ok() && session.stale && !bulk_load {
                let Err(error) = recoercion_step(&conn, &mut session, fault, hooks) else {
                    continue;
                };
                // Whoever asked for the operations has them: the types stay marked
                // and are tried again (#423).
                if matches!(extra, Barrier::None | Barrier::CaughtUp(_)) {
                    recoercion_failed(&mut session, &error);
                    break;
                }
                result = Err(error);
            }
            if result.is_ok() {
                result = match &extra {
                    Barrier::None => Ok(()),
                    Barrier::Analyze => analyze(&conn, &mut session.since_analyze),
                    Barrier::MarkReady(root, from) => mark_ready(&conn, root, *from),
                    // The window stays where it was while there is a gap.
                    Barrier::CaughtUp(_) if session.gap => Ok(()),
                    Barrier::CaughtUp(from) => conn
                        .execute(
                            "UPDATE index_meta SET caught_up_from_ms = ?1 WHERE id = 1",
                            [from],
                        )
                        .map(|_| ())
                        .map_err(sqlite),
                };
            }
            // A receiver that has gone away means the caller stopped waiting; that is
            // their business, not a reason to stop writing.
            session.status.met(&result);
            let _ = reply.send(result);
        }
    }
}

/// Capture the `blocks_fts` trigger definitions, `ix_links_unresolved`, the four
/// foreign-key child indexes of user_version 7 (architecture §4.4, task #51) and the
/// `fields` indexes, then drop them. The foreign-key four exist only to serve the cascade on a delete; a rebuild deletes
/// nothing, so it builds them once in [`end_bulk_load`] instead of maintaining them.
///
/// F-373 (task #82): a trigger is not the only per-row obligation a bulk load cannot
/// afford. `ix_links_unresolved` is maintained by SQLite on every insert into `links`
/// regardless of what `apply::apply`'s `bulk_load` branch chooses to skip — a partial
/// index is still an index, and nothing inside `apply` can decline the write-time
/// upkeep of one that exists. Measured at 11.5 s of a 20k rebuild's writer time.
/// Dropping it here and rebuilding it once in [`end_bulk_load`] turns ~220,000
/// incremental B-tree updates into one sorted build, the same trade this function
/// already makes for `blocks_fts`'s triggers.
///
/// The four `fields` indexes (task #240) are the same trade again: FR-STR-04's inline
/// grammar more than doubled the benchmark vault's field rows, and maintaining them
/// per insert added about 2.5 s to a 20k rebuild. Nothing reads `fields` during a load.
///
/// `ix_links_tag` (task #343, ADR-0022 Amendment 5) is partial too, and nothing reads it
/// during a load.
///
/// Both come out of `sqlite_master` rather than a second copy of the DDL, so what is
/// restored is identical to what was delivered by construction rather than by a test
/// that has to catch a stale copy.
fn begin_bulk_load(conn: &Connection) -> Result<Vec<String>, IndexError> {
    let definitions: Vec<(String, String)> = {
        let mut stmt = conn
            .prepare(
                "SELECT type, sql FROM sqlite_master
                  WHERE (type = 'trigger' AND tbl_name = 'blocks')
                     OR (type = 'index' AND name IN ('ix_links_unresolved', 'ix_links_tag',
                         'ix_links_src_block', 'ix_fields_block', 'ix_tasks_block',
                         'ix_fields_note_key', 'ix_fields_key_date', 'ix_fields_key_num',
                         'ix_fields_key_text',
                         'ix_tasks_note'))
                  ORDER BY type, name",
            )
            .map_err(sqlite)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(sqlite)?;
        rows.collect::<Result<_, _>>().map_err(sqlite)?
    };

    for (kind, definition) in &definitions {
        // The name is the third whitespace-separated token of both
        // CREATE TRIGGER <name> and CREATE INDEX <name>.
        if let Some(name) = definition.split_whitespace().nth(2) {
            let drop_kind = match kind.as_str() {
                "trigger" => "TRIGGER",
                "index" => "INDEX",
                // sqlite_master's own CHECK on `type` rules out anything else; the
                // query above only ever asks for these two.
                other => {
                    return Err(IndexError::Corrupt {
                        message: format!("sqlite_master named an unexpected type: {other}"),
                    });
                }
            };
            conn.execute_batch(&format!("DROP {drop_kind} IF EXISTS {name};"))
                .map_err(sqlite)?;
        }
    }
    Ok(definitions.into_iter().map(|(_, sql)| sql).collect())
}

/// Build the FTS index in one pass and restore the triggers and
/// `ix_links_unresolved`.
fn end_bulk_load(conn: &Connection, triggers: &[String]) -> Result<(), IndexError> {
    conn.execute_batch("INSERT INTO blocks_fts(blocks_fts) VALUES('rebuild');")
        .map_err(sqlite)?;
    for definition in triggers {
        conn.execute_batch(&format!("{definition};"))
            .map_err(sqlite)?;
    }
    Ok(())
}

/// Point every link at the note it names, where that note exists.
///
/// The second pass the foreign key forces: a link can name a note that has not been
/// inserted yet, so `dst_note` starts NULL and is filled once every note is present.
///
/// Case-insensitive (Unicode, `serat_core::fold_case`, on the stored `*_fold` columns;
/// the statement is `resolve::RESOLVE_ALL`, shared with the incremental passes). A
/// link names a note by path, by path plus `.md`, or by file name (F-312).
/// Unresolved stays NULL rather than becoming wrong.
fn resolve_links(conn: &Connection) -> Result<usize, IndexError> {
    // The EXISTS clause is load-bearing twice over. Without it the UPDATE touches
    // every unresolved link and sets dst_note to NULL again where the target is
    // missing — so the row count comes back as "rows touched" rather than "links
    // resolved", and a dangling link reads as resolved. It also keeps a rebuild from
    // writing to rows it has nothing to say about.
    //
    // F-312: a bare `[[wikilink]]` names a FILE, not a path. Obsidian resolves a
    // target containing no `/` by file name anywhere in the vault (NFR-CMP-01),
    // so matching `notes.path` alone resolved only the notes sitting at the
    // vault root — 8,359 of 212,378 on the 20k vault, because 18,605 of its
    // 20,002 notes are nested. `notes.file_name` carries the file name and is
    // indexed for this join.
    //
    // F-313: the match deliberately does NOT restrict to `kind = 'note'`. An
    // `![[report.pdf]]` names an asset, and §7.3 says an asset stays typed,
    // linkable and queryable; excluding assets drops every embed — 2,525 of them
    // here, every one an `.xlsx`, `.pdf`, `.png` or `.docx`. `file_name` carries
    // the extension precisely so both halves match on one column: a note link
    // omits `.md` and matches `file_name = target || '.md'`, an embed carries its
    // own extension and matches `file_name = target`.
    //
    // Ties break on shortest path, which is Obsidian's rule, and the ORDER BY
    // names both keys so the choice is total rather than left to the planner: a
    // rebuild resolving the same link two ways on two runs would move the corpus
    // digest without the corpus moving.
    let resolved = conn
        .execute(crate::resolve::RESOLVE_ALL, [])
        .map_err(sqlite)?;
    pair_sidecars(conn)?;
    Ok(resolved)
}

/// Pair every asset with its sidecar note, in one `UPDATE` (task #17; architecture
/// §7.4; FR-BIN-02).
///
/// `x.pdf.md` is `x.pdf`'s sidecar when both exist; the comparison is byte for byte
/// (`notes.path` is the unique binary index), so `X.PDF` and `x.pdf.md` are not a pair
/// (ADR-0017). Run after the load beside the link resolution because a bulk load skips
/// the per-row pairing, and because it must see both orders (sidecar first, asset
/// first). It touches only the asset rows (~200 on the 20k vault), one unique-index
/// probe each, so NFR-PRF-04 pays nothing measurable. The incremental path pairs in
/// `apply`, one probe per upsert, and the equivalence test holds the two together.
fn pair_sidecars(conn: &Connection) -> Result<(), IndexError> {
    conn.execute(
        "UPDATE notes SET sidecar_path =
                (SELECT s.path FROM notes s WHERE s.path = notes.path || '.md' AND s.kind = 'note')
          WHERE kind = 'asset'",
        [],
    )
    .map_err(sqlite)?;
    Ok(())
}

enum Barrier {
    None,
    Analyze,
    MarkReady(String, i64),
    CaughtUp(i64),
}

/// Makes an actor's next commit fail once, so a test can reach the code that runs
/// when a batch is left in hand.
///
/// A commit failure cannot be provoked from outside — it needs SQLite to refuse — and
/// the path it opens is the one that turned an assertion into a panic in every debug
/// build. A one-line seam is a smaller price than leaving that route untested.
///
/// One per [`IndexActor`] rather than one process-wide static (task #28). The static
/// version raced every other test in the same binary that also drove a commit: cargo
/// runs a crate's unit tests concurrently by default, and any test elsewhere with its
/// own actor could reach `commit` first and consume the flag this test had just set,
/// before this actor's own writer thread ever saw it — reproducing once in some runs
/// and passing in others, which is exactly the shape a shared global produces. Cloning
/// this shares the same underlying flag with the writer thread it was made for and no
/// other.
#[derive(Debug, Clone, Default)]
pub struct FaultInjector(
    #[cfg_attr(not(any(test, feature = "test-hooks")), allow(dead_code))] Arc<FaultState>,
);

/// Every field exists only under `cfg(test)` or the feature `test-hooks`: a production
/// build carries an empty struct, and the writer's calls into it compile to nothing.
#[derive(Debug, Default)]
struct FaultState {
    /// [`FaultInjector::fail_until_a_flush_fails`]: fail commits until one that answers
    /// a caller has failed.
    #[cfg(test)]
    armed: std::sync::atomic::AtomicBool,
    /// Set by the writer thread: true while the turn it is on has a caller waiting for
    /// its answer (a flush or any other round-trip command), so a failure has somebody
    /// to reach. Only an `armed` fault reads it.
    #[cfg(test)]
    answering: std::sync::atomic::AtomicBool,
    /// [`FaultInjector::fail_every_commit`]: every commit fails, whoever is waiting.
    #[cfg(any(test, feature = "test-hooks"))]
    every: std::sync::atomic::AtomicBool,
    /// The SQLite result code a simulated failure has, or 0 for
    /// [`IndexError::Corrupt`] without one.
    #[cfg(any(test, feature = "test-hooks"))]
    code: std::sync::atomic::AtomicI32,
    /// [`FaultInjector::fail_every_commit_with`], for the extraction queue's writes.
    #[cfg(any(test, feature = "test-hooks"))]
    extraction: std::sync::atomic::AtomicBool,
    /// The note [`FaultInjector::fail_extraction_of`] fails, 0 for every one, or
    /// [`EVERY_WRITE`].
    #[cfg(any(test, feature = "test-hooks"))]
    extraction_of: std::sync::atomic::AtomicI64,
    /// [`FaultInjector::fail_rebuild_mark`].
    #[cfg(any(test, feature = "test-hooks"))]
    mark: std::sync::atomic::AtomicBool,
    /// [`FaultInjector::fail_inside_transaction`].
    #[cfg(test)]
    in_tx: std::sync::atomic::AtomicBool,
    /// [`FaultInjector::fail_next_inside_transaction`].
    #[cfg(test)]
    in_tx_once: std::sync::atomic::AtomicBool,
    /// [`FaultInjector::fail_recoercion`].
    #[cfg(test)]
    step_fails: std::sync::atomic::AtomicBool,
    /// [`FaultInjector::stop_recoercion_after`]: one more than the steps still
    /// allowed, or 0 for no limit.
    #[cfg(test)]
    steps: std::sync::atomic::AtomicUsize,
    /// [`FaultInjector::hold`]: the writer thread waits here, at the top of a turn,
    /// while this is true.
    #[cfg(test)]
    held: std::sync::Mutex<bool>,
    #[cfg(test)]
    released: std::sync::Condvar,
    /// [`FaultInjector::fail_operations_on`], [`FaultInjector::fail_in_second_pass`]
    /// and [`FaultInjector::before_the_second_pass`].
    #[cfg(test)]
    operations: Mutex<Operations>,
}

/// What a test makes go wrong with single operations (task #423, rule 2).
#[cfg(test)]
#[derive(Default)]
struct Operations {
    /// The path whose operations fail, or every operation and the test note with
    /// `None`, and the result code.
    failing: Vec<(Option<String>, i32)>,
    /// The row by name is let through.
    spare_rows_by_name: bool,
    /// How much longer a held batch counts as standing than it has.
    age: Duration,
    /// The code an operation of the second pass is followed by.
    after_operation: Option<i32>,
    /// The code the second pass's `COMMIT` fails with.
    at_commit: Option<i32>,
    /// Run once, between the two passes.
    between: Option<Box<dyn FnOnce() + Send>>,
}

#[cfg(test)]
impl std::fmt::Debug for Operations {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Operations").finish_non_exhaustive()
    }
}

/// The writer thread is held until this is dropped ([`FaultInjector::hold`]).
#[cfg(test)]
#[derive(Debug)]
pub(crate) struct Held(Arc<FaultState>);

#[cfg(test)]
impl Drop for Held {
    fn drop(&mut self) {
        *self
            .0
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = false;
        self.0.released.notify_all();
    }
}

/// Every write of the queue's, whichever file and step.
#[cfg(any(test, feature = "test-hooks"))]
const EVERY_WRITE: i64 = -1;

impl FaultInjector {
    /// Fail every commit through this handle's actor from now until one that answers a
    /// caller (a flush, or any command with a reply: resolve, bulk load, close) has
    /// failed, then disarm. Commits with nobody waiting (an `Apply` the writer commits
    /// on its own) fail and leave the batch in hand, as documented on `commit`; they do
    /// not disarm it.
    ///
    /// Not "the next commit", because that is racy by construction (task #67): a quiet
    /// writer commits the moment an `Apply` arrives, and the test thread arms the fault
    /// a few instructions after `submit`. Under load the writer wins, the batch commits
    /// cleanly before the fault is armed, the flush finds nothing pending and returns
    /// Ok, and the test fails for a reason that says nothing about the code. Armed
    /// before the `submit`, an auto-commit that gets in first fails too and leaves the
    /// batch in hand; the flush's commit then fails and reports. A writer that folds
    /// the `Apply` and the flush into one turn fails once, in the flush. Either
    /// interleaving ends with the batch in hand and the error at the caller.
    #[cfg(test)]
    pub(crate) fn fail_until_a_flush_fails(&self) {
        self.0
            .armed
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Make every commit through this handle's actor fail until the actor is dropped.
    /// For a test whose failing commit must be the one a barrier waits on: the writer
    /// may commit a lone `Apply` before the barrier arrives, and a one-shot fault is
    /// then spent on a commit nobody is waiting for.
    #[cfg(test)]
    pub(crate) fn fail_every_commit(&self) {
        self.0.every.store(true, Ordering::SeqCst);
    }

    /// Make every commit fail with the SQLite result code `code` (13 is `FULL`, 11
    /// `CORRUPT`), until [`FaultInjector::stop_failing`].
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn fail_every_commit_with(&self, code: i32) {
        self.0.code.store(code, Ordering::SeqCst);
        self.0.every.store(true, Ordering::SeqCst);
    }

    /// The write that finishes the file `note_id`, or every file's with 0, fails. The
    /// writes before it succeed, as small ones do on a full disk.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn fail_extraction_of(&self, note_id: i64, code: i32) {
        self.0.extraction_of.store(note_id, Ordering::SeqCst);
        self.0.code.store(code, Ordering::SeqCst);
        self.0.extraction.store(true, Ordering::SeqCst);
    }

    /// The same for every write of the extraction queue's, none of which is a batch.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn fail_extraction_with(&self, code: i32) {
        self.0.extraction_of.store(EVERY_WRITE, Ordering::SeqCst);
        self.0.code.store(code, Ordering::SeqCst);
        self.0.extraction.store(true, Ordering::SeqCst);
    }

    /// Make the write that has the next open rebuild a damaged index fail.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn fail_rebuild_mark(&self) {
        self.0.mark.store(true, Ordering::SeqCst);
    }

    /// Writer thread: an error if that write is to fail. Never one in production.
    fn take_mark(&self) -> Result<(), IndexError> {
        #[cfg(any(test, feature = "test-hooks"))]
        if self.0.mark.load(Ordering::SeqCst) {
            return Err(self.simulated("rebuild mark"));
        }
        Ok(())
    }

    /// Stop both.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn stop_failing(&self) {
        self.0.every.store(false, Ordering::SeqCst);
        self.0.extraction.store(false, Ordering::SeqCst);
        self.0.code.store(0, Ordering::SeqCst);
        #[cfg(test)]
        self.with_operations(|o| *o = Operations::default());
    }

    /// Every operation on `path` fails with `code`, or every operation whatever it is
    /// for with `None`, until [`FaultInjector::stop_failing`].
    #[cfg(test)]
    pub(crate) fn fail_operations_on(&self, path: Option<&str>, code: i32) {
        self.with_operations(|o| o.failing.push((path.map(str::to_owned), code)));
    }

    /// [`FaultInjector::fail_operations_on`] one path, the row by name let through.
    #[cfg(test)]
    pub(crate) fn fail_full_operations_on(&self, path: &str, code: i32) {
        self.fail_operations_on(Some(path), code);
        self.with_operations(|o| o.spare_rows_by_name = true);
    }

    /// Count a held batch as having stood this much longer.
    #[cfg(test)]
    pub(crate) fn age_held_batch(&self, by: Duration) {
        self.with_operations(|o| o.age = by);
    }

    /// The second pass ends with `code` after its first operation, or at its `COMMIT`.
    #[cfg(test)]
    pub(crate) fn fail_in_second_pass(&self, code: i32, at_commit: bool) {
        self.with_operations(|o| match at_commit {
            true => o.at_commit = Some(code),
            false => o.after_operation = Some(code),
        });
    }

    /// Run `between` once, after the first pass has failed and before the second.
    #[cfg(test)]
    pub(crate) fn before_the_second_pass(&self, between: impl FnOnce() + Send + 'static) {
        self.with_operations(|o| o.between = Some(Box::new(between)));
    }

    #[cfg(test)]
    fn with_operations<T>(&self, f: impl FnOnce(&mut Operations) -> T) -> T {
        f(&mut self
            .0
            .operations
            .lock()
            .unwrap_or_else(PoisonError::into_inner))
    }

    /// Writer thread: an error if `op`, or the test note with `None`, is to fail.
    /// Never one in production.
    pub(crate) fn operation(&self, op: Option<&IndexOp>) -> Result<(), IndexError> {
        #[cfg(test)]
        {
            let by_name = matches!(op, Some(IndexOp::UpsertNote { meta, .. })
                if meta.hash.as_bytes() == &[0; 32]);
            let path = op.map(IndexOp::path);
            let found = self.with_operations(|o| {
                if by_name && o.spare_rows_by_name {
                    return None;
                }
                let hit = |(failing, _): &&(Option<String>, i32)| {
                    failing
                        .as_deref()
                        .is_none_or(|f| path.is_some_and(|p| p.as_str() == f))
                };
                o.failing.iter().find(hit).map(|(_, code)| *code)
            });
            if let Some(code) = found {
                return Err(injected(code));
            }
        }
        #[cfg(not(test))]
        let _ = op;
        Ok(())
    }

    /// Writer thread. Zero in production.
    pub(crate) fn age(&self) -> Duration {
        #[cfg(test)]
        return self.with_operations(|o| o.age);
        #[cfg(not(test))]
        Duration::ZERO
    }

    /// Writer thread. Nothing in production.
    pub(crate) fn before_second_pass(&self) {
        #[cfg(test)]
        if let Some(between) = self.with_operations(|o| o.between.take()) {
            between();
        }
    }

    /// Writer thread. Never an error in production.
    pub(crate) fn after_second_pass_operation(&self) -> Result<(), IndexError> {
        #[cfg(test)]
        if let Some(code) = self.with_operations(|o| o.after_operation) {
            return Err(injected(code));
        }
        Ok(())
    }

    /// Writer thread. Never an error in production.
    pub(crate) fn before_second_commit(&self) -> Result<(), IndexError> {
        #[cfg(test)]
        if let Some(code) = self.with_operations(|o| o.at_commit) {
            return Err(injected(code));
        }
        Ok(())
    }

    /// The error a simulated failure is.
    fn simulated(&self, what: &str) -> IndexError {
        let message = format!("simulated {what} failure");
        #[cfg(any(test, feature = "test-hooks"))]
        {
            let code = self.0.code.load(Ordering::SeqCst);
            if code != 0 {
                return IndexError::Sqlite {
                    message,
                    code: Some(code),
                };
            }
        }
        IndexError::Corrupt { message }
    }

    /// Writer thread: an error if the queue's write is to fail. Never in production.
    fn take_extraction(&self, write: &Write) -> Result<(), IndexError> {
        #[cfg(any(test, feature = "test-hooks"))]
        if self.0.extraction.load(Ordering::SeqCst) {
            let only = self.0.extraction_of.load(Ordering::SeqCst);
            if only == EVERY_WRITE || (write.finishes() && (only == 0 || write.is_for(only))) {
                return Err(self.simulated("extraction write"));
            }
        }
        #[cfg(not(any(test, feature = "test-hooks")))]
        let _ = write;
        Ok(())
    }

    /// Make every commit fail after its statements have run and before `COMMIT`, so the
    /// transaction rolls back with work done in it.
    #[cfg(test)]
    pub(crate) fn fail_inside_transaction(&self) {
        self.0
            .in_tx
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// [`FaultInjector::fail_inside_transaction`], for one commit.
    #[cfg(test)]
    pub(crate) fn fail_next_inside_transaction(&self) {
        self.0
            .in_tx_once
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Let `steps` more re-coercion transactions run and no others, as a process that
    /// died between two of them would.
    #[cfg(test)]
    pub(crate) fn stop_recoercion_after(&self, steps: usize) {
        self.0
            .steps
            .store(steps + 1, std::sync::atomic::Ordering::SeqCst);
    }

    /// Make re-coercion transactions fail, or stop doing so.
    #[cfg(test)]
    pub(crate) fn fail_recoercion(&self, fail: bool) {
        self.0
            .step_fails
            .store(fail, std::sync::atomic::Ordering::SeqCst);
    }

    /// Writer thread: an error if re-coercion is to fail. Never one in production.
    fn fail_step(&self) -> Result<(), IndexError> {
        #[cfg(test)]
        if self.0.step_fails.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(IndexError::Corrupt {
                message: "simulated re-coercion failure".to_owned(),
            });
        }
        Ok(())
    }

    /// Writer thread: whether a re-coercion transaction may run. True in production.
    fn take_step(&self) -> bool {
        #[cfg(test)]
        {
            use std::sync::atomic::Ordering::SeqCst;
            match self.0.steps.load(SeqCst) {
                0 => true,
                1 => false,
                left => {
                    self.0.steps.store(left - 1, SeqCst);
                    true
                }
            }
        }
        #[cfg(not(test))]
        true
    }

    /// Writer thread: whether to fail inside the open transaction. False in production.
    fn take_in_tx(&self) -> bool {
        #[cfg(test)]
        {
            use std::sync::atomic::Ordering::SeqCst;
            self.0.in_tx_once.swap(false, SeqCst) || self.0.in_tx.load(SeqCst)
        }
        #[cfg(not(test))]
        false
    }

    /// Stop the writer thread at the top of its next turn, after it has taken one
    /// command off the channel and before it acts on it, until the returned guard is
    /// dropped. The channel then fills behind it, which is how a test observes what a
    /// producer does when the writer is behind without depending on how fast the
    /// writer is (task #67).
    #[cfg(test)]
    pub(crate) fn hold(&self) -> Held {
        *self
            .0
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
        Held(Arc::clone(&self.0))
    }

    /// Called by the writer thread at the top of a turn.
    fn wait_if_held(&self) {
        #[cfg(test)]
        {
            let mut held = self
                .0
                .held
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while *held {
                held = self
                    .0
                    .released
                    .wait(held)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        }
    }

    /// Called by the writer thread: whether the commit it is about to make has a caller
    /// waiting for the answer.
    fn set_answering(&self, answering: bool) {
        #[cfg(test)]
        self.0
            .answering
            .store(answering, std::sync::atomic::Ordering::SeqCst);
        #[cfg(not(test))]
        let _ = answering;
    }

    /// Whether this commit fails. Always false in production: the only ways to arm it
    /// are [`FaultInjector::fail_until_a_flush_fails`] and
    /// [`FaultInjector::fail_every_commit`], which do not exist outside `#[cfg(test)]`.
    fn take(&self) -> bool {
        #[cfg(any(test, feature = "test-hooks"))]
        if self.0.every.load(Ordering::SeqCst) {
            return true;
        }
        #[cfg(test)]
        {
            if !self.0.armed.load(Ordering::SeqCst) {
                return false;
            }
            if self.0.answering.load(Ordering::SeqCst) {
                self.0.armed.store(false, Ordering::SeqCst);
            }
            true
        }
        #[cfg(not(test))]
        false
    }
}

/// What the writer carries from one commit to the next.
#[derive(Default)]
struct Session {
    since_analyze: usize,
    /// Set once the session has been closed cleanly (clean_close = 1 is durable). Any
    /// commit after that clears it again, durably, in the same transaction: an op
    /// submitted by a handle clone between CloseClean and the writer stopping would
    /// otherwise commit at synchronous = NORMAL under a marker saying nothing is owed,
    /// and a power cut would lose it for good.
    closed: bool,
    /// The writer's copy of the schema registry (ADR-0021 decision 2). Loaded by the
    /// first commit; replaced only by a transaction that commits.
    types: Option<Registry>,
    /// `types_stale` may hold a mark: true for a new writer, which finishes what an
    /// earlier one left, and after a commit that marked a type.
    stale: bool,
    /// A re-coercion transaction failed: the next one without a caller waits until
    /// then.
    retry_at: Option<Instant>,
    /// The extraction queue's wake-up, once one has started.
    assets: Option<Arc<Wake>>,
    /// A batch failed and is still pending: when to try it again, and how long was
    /// waited for that.
    commit_retry: Option<(Instant, Duration)>,
    /// What the handles are told.
    status: Arc<WriterStatus>,
    /// Since when a batch has been held.
    held_since: Option<Instant>,
    /// The commit under way is the writer's last.
    closing: bool,
    /// An operation was set aside and an old row stayed that may look up to date, so
    /// this session marks no comparison complete and no close clean.
    gap: bool,
}

/// A transaction that holds the write lock from its start (#420). Every transaction of
/// the writer is one: each reads before it writes, and SQLite answers a read
/// transaction that asks for the write lock while another holds it with an error at
/// once, without calling the busy handler. Taken at the start, the lock is waited for.
pub(crate) fn write_transaction(conn: &Connection) -> Result<Transaction<'_>, IndexError> {
    Transaction::new_unchecked(conn, TransactionBehavior::Immediate).map_err(sqlite)
}

/// How long the writer waits before it tries a failed batch again by itself, the first
/// time; doubled after each further failure, up to [`COMMIT_RETRY_CAP`].
const COMMIT_RETRY_FIRST: Duration = Duration::from_millis(100);
/// The longest wait between two such tries, so that a permanent error is tried no more
/// often than this. It is reported by [`commit`] when the batch first fails. Whoever
/// next asks for an answer gets it too, but in the application that caller only notes
/// that a rescan is owed and drops the error.
const COMMIT_RETRY_CAP: Duration = Duration::from_secs(5);

/// How long the writer leaves a failed re-coercion before trying again by itself. A
/// barrier tries at once.
const RECOERCION_RETRY: Duration = Duration::from_secs(1);

/// One re-coercion transaction, and the announcement when a type is done. Clears
/// `session.stale` when nothing is marked.
fn recoercion_step(
    conn: &Connection,
    session: &mut Session,
    fault: &FaultInjector,
    hooks: &CommitHooks,
) -> Result<Step, IndexError> {
    let stepped = try_recoercion_step(conn, session, fault, hooks);
    session.status.met(&stepped);
    match &stepped {
        Ok(_) => session.status.trouble(Which::Recoercion, None),
        Err(error) if matches!(error.kind(), IndexErrorKind::Locked | IndexErrorKind::Store) => {
            let cause = Some(error.cause());
            session.status.trouble(Which::Recoercion, cause);
        }
        Err(_) => {}
    }
    stepped
}

fn try_recoercion_step(
    conn: &Connection,
    session: &mut Session,
    fault: &FaultInjector,
    hooks: &CommitHooks,
) -> Result<Step, IndexError> {
    if !fault.take_step() {
        session.stale = false;
        return Ok(Step::Idle);
    }
    fault.fail_step()?;
    let tx = write_transaction(conn)?;
    if session.types.is_none() {
        session.types = Some(Registry::load(&tx)?);
    }
    let step = match &session.types {
        Some(types) => registry::step(&tx, types)?,
        None => Step::Idle,
    };
    tx.commit().map_err(sqlite)?;
    session.retry_at = None;
    match &step {
        Step::Idle => session.stale = false,
        Step::More => {}
        // Views asked while the type was marked were refused: tell them again.
        Step::Finished(name) => {
            if let Some(observer) = &hooks.observer {
                // Announced whether or not a note still declares the name: a deleted
                // or emptied type was being waited for too.
                let paths = registry::active_path(conn, name)
                    .ok()
                    .flatten()
                    .and_then(|path| serat_core::VaultPath::new(&path).ok())
                    .into_iter()
                    .collect();
                announce(observer, CommittedBatch { ops: 1, paths });
            }
        }
    }
    Ok(step)
}

/// [`recoercion_step`] with no caller to answer. A failure is reported, the work stays
/// marked and is retried after [`RECOERCION_RETRY`]. It waits for a lock only briefly,
/// so that a command arriving meanwhile is not held up by it.
fn recoercion_turn(
    conn: &Connection,
    session: &mut Session,
    fault: &FaultInjector,
    hooks: &CommitHooks,
) {
    if session.retry_at.is_some_and(|at| Instant::now() < at) {
        return;
    }
    // If a pragma fails, the wait is the usual one: longer, and nothing worse.
    let _ = schema::wait_for_locks(conn, true);
    let stepped = recoercion_step(conn, session, fault, hooks);
    let _ = schema::wait_for_locks(conn, false);
    if let Err(error) = stepped {
        recoercion_failed(session, &error);
    }
}

fn recoercion_failed(session: &mut Session, error: &IndexError) {
    eprintln!("serat: index: re-coercion failed: {error}");
    session.retry_at = Some(Instant::now() + RECOERCION_RETRY);
}

/// The coercion pass of a rebuild, after the load and with the `fields` indexes back.
fn coerce_after_load(conn: &Connection, session: &mut Session) -> Result<(), IndexError> {
    let tx = write_transaction(conn)?;
    let types = Registry::load(&tx)?;
    types.coerce_all(&tx)?;
    tx.commit().map_err(sqlite)?;
    session.types = Some(types);
    Ok(())
}

/// [`try_commit`], and if it leaves the batch pending, when to try again. A batch that
/// fails is reported once, and once more when it is committed, not at each try.
fn commit(
    conn: &Connection,
    pending: &mut Vec<IndexOp>,
    session: &mut Session,
    bulk_load: bool,
    fault: &FaultInjector,
    hooks: &CommitHooks,
) -> Result<(), IndexError> {
    let failing = session.commit_retry.is_some();
    // A held list can be long. Each try takes the first of it, and after one that
    // succeeds the next follows at once (#423).
    let result = loop {
        let had_work = !pending.is_empty();
        let result = try_commit(conn, pending, session, bulk_load, fault, hooks);
        if had_work && result.is_ok() {
            // The hold is over, and any committed batch shows the store can be written.
            session.commit_retry = None;
            session.held_since = None;
            session.status.committed();
            session.status.trouble(Which::Extraction, None);
        }
        if result.is_err() || pending.is_empty() {
            break result;
        }
    };
    // No note names or paths: only the error and how much is waiting.
    match &result {
        Err(error) if !failing && !pending.is_empty() => eprintln!(
            "serat: index: a batch of {} operations failed and is kept: {error}",
            pending.len()
        ),
        _ if failing && pending.is_empty() => {
            eprintln!("serat: index: the batch that had failed is committed");
        }
        _ => {}
    }
    // An error after COMMIT has emptied the batch, and leaves nothing to try again.
    session.commit_retry = (result.is_err() && !pending.is_empty()).then(|| {
        let wait = session
            .commit_retry
            .map_or(COMMIT_RETRY_FIRST, |(_, waited)| {
                (waited * 2).min(COMMIT_RETRY_CAP)
            });
        (Instant::now() + wait, wait)
    });
    session.status.met(&result);
    let held = session.commit_retry.is_some();
    session.status.holding.store(held, Ordering::SeqCst);
    session.held_since = held.then(|| session.held_since.unwrap_or_else(Instant::now));
    if held {
        let error = result.as_ref().err().cloned();
        *lock_held(&session.status) = error;
    }
    let failed = result
        .as_ref()
        .err()
        .filter(|_| held)
        .map(IndexError::cause);
    session.status.trouble(Which::Batch, failed);
    result
}

/// A commit that must not hold up what comes next: it waits for a lock only briefly,
/// and the batch stays pending if it fails.
fn retry_commit(
    conn: &Connection,
    pending: &mut Vec<IndexOp>,
    session: &mut Session,
    bulk_load: bool,
    fault: &FaultInjector,
    hooks: &CommitHooks,
) -> Result<(), IndexError> {
    // If a pragma fails, the wait is the usual one: longer, and nothing worse.
    let _ = schema::wait_for_locks(conn, true);
    let result = commit(conn, pending, session, bulk_load, fault, hooks);
    let _ = schema::wait_for_locks(conn, false);
    result
}

/// The commit of a held batch before a command that has its own transaction. A batch
/// that has failed already gets only the brief wait (#430): a close queued behind the
/// command would otherwise wait out a second timeout.
fn drain(
    conn: &Connection,
    pending: &mut Vec<IndexOp>,
    session: &mut Session,
    bulk_load: bool,
    fault: &FaultInjector,
    hooks: &CommitHooks,
) -> Result<(), IndexError> {
    let commit_held = if session.commit_retry.is_some() {
        retry_commit
    } else {
        commit
    };
    commit_held(conn, pending, session, bulk_load, fault, hooks)
}

/// The last batch of a writer that is closing. It waits for a lock no longer than
/// closing may: a batch left behind is found by the next open's catch-up.
fn closing_commit(
    conn: &Connection,
    pending: &mut Vec<IndexOp>,
    session: &mut Session,
    bulk_load: bool,
    fault: &FaultInjector,
    hooks: &CommitHooks,
) -> Result<(), IndexError> {
    schema::wait_for_locks(conn, true)?;
    session.closing = true;
    let result = commit(conn, pending, session, bulk_load, fault, hooks);
    session.closing = false;
    result
}

#[cfg(test)]
fn injected(code: i32) -> IndexError {
    IndexError::Sqlite {
        message: "simulated operation failure".to_owned(),
        code: Some(code),
    }
}

/// After a commit: log what was set aside, and keep what it leaves to be remembered.
fn note_set_aside(session: &mut Session, batch: &[IndexOp], stored: Stored) {
    if stored.set_aside > 0 {
        // No names and no SQLite message, which could hold one.
        let code = stored
            .code
            .map_or_else(|| "none".to_owned(), |c| c.to_string());
        eprintln!(
            "serat: index: {} operations set aside, result code {code}",
            stored.set_aside
        );
    }
    session.gap |= stored.gap;
    let mut unstored = session
        .status
        .unstored
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if unstored.is_empty() && stored.unstored.is_empty() {
        return;
    }
    // Once and in order: the later of two operations on a path says how it stands.
    let mut failed = stored.unstored.into_iter().peekable();
    for (place, op) in batch.iter().enumerate() {
        if failed.next_if_eq(&place).is_some() {
            unstored.insert(op.path().clone());
        } else if !stored.left_out.contains(&place) {
            unstored.remove(op.path());
            if let IndexOp::Rename { from, .. } = op {
                unstored.remove(from);
            }
        }
    }
    let standing = (!unstored.is_empty()).then_some(IndexCause::Other);
    drop(unstored);
    session.status.trouble(Which::Unstored, standing);
}

/// `ANALYZE`, once enough notes have changed since the last one.
fn analyze_if_due(conn: &Connection, session: &mut Session) -> Result<(), IndexError> {
    let total: i64 = conn
        .query_row("SELECT count(*) FROM notes", [], |row| row.get(0))
        .map_err(sqlite)?;
    if total > 0 && (session.since_analyze as f64) > (total as f64) * ANALYZE_FRACTION {
        analyze(conn, &mut session.since_analyze)?;
    }
    Ok(())
}

fn try_commit(
    conn: &Connection,
    pending: &mut Vec<IndexOp>,
    session: &mut Session,
    bulk_load: bool,
    fault: &FaultInjector,
    hooks: &CommitHooks,
) -> Result<(), IndexError> {
    if pending.is_empty() {
        return Ok(());
    }

    if fault.take() {
        return Err(fault.simulated("commit"));
    }

    // The first commit after a clean close re-opens the session: clear the marker in
    // this transaction and make the commit durable (see `closed` in `run`).
    let reopen = session.closed;
    if reopen {
        conn.pragma_update(None, "synchronous", schema::SYNCHRONOUS_FULL)
            .map_err(sqlite)?;
    }
    let batch = &pending[..pending.len().min(BATCH_SIZE)];
    let first = (|| -> Result<Stored, IndexError> {
        let tx = write_transaction(conn)?;
        let mut touched = 0usize;
        // A working copy, dropped with the transaction if it does not commit.
        let mut types = match &session.types {
            Some(types) => types.clone(),
            None => Registry::load(&tx)?,
        };
        for op in batch {
            fault.operation(Some(op))?;
            let applied = apply::apply(&tx, op, bulk_load, &mut types)?;
            touched += applied.notes + applied.removed;
        }
        apply::sync_note_count(&tx)?;
        if reopen {
            tx.execute("UPDATE index_meta SET clean_close = 0 WHERE id = 1", [])
                .map_err(sqlite)?;
        }
        if fault.take_in_tx() {
            return Err(IndexError::Corrupt {
                message: "simulated failure inside the transaction".to_owned(),
            });
        }
        // Test seam: hold the batch between its statements and its COMMIT.
        hooks.gate.wait_before_commit();
        tx.commit().map_err(sqlite)?;
        Ok(Stored {
            touched,
            types,
            ..Stored::default()
        })
    })();
    // The batch again, operation by operation, where one of them may be at fault. An
    // error the table does not name is looked at so only once the batch has stood for a
    // while, at once in a rebuild, and never at a close (rule 2).
    let unnamed_too = !session.closing
        && (bulk_load
            || session
                .held_since
                .is_some_and(|since| since.elapsed() + fault.age() >= set_aside::UNNAMED_AFTER));
    let committed = match first {
        Err(error) if set_aside::operations_fault(&error, unnamed_too) => set_aside::second_pass(
            conn,
            batch,
            session.types.as_ref(),
            unnamed_too,
            bulk_load,
            reopen,
            fault,
        ),
        other => other,
    };
    if reopen {
        let restored = conn.pragma_update(None, "synchronous", schema::SYNCHRONOUS_NORMAL);
        if committed.is_ok() {
            session.closed = false;
        }
        // Not the batch's failure: returning it would apply a committed batch again.
        if let Err(error) = restored {
            eprintln!("serat: index: synchronous stays FULL: {error}");
        }
    }
    let mut stored = committed?;
    session.stale |= std::mem::take(&mut stored.types.marked);
    session.types = Some(std::mem::take(&mut stored.types));
    let touched = stored.touched;
    note_set_aside(session, batch, stored);

    // After COMMIT has returned (ADR-0020 decision 3), outside a bulk-load bracket, and
    // before the ANALYZE below so an announcement does not wait on statistics. The
    // batch is described from what is already in hand; nothing is built when no
    // observer is installed.
    if !bulk_load && let Some(observer) = &hooks.observer {
        report(observer, batch);
    }

    // An asset upsert leaves a `pending` row, and so can a rename to another type.
    if !bulk_load
        && let Some(queue) = &session.assets
        && batch.iter().any(|op| {
            matches!(
                op,
                IndexOp::UpsertAsset { .. }
                    | IndexOp::UpsertNotLocal { .. }
                    | IndexOp::Rename { .. }
            )
        })
    {
        queue.wake();
    }

    let taken = batch.len();
    pending.drain(..taken);
    session.since_analyze += touched;

    // §3.1 step 5 and §4.3: re-run ANALYZE after a batch touching more than 5% of
    // notes, because stale statistics are what make a typed query a full scan.
    //
    // Not during a bulk load. The 5% rule is written for a steady-state table --
    // enough saves have touched enough of `notes` that the planner's statistics no
    // longer describe it. A rebuild is the opposite case: `notes` starts EMPTY and
    // grows, so "this batch touched more than 5% of the table" is true of nearly
    // every batch, and ANALYZE ran 35 times over a database that was still being
    // filled. Every one of those was superseded by the next, and the only
    // statistics that survive the rebuild are the ones from the explicit ANALYZE
    // the caller runs at the end (rebuild.rs, step 5). Measured at 2.8 s of a
    // 21 s writer on the 20k vault (F-325).
    // The batch is committed, so nothing from here on is the answer for it (#423).
    if !bulk_load {
        let analyzed = analyze_if_due(conn, session);
        session.status.met(&analyzed);
        if let Err(error) = analyzed {
            eprintln!("serat: index: the statistics were not updated: {error}");
        }
    }

    Ok(())
}

/// [`write_extraction`] as the queue is answered (#423).
fn extraction_write(
    conn: &Connection,
    write: &Write,
    status: &WriterStatus,
    fault: &FaultInjector,
    hooks: &CommitHooks,
) -> Result<Written, IndexError> {
    let written = fault
        .take_extraction(write)
        .and_then(|()| write_extraction(conn, write, hooks));
    status.met(&written);
    match written {
        Ok(applied) => {
            status.committed();
            // The first of several writes for one file does not end the trouble, or
            // its time would start again with each try.
            if write.finishes() {
                status.trouble(Which::Extraction, None);
            }
            Ok(Written::Done(applied))
        }
        // The row, or what was read for it.
        Err(error) if error.kind() == IndexErrorKind::Row => Err(error),
        Err(error) => {
            if error.kind() != IndexErrorKind::Damaged {
                status.trouble(Which::Extraction, Some(error.cause()));
            }
            eprintln!("serat: index: an extraction write failed: {error}");
            Ok(Written::NotNow(Some(error.cause())))
        }
    }
}

/// One extraction write, announced once it has committed if it changed what a reader
/// sees of the file.
fn write_extraction(
    conn: &Connection,
    write: &Write,
    hooks: &CommitHooks,
) -> Result<bool, IndexError> {
    let tx = write_transaction(conn)?;
    let (applied, changed) = apply::extraction(&tx, write)?;
    tx.commit().map_err(sqlite)?;
    if let (Some(path), Some(observer)) = (changed, &hooks.observer) {
        announce(
            observer,
            CommittedBatch {
                ops: 1,
                paths: vec![path],
            },
        );
    }
    Ok(applied)
}

fn analyze(conn: &Connection, since_analyze: &mut usize) -> Result<(), IndexError> {
    conn.execute_batch("ANALYZE;").map_err(sqlite)?;
    *since_analyze = 0;
    Ok(())
}

fn mark_ready(
    conn: &Connection,
    vault_root: &str,
    caught_up_from_ms: i64,
) -> Result<(), IndexError> {
    let tx = write_transaction(conn)?;
    apply::sync_note_count(&tx)?;
    apply::mark_ready(&tx, vault_root, caught_up_from_ms)?;
    tx.commit().map_err(sqlite)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serat_core::{ContentHash, NoteKind, NoteMeta, VaultPath};

    fn asset(path: &str) -> IndexOp {
        let path = VaultPath::new(path).expect("path");
        IndexOp::UpsertAsset {
            meta: NoteMeta {
                kind: NoteKind::Asset,
                hash: ContentHash::from_bytes([2u8; 32]),
                size: 0,
                mtime_ms: 0,
                path,
            },
        }
    }

    #[test]
    fn closing_behind_a_queued_save_does_not_wait_out_two_busy_timeouts() {
        close_behind_a_queued_save(|writer| writer.close_clean().map(drop));
    }

    /// The close of a damaged index waits no longer (#423).
    #[test]
    fn a_distrusted_close_behind_a_queued_save_waits_no_longer() {
        close_behind_a_queued_save(WriterHandle::close_distrusted);
    }

    fn close_behind_a_queued_save(closes: fn(&WriterHandle) -> Result<(), IndexError>) {
        // The save is taken and its commit not yet started when the close is queued
        // behind it, so the writer finds the close next (#420).
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("index.db");
        let conn = schema::open(&path).expect("open");
        schema::bootstrap(&conn).expect("bootstrap");
        let actor = IndexActor::with_connection(conn);
        let writer = actor.handle();
        writer.flush().expect("the writer's start-up work");

        let other = schema::open(&path).expect("second connection");
        other.execute_batch("BEGIN IMMEDIATE").expect("lock");
        let held = actor.fault_injector().hold();
        writer.submit(asset("assets/a.pdf")).expect("submit");
        let closer = writer.clone();
        let close = std::thread::spawn(move || closes(&closer));
        std::thread::sleep(Duration::from_millis(500));
        let started = Instant::now();
        drop(held);
        assert!(
            close.join().expect("close").is_err(),
            "the lock is still held"
        );
        // Briefly twice, not the 5 s busy timeout and then briefly.
        let took = started.elapsed();
        assert!(took < Duration::from_secs(4), "closing took {took:?}");
        other.execute_batch("ROLLBACK").expect("unlock");
    }

    /// Counts how often it is asked.
    #[derive(Default)]
    struct Counting(std::sync::atomic::AtomicUsize);

    impl Counting {
        fn calls(&self) -> usize {
            self.0.load(Ordering::SeqCst)
        }
    }

    impl serat_core::AssetExtractor for Counting {
        fn claims(&self, _: &str) -> Option<serat_core::ExtractorVersion> {
            None
        }

        fn extract(&self, _: &VaultPath, _: ContentHash) -> serat_core::ExtractionOutcome {
            self.0.fetch_add(1, Ordering::SeqCst);
            serat_core::ExtractionOutcome::Unavailable
        }

        fn is_current(&self, _: &str, _: ContentHash) -> bool {
            true
        }

        fn shutdown(&self) {}
    }

    /// A new index in `dir` as a session has it: its writer's connection and another.
    fn session_index(dir: &Path) -> (Connection, Connection) {
        let path = crate::index_path(dir);
        let conn = schema::open(&path).expect("open");
        schema::bootstrap(&conn).expect("bootstrap");
        schema::begin_session(&conn).expect("session");
        let other = schema::open(&path).expect("second connection");
        (conn, other)
    }

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |row| row.get(0)).expect("count")
    }

    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let started = Instant::now();
        while !done() {
            assert!(started.elapsed() < Duration::from_secs(30), "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn kind_of(result: Result<(), IndexError>) -> (IndexErrorKind, IndexCause) {
        let error = result.expect_err("fails");
        (error.kind(), error.cause())
    }

    fn batch_cause(status: &WriterStatus) -> Option<IndexCause> {
        status.troubles().batch.map(|trouble| trouble.cause)
    }

    /// TC-215, the store that is full.
    #[test]
    fn a_full_store_keeps_the_batch_and_stores_it_whole_when_there_is_room() {
        let dir = tempfile::tempdir().expect("temp");
        let (conn, other) = session_index(dir.path());
        other
            .execute_batch(
                "CREATE TABLE filler (x BLOB);
                 INSERT INTO filler VALUES (zeroblob(4000000));",
            )
            .expect("fill");
        let pages = count(&conn, "PRAGMA page_count");
        conn.query_row(&format!("PRAGMA max_page_count = {pages}"), [], |_| Ok(()))
            .expect("limit");
        let actor = IndexActor::with_connection(conn);
        let writer = actor.handle();
        let held = actor.fault_injector().hold();
        for n in 0..300 {
            let name = format!("assets/{n:03}-{}.pdf", "x".repeat(200));
            writer.submit(asset(&name)).expect("submit");
        }
        drop(held);

        let full = (IndexErrorKind::Store, IndexCause::DiskFull);
        assert_eq!(kind_of(writer.flush()), full);
        let status = writer.status();
        assert_eq!(batch_cause(&status), Some(IndexCause::DiskFull));
        assert!(writer.holding());
        assert_eq!(writer.submit(asset("late.pdf")), Err(IndexError::Holding));
        assert_eq!(status.refused_saves(), 1);
        assert_eq!(count(&other, "SELECT count(*) FROM notes"), 0);

        other.execute_batch("DROP TABLE filler").expect("room");
        until("the batch was not stored", || !writer.holding());
        assert_eq!(count(&other, "SELECT count(*) FROM notes"), 300);
        writer.submit(asset("late.pdf")).expect("taken in again");
        writer.flush().expect("flush");
        assert_eq!(status.troubles(), Troubles::default());
        assert!(!status.damaged());
    }

    /// TC-215, the lock held past the timeout.
    #[test]
    fn a_lock_keeps_the_batch_and_refuses_new_work_until_it_is_stored() {
        let dir = tempfile::tempdir().expect("temp");
        let (conn, other) = session_index(dir.path());
        conn.busy_timeout(Duration::from_millis(50))
            .expect("timeout");
        let actor = IndexActor::with_connection(conn);
        let writer = actor.handle();
        writer.flush().expect("the writer's start-up work");
        other.execute_batch("BEGIN IMMEDIATE").expect("lock");
        writer.submit(asset("a.pdf")).expect("submit");

        let locked = (IndexErrorKind::Locked, IndexCause::Locked);
        assert_eq!(kind_of(writer.flush()), locked);
        let status = writer.status();
        let since = status.troubles().batch.expect("a trouble").since;
        assert!(writer.flush().is_err());
        assert_eq!(status.troubles().batch.expect("still").since, since);
        assert!(writer.holding());
        assert_eq!(writer.submit(asset("late.pdf")), Err(IndexError::Holding));
        assert_eq!(status.refused_saves(), 1);

        other.execute_batch("ROLLBACK").expect("unlock");
        until("the batch was not stored", || !writer.holding());
        assert_eq!(count(&other, "SELECT count(*) FROM notes"), 1);
    }

    /// What rule 6 reads of the other two troubles, and of damage.
    #[test]
    fn the_status_names_what_failed_until_it_succeeds() {
        let dir = tempfile::tempdir().expect("temp");
        let (conn, _other) = session_index(dir.path());
        let actor = IndexActor::with_connection(conn);
        let writer = actor.handle();
        let status = writer.status();
        let faults = actor.fault_injector();

        // A queue's write, as the queue makes it.
        faults.fail_extraction_with(8);
        let requeue = || Write::Requeue(Vec::new());
        let turned = Written::NotNow(Some(IndexCause::ReadOnly));
        assert_eq!(writer.write_extraction(requeue()), Ok(turned));
        let cause = status.troubles().extraction.map(|t| t.cause);
        assert_eq!(cause, Some(IndexCause::ReadOnly));
        assert!(!writer.holding());
        // A committed batch ends it too.
        writer.submit(asset("a.pdf")).expect("submit");
        writer.flush().expect("flush");
        assert_eq!(status.troubles(), Troubles::default());

        faults.stop_failing();
        faults.fail_every_commit_with(11);
        writer.submit(asset("b.pdf")).expect("submit");
        assert!(writer.flush().is_err());
        assert!(status.damaged());
        faults.stop_failing();
        writer.flush().expect("stored");
        assert!(status.damaged(), "never cleared");
    }

    /// Records the paths it is asked for. Nothing claims a `bad.pdf`'s text: its cache
    /// entry cannot be read.
    #[derive(Default)]
    struct Asked(std::sync::Mutex<Vec<String>>);

    impl Asked {
        fn of(&self, path: &str) -> usize {
            let asked = self.0.lock().expect("asked");
            asked.iter().filter(|one| *one == path).count()
        }

        fn total(&self) -> usize {
            self.0.lock().expect("asked").len()
        }
    }

    impl serat_core::AssetExtractor for Asked {
        fn claims(&self, mime: &str) -> Option<serat_core::ExtractorVersion> {
            (mime == "application/pdf").then_some(serat_core::ExtractorVersion {
                name: "asked",
                version: 1,
            })
        }

        fn extract(&self, path: &VaultPath, _: ContentHash) -> serat_core::ExtractionOutcome {
            let path = path.as_str();
            self.0.lock().expect("asked").push(path.to_owned());
            if path != "bad.pdf" {
                return serat_core::ExtractionOutcome::Unavailable;
            }
            serat_core::ExtractionOutcome::Extracted {
                extractor: serat_core::ExtractorVersion {
                    name: "asked",
                    version: 1,
                },
                extracted_at: 0,
                page_count: None,
                needs_ocr: false,
                truncated: false,
                blocks: Box::new(std::iter::once(Err(std::io::Error::other("cut off")))),
            }
        }

        fn is_current(&self, _: &str, _: ContentHash) -> bool {
            true
        }

        fn shutdown(&self) {}
    }

    /// Assets `00.pdf` upwards, committed, in the order of their ids.
    fn assets(writer: &WriterHandle, count: usize) {
        for n in 0..count {
            writer
                .submit_blocking(asset(&format!("{n:02}.pdf")))
                .expect("submit");
        }
        writer.flush().expect("flush");
    }

    fn pending(conn: &Connection) -> i64 {
        count(
            conn,
            "SELECT count(*) FROM assets WHERE extract_state = 'pending'",
        )
    }

    fn start_queue(
        dir: &Path,
        writer: WriterHandle,
        extractor: Arc<Asked>,
    ) -> crate::ExtractionQueue {
        let options = crate::QueueOptions {
            workers: 1,
            retry_after: Duration::ZERO,
            on_off: None,
        };
        crate::ExtractionQueue::start(dir, writer, extractor, options).expect("queue")
    }

    /// TC-244 (a): one file whose write always fails does not stop the others, and is
    /// given up after four counted attempts.
    #[test]
    fn one_file_that_never_stores_does_not_stop_the_ten_behind_it() {
        let dir = tempfile::tempdir().expect("temp");
        let (conn, other) = session_index(dir.path());
        let actor = IndexActor::with_connection(conn);
        let writer = actor.handle();
        assets(&writer, 11);
        let first = count(&other, "SELECT id FROM notes WHERE path = '00.pdf'");
        // SQLITE_ERROR, which the table does not name.
        actor.fault_injector().fail_extraction_of(first, 1);

        let asked = Arc::new(Asked::default());
        let queue = start_queue(dir.path(), writer.clone(), asked.clone());
        until("the queue did not settle", || queue.is_idle());
        assert_eq!(pending(&other), 1);
        // Turned away once, then four counted.
        assert_eq!(asked.of("00.pdf"), 5);
        assert_eq!(asked.total(), 15);
        assert_eq!(writer.status().troubles().extraction, None);
        queue.shutdown();
    }

    /// The order alone frees the others, where the failure is never counted: one file
    /// too large for what is left of the disk.
    #[test]
    fn a_file_that_is_never_counted_goes_behind_the_others() {
        let dir = tempfile::tempdir().expect("temp");
        let (conn, other) = session_index(dir.path());
        let actor = IndexActor::with_connection(conn);
        let writer = actor.handle();
        assets(&writer, 4);
        let first = count(&other, "SELECT id FROM notes WHERE path = '00.pdf'");
        actor.fault_injector().fail_extraction_of(first, 13);

        let asked = Arc::new(Asked::default());
        let queue = start_queue(dir.path(), writer.clone(), asked.clone());
        until("the others waited behind it", || pending(&other) == 1);
        assert_eq!(asked.of("03.pdf"), 1);
        queue.shutdown();
    }

    /// TC-244 (b) and (c): where nothing is committed, or the disk is full, nothing
    /// counts against any file.
    #[test]
    fn a_store_that_takes_nothing_counts_against_no_file() {
        // Every write fails with a code nobody named; then every file's last write
        // meets a full disk, its first succeeding.
        for (code, every_write, cause) in [
            (1, true, IndexCause::Other),
            (13, false, IndexCause::DiskFull),
        ] {
            let dir = tempfile::tempdir().expect("temp");
            let (conn, other) = session_index(dir.path());
            let actor = IndexActor::with_connection(conn);
            let writer = actor.handle();
            assets(&writer, 2);
            let faults = actor.fault_injector();
            if every_write {
                faults.fail_extraction_with(code);
            } else {
                faults.fail_extraction_of(0, code);
            }

            let asked = Arc::new(Asked::default());
            let queue = start_queue(dir.path(), writer.clone(), asked.clone());
            let status = writer.status();
            until("not behind", || status.troubles().extraction.is_some());
            let since = status.troubles().extraction.expect("behind").since;
            // The two in turn, each past the turn-away it is allowed. A file that was
            // counted would be tried again at once, and be given up within the sleep.
            until("given up", || asked.total() > 6);
            std::thread::sleep(Duration::from_millis(500));
            assert!(asked.of("01.pdf") >= 3, "{}", asked.total());
            let now = status.troubles().extraction.expect("still behind");
            assert_eq!((now.cause, now.since), (cause, since));

            faults.stop_failing();
            until("not extracted", || pending(&other) == 0);
            assert_eq!(status.troubles().extraction, None);
            queue.shutdown();
        }
    }

    /// TC-244 (d), the queue's first step.
    #[test]
    fn a_first_step_that_never_stores_is_left_out_after_four_counted_attempts() {
        // A constraint counts each time; an unnamed code once the writer commits.
        for code in [19, 1] {
            let dir = tempfile::tempdir().expect("temp");
            let (conn, other) = session_index(dir.path());
            let actor = IndexActor::with_connection(conn);
            let writer = actor.handle();
            assets(&writer, 2);
            // A settled row no extractor's version answers for: the first step's work.
            other
                .execute(
                    "UPDATE assets SET extract_state = 'unavailable'
                      WHERE note_id = (SELECT id FROM notes WHERE path = '00.pdf')",
                    [],
                )
                .expect("settle");
            let first = count(&other, "SELECT id FROM notes WHERE path = '00.pdf'");
            actor.fault_injector().fail_extraction_of(first, code);

            let asked = Arc::new(Asked::default());
            let queue = start_queue(dir.path(), writer.clone(), asked.clone());
            let mut n = 0;
            until("the queue never went on", || {
                n += 1;
                writer
                    .submit_blocking(asset(&format!("more-{n}.txt")))
                    .expect("submit");
                asked.of("01.pdf") > 0
            });
            queue.shutdown();
        }
    }

    /// TC-226: a cache entry that cannot be read counts against its file.
    #[test]
    fn a_cache_entry_that_cannot_be_read_uses_up_the_attempts() {
        let dir = tempfile::tempdir().expect("temp");
        let (conn, other) = session_index(dir.path());
        let actor = IndexActor::with_connection(conn);
        let writer = actor.handle();
        writer.submit(asset("bad.pdf")).expect("submit");
        writer.flush().expect("flush");

        let asked = Arc::new(Asked::default());
        let queue = start_queue(dir.path(), writer.clone(), asked.clone());
        until("the queue did not settle", || queue.is_idle());
        assert_eq!(asked.of("bad.pdf"), 4);
        assert_eq!(pending(&other), 1);
        assert!(!writer.status().damaged());
        queue.shutdown();
    }

    /// TC-218: a file that is finished starts the pause again.
    #[test]
    fn a_finished_file_starts_the_pause_again() {
        let dir = tempfile::tempdir().expect("temp");
        let (conn, other) = session_index(dir.path());
        let actor = IndexActor::with_connection(conn);
        let writer = actor.handle();
        assets(&writer, 1);
        let faults = actor.fault_injector();
        faults.fail_extraction_of(0, 13);
        let asked = Arc::new(Asked::default());
        let queue = start_queue(dir.path(), writer.clone(), asked.clone());
        // Five pauses, the next of them 3.2 s long.
        until("given up", || asked.total() >= 6);
        faults.stop_failing();
        until("not extracted", || pending(&other) == 0);

        faults.fail_extraction_of(0, 13);
        let before = asked.total();
        writer.submit(asset("next.pdf")).expect("submit");
        let started = Instant::now();
        until("given up", || asked.total() >= before + 2);
        let took = started.elapsed();
        queue.shutdown();
        assert!(took < Duration::from_secs(2), "{took:?}");
    }

    /// TC-245: no transaction applies more than [`BATCH_SIZE`] of a held list.
    #[test]
    fn a_held_list_is_stored_in_tries_of_the_batch_size_and_in_order() {
        let dir = tempfile::tempdir().expect("temp");
        let (conn, other) = session_index(dir.path());
        let sizes: Arc<std::sync::Mutex<Vec<usize>>> = Arc::default();
        let seen = Arc::clone(&sizes);
        // The writer, so that each try can be asked whether the list is still held.
        let asks: Arc<std::sync::OnceLock<WriterHandle>> = Arc::default();
        let held_at: Arc<std::sync::Mutex<Vec<bool>>> = Arc::default();
        let (ask, answers) = (Arc::clone(&asks), Arc::clone(&held_at));
        let options = ActorOptions {
            commit_observer: Some(CommitObserver::new(move |batch| {
                seen.lock().expect("sizes").push(batch.ops);
                if let Some(writer) = ask.get() {
                    answers.lock().expect("answers").push(writer.holding());
                }
            })),
            ..ActorOptions::default()
        };
        let actor = IndexActor::with_options(conn, options);
        let writer = actor.handle();
        writer.flush().expect("the writer's start-up work");
        assert!(asks.set(writer.clone()).is_ok());
        actor.fault_injector().fail_every_commit_with(13);
        let held = actor.fault_injector().hold();
        for n in 0..1300 {
            writer
                .submit_blocking(asset(&format!("{n:04}.pdf")))
                .expect("submit");
        }
        drop(held);
        assert!(writer.flush().is_err());
        actor.fault_injector().stop_failing();
        writer.flush().expect("stored before the answer");

        assert_eq!(*sizes.lock().expect("sizes"), [512, 512, 276]);
        // Not until the list is empty.
        assert_eq!(*held_at.lock().expect("answers"), [true, true, true]);
        assert!(!writer.holding());
        assert_eq!(count(&other, "SELECT count(*) FROM notes"), 1300);
        let out_of_order = "SELECT count(*) FROM notes a JOIN notes b
                              ON a.id < b.id AND a.path > b.path";
        assert_eq!(count(&other, out_of_order), 0);
    }

    /// A writer that stopped with a batch held holds nothing.
    #[test]
    fn a_stopped_writer_answers_a_submit_that_it_has_stopped() {
        let dir = tempfile::tempdir().expect("temp");
        let (conn, _other) = session_index(dir.path());
        let actor = IndexActor::with_connection(conn);
        let writer = actor.handle();
        actor.fault_injector().fail_every_commit_with(13);
        writer.submit_blocking(asset("a.pdf")).expect("submit");
        assert!(writer.flush().is_err());
        assert!(writer.holding());
        drop(actor);

        assert_eq!(
            writer.submit(asset("b.pdf")),
            Err(IndexError::WriterStopped)
        );
        assert!(!writer.holding());
        assert_eq!(writer.status().troubles().batch, None);
    }

    /// TC-216: what was queued before the hold does not make a close wait for the lock
    /// once each.
    #[test]
    fn closing_behind_a_queue_of_operations_under_a_lock_stays_bounded() {
        let dir = tempfile::tempdir().expect("temp");
        let (conn, other) = session_index(dir.path());
        let actor = IndexActor::with_connection(conn);
        let writer = actor.handle();
        writer.flush().expect("the writer's start-up work");
        other.execute_batch("BEGIN IMMEDIATE").expect("lock");
        writer.submit(asset("a.pdf")).expect("submit");
        until("the batch was not held", || writer.holding());

        let held = actor.fault_injector().hold();
        for n in 0..600 {
            writer
                .submit_blocking(asset(&format!("{n}.pdf")))
                .expect("queued");
        }
        let closer = writer.clone();
        let close = std::thread::spawn(move || closer.close_clean());
        std::thread::sleep(Duration::from_millis(200));
        let started = Instant::now();
        drop(held);
        assert!(close.join().expect("close").is_err());
        let took = started.elapsed();
        assert!(took < Duration::from_secs(3), "closing took {took:?}");
        assert_eq!(count(&other, "SELECT clean_close FROM index_meta"), 0);
        other.execute_batch("ROLLBACK").expect("unlock");
    }

    /// TC-218: a lock that no batch met costs no attempt, however long it lasts.
    #[test]
    fn a_lock_on_the_extraction_write_uses_up_no_attempts() {
        let dir = tempfile::tempdir().expect("temp");
        let (conn, other) = session_index(dir.path());
        conn.busy_timeout(Duration::from_millis(50))
            .expect("timeout");
        let actor = IndexActor::with_connection(conn);
        let writer = actor.handle();
        writer.submit(asset("a.pdf")).expect("submit");
        writer.flush().expect("flush");
        other.execute_batch("BEGIN IMMEDIATE").expect("lock");

        let extractor = Arc::new(Counting::default());
        let queue = extraction_queue(dir.path(), writer.clone(), extractor.clone());
        let attempts = crate::extraction::MAX_ATTEMPTS as usize;
        until("given up", || extractor.calls() > attempts);
        assert!(!writer.holding(), "there was no batch");
        other.execute_batch("ROLLBACK").expect("unlock");
        until("the asset was not extracted", || {
            count(
                &other,
                "SELECT count(*) FROM assets WHERE extract_state = 'pending'",
            ) == 0
        });
        queue.shutdown();
    }

    /// TC-218: a store that cannot be written fails at once. No attempt is counted, and
    /// the pause starts at its floor and doubles.
    #[test]
    fn a_write_that_fails_at_once_is_retried_further_and_further_apart() {
        let dir = tempfile::tempdir().expect("temp");
        let (conn, _other) = session_index(dir.path());
        let actor = IndexActor::with_connection(conn);
        actor.handle().submit(asset("a.pdf")).expect("submit");
        actor.shutdown().expect("shutdown");
        let conn = schema::open(&crate::index_path(dir.path())).expect("open");
        conn.execute_batch("PRAGMA query_only = ON")
            .expect("read-only");
        let actor = IndexActor::with_connection(conn);

        let extractor = Arc::new(Counting::default());
        let started = Instant::now();
        let queue = extraction_queue(dir.path(), actor.handle(), extractor.clone());
        let attempts = crate::extraction::MAX_ATTEMPTS as usize;
        until("given up", || extractor.calls() > attempts);
        // 100, 200, 400 and 800 ms between five.
        let took = started.elapsed();
        queue.shutdown();
        assert!(took >= Duration::from_millis(1500), "{took:?}");
    }

    /// One thread, and no delay of its own between tries.
    fn extraction_queue(
        dir: &Path,
        writer: WriterHandle,
        extractor: Arc<Counting>,
    ) -> crate::ExtractionQueue {
        let options = crate::QueueOptions {
            workers: 1,
            retry_after: Duration::ZERO,
            on_off: None,
        };
        crate::ExtractionQueue::start(dir, writer, extractor, options).expect("queue")
    }

    #[test]
    fn a_failed_commit_leaves_the_batch_for_the_next_command_and_does_not_kill_the_writer() {
        // The route the unreachability analysis missed. commit clears `pending` at its
        // end, so an error before that returns with the batch still in hand and the
        // next command meets a non-empty queue. An earlier version asserted that could
        // not happen; the assertion panicked the writer thread here, in every debug
        // build, at the moment the index was already in trouble.
        //
        // What must be true instead: the failure reaches the caller that provoked it,
        // the actor stays alive, the next command drains what was left, and no work is
        // lost.
        //
        // The fault is scoped to this actor (task #28): earlier this was a
        // process-wide static, and cargo runs a crate's unit tests concurrently by
        // default, so any other test's actor reaching `commit` first could consume
        // the flag this test had just armed, before this actor's own writer thread
        // ever saw it — a test that fails for a reason that says nothing about the
        // code, and only some of the time.
        // File-backed rather than in-memory, so a second connection can observe what
        // the actor has committed between one command and the next. That is what makes
        // the drain observable: with it removed, resolve_links returns Ok(0) either
        // way, because an empty links table resolves to nothing whether or not the
        // batch was applied first.
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("index.db");
        let conn = schema::open(&path).expect("open");
        schema::bootstrap(&conn).expect("bootstrap");
        let actor = IndexActor::with_connection(conn);
        let writer = actor.handle();

        // Armed before the submit, not after (task #67): a quiet writer commits an
        // `Apply` the moment it arrives, so arming after raced the writer thread and,
        // under load, lost -- the batch committed cleanly and the flush had nothing to
        // fail. See `FaultInjector::fail_until_a_flush_fails` for why this order holds
        // under every interleaving.
        actor.fault_injector().fail_until_a_flush_fails();
        writer.submit(asset("assets/a.pdf")).expect("submit");

        let failed = writer.flush();
        assert!(
            matches!(failed, Err(IndexError::Corrupt { .. })),
            "the injected failure was not reported to the caller: {failed:?}"
        );

        // The batch is still in hand. A command arriving now must drain it rather than
        // run against an index missing the work — and must not find a dead actor.
        let resolved = writer.resolve_links();
        assert!(
            !matches!(resolved, Err(IndexError::WriterStopped)),
            "the writer died on a failed commit; the caller was told the actor had              stopped when it had only failed a transaction"
        );
        assert!(resolved.is_ok(), "{resolved:?}");

        // The work the failed commit was carrying is in the index by now, because
        // resolve_links drained it first. Read it through a separate connection: this
        // is the assertion that fails if the drain is removed.
        let reader = schema::open(&path).expect("reader");
        let notes: i64 = reader
            .query_row("SELECT count(*) FROM notes", [], |row| row.get(0))
            .expect("count");
        assert_eq!(
            notes, 1,
            "the batch left in hand by the failed commit was not applied by the next              command; the work is still queued and a bulk load would have run without it"
        );

        actor.shutdown().expect("shutdown");
    }

    #[test]
    fn a_failed_commit_reports_nothing_and_the_batch_reports_once_it_lands() {
        // A batch left in hand by a failed commit is not announced (nothing changed); the
        // commit that finally applies it is, once.
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("index.db");
        let conn = schema::open(&path).expect("open");
        schema::bootstrap(&conn).expect("bootstrap");
        let seen = Arc::new(std::sync::Mutex::new(Vec::<CommittedBatch>::new()));
        let sink = Arc::clone(&seen);
        let actor = IndexActor::with_options(
            conn,
            ActorOptions {
                commit_observer: Some(CommitObserver::new(move |batch| {
                    sink.lock().expect("lock").push(batch);
                })),
                ..ActorOptions::default()
            },
        );
        let writer = actor.handle();

        actor.fault_injector().fail_until_a_flush_fails();
        writer.submit(asset("assets/a.pdf")).expect("submit");
        assert!(writer.flush().is_err(), "the injected failure");
        assert!(
            seen.lock().expect("lock").is_empty(),
            "a failed commit was reported"
        );

        writer.flush().expect("the retry commits it");
        let seen = seen.lock().expect("lock");
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].ops, 1);
        drop(seen);
        actor.shutdown().expect("shutdown");
    }

    #[test]
    fn a_batch_rolled_back_after_its_statements_reports_nothing() {
        // The failure the other two tests cannot reach: it happens inside the open
        // transaction, after the statements ran. A call placed before COMMIT would
        // report here.
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("index.db");
        let conn = schema::open(&path).expect("open");
        schema::bootstrap(&conn).expect("bootstrap");
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&count);
        let actor = IndexActor::with_options(
            conn,
            ActorOptions {
                commit_observer: Some(CommitObserver::new(move |_| {
                    counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                })),
                ..ActorOptions::default()
            },
        );
        actor.fault_injector().fail_inside_transaction();
        let writer = actor.handle();
        writer.submit(asset("assets/a.pdf")).expect("submit");
        assert!(writer.flush().is_err());
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 0);
        let reader = schema::open(&path).expect("reader");
        let rows: i64 = reader
            .query_row("SELECT count(*) FROM notes", [], |row| row.get(0))
            .expect("count");
        assert_eq!(rows, 0, "the rolled-back statements were visible");
        drop(actor);
    }

    #[test]
    fn a_failing_commit_with_nobody_waiting_reports_nothing() {
        let dir = tempfile::tempdir().expect("temp");
        let conn = schema::open(&dir.path().join("index.db")).expect("open");
        schema::bootstrap(&conn).expect("bootstrap");
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&count);
        let actor = IndexActor::with_options(
            conn,
            ActorOptions {
                commit_observer: Some(CommitObserver::new(move |_| {
                    counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                })),
                ..ActorOptions::default()
            },
        );
        actor.fault_injector().fail_every_commit();
        let writer = actor.handle();
        writer.submit(asset("assets/a.pdf")).expect("submit");
        assert!(writer.flush().is_err());
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 0);
        drop(actor);
    }
}
