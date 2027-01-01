//! The save-to-index path (NFR-PRF-03).
//!
//! # Which interval NFR-PRF-03's 50 ms governs
//!
//! There are two paths into the index and they belong to different requirements.
//!
//! A save made *in Serat* goes bytes → hash → parse → writer, with no watcher and no
//! debounce. That is what [`IndexHandle::apply`] serves and what NFR-PRF-03's 50 ms
//! governs. It is not a shortcut for benchmarking: architecture
//! §3.2 requires it, because echo suppression drops the watcher event for our own
//! write — an index fed only by the watcher would never index a note saved in Serat
//! at all.
//!
//! An *external* change goes through the watcher's 150 ms coalescing window (§3.1
//! step 1) before any of this runs. That interval is FR-VLT-04's, whose criterion is
//! 500 ms, and no amount of fast code brings it under 50 ms because the delay exists
//! before the code runs.
//!
//! Both are reported. A gate number that does not say which one it is means nothing.

use crate::in_use::Removal;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serat_core::{
    EchoGuard, IndexError, IndexOp, IndexWriter, LoadedNote, NoteKind, NoteParser, NoteSource,
    ParseError, UnreadReason, VaultPath,
};

use crate::schema;
use crate::writer::{ActorOptions, CommitObserver, DEFAULT_QUEUE_DEPTH, IndexActor, WriterHandle};

/// Size a parse pool at cores minus one.
///
/// Architecture §2.2. Leaving a core free is what keeps the UI responsive during a
/// rebuild — parsing is pure and CPU-bound, so a pool sized to every core competes
/// with the thread the user is typing on, and design goal 2 says nothing may block the
/// keystroke.
///
/// Sizing logic only: this crate's `rebuild()` does not currently run parsing across a
/// pool built from this (its own `index_one` is sequential — a separate, already-
/// merged implementation of I4 that this branch does not revisit). Kept because the
/// number is architecture's answer regardless of who builds the pool, and a future
/// caller — most plausibly whoever wires a real `NoteParser` in task #8/I3 and revisits
/// NFR-PRF-04 — needs it unchanged from what §2.2 specifies.
#[must_use]
pub fn parse_pool_threads() -> usize {
    std::thread::available_parallelism()
        .map(|cores| cores.get().saturating_sub(1).max(1))
        .unwrap_or(1)
}

/// [`IndexHandle::rebuild_in_place`] failed.
#[derive(Debug)]
pub struct RebuildFailed {
    /// Why.
    pub error: IndexError,
    /// The old handle, when nothing had been stopped or removed yet.
    pub kept: Option<Box<IndexHandle>>,
}

impl std::fmt::Display for RebuildFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.error.fmt(f)
    }
}

impl std::error::Error for RebuildFailed {}

impl From<IndexError> for RebuildFailed {
    fn from(error: IndexError) -> Self {
        Self { error, kept: None }
    }
}

/// An open index, kept open across saves.
///
/// Holds the writer actor so that a save does not pay to open a database. That is most
/// of what makes 50 ms plausible: opening SQLite, applying pragmas and checking the
/// schema costs more than the work of one note.
#[derive(Debug)]
pub struct IndexHandle {
    actor: IndexActor,
    index_dir: PathBuf,
    after_unclean_shutdown: bool,
    /// Installed at open and handed to every actor this handle starts, so the one a
    /// runtime rebuild makes reports to it as well (ADR-0020 decision 3).
    commit_observer: Option<CommitObserver>,
    /// [`IndexHandle::distrust`].
    distrusted: bool,
    /// The cross-process writer lock (task #154). Declared last so it is released after
    /// the actor has stopped and closed its connection.
    _lock: crate::lock::IndexLock,
}

impl IndexHandle {
    /// Open (or create) the index in `index_dir` and start its writer.
    ///
    /// # Errors
    ///
    /// [`IndexError::Sqlite`] if the database cannot be opened or created;
    /// [`IndexError::HeldByAnotherProcess`] if another writer holds the index (task #154).
    pub fn open(index_dir: &Path) -> Result<Self, IndexError> {
        Self::with_queue_depth(index_dir, DEFAULT_QUEUE_DEPTH)
    }

    /// As [`IndexHandle::open`], with a [`CommitObserver`] the writer calls after each
    /// committed non-bulk batch. Survives [`IndexHandle::rebuild_in_place`].
    ///
    /// # Errors
    ///
    /// As [`IndexHandle::open`].
    pub fn open_observed(
        index_dir: &Path,
        commit_observer: Option<CommitObserver>,
    ) -> Result<Self, IndexError> {
        let lock = crate::lock::IndexLock::acquire(index_dir)?;
        Self::open_locked(index_dir, DEFAULT_QUEUE_DEPTH, lock, commit_observer)
    }

    /// As [`IndexHandle::open`], with a queue of a given depth.
    ///
    /// # Errors
    ///
    /// As [`IndexHandle::open`].
    pub fn with_queue_depth(index_dir: &Path, queue_depth: usize) -> Result<Self, IndexError> {
        let lock = crate::lock::IndexLock::acquire(index_dir)?;
        Self::open_locked(index_dir, queue_depth, lock, None)
    }

    /// Open with the writer lock already held, so `open_or_rebuild` and
    /// `rebuild_in_place` keep one lock across their rebuild and this open.
    pub(crate) fn open_locked(
        index_dir: &Path,
        queue_depth: usize,
        lock: crate::lock::IndexLock,
        commit_observer: Option<CommitObserver>,
    ) -> Result<Self, IndexError> {
        let path = crate::index_path(index_dir);
        crate::lock::create_index_dir(index_dir)?;
        let conn = schema::open(&path)?;
        schema::bootstrap_if_empty(&conn)?;
        let after_unclean_shutdown = !schema::begin_session(&conn)?;
        Ok(Self {
            actor: IndexActor::with_options(
                conn,
                ActorOptions {
                    capacity: queue_depth,
                    commit_observer: commit_observer.clone(),
                    ..ActorOptions::default()
                },
            ),
            index_dir: index_dir.to_path_buf(),
            after_unclean_shutdown,
            commit_observer,
            distrusted: false,
            _lock: lock,
        })
    }

    /// Whether the previous session did not close the index cleanly (task #14).
    ///
    /// True means a commit may have been lost to a power cut, because the index side of
    /// a save does no fsync (architecture §3.1.1 item 6). The catch-up always compares mtimes whatever this
    /// says ([`crate::external::CatchUp`]); this is kept as a diagnostic.
    /// True for a freshly created index too, which is harmless: it holds nothing to
    /// be stale. Fixed at open; the marker itself is cleared as this handle opens and
    /// set again by [`IndexHandle::close`].
    #[must_use]
    pub fn opened_after_unclean_shutdown(&self) -> bool {
        self.after_unclean_shutdown
    }

    /// `index_meta.caught_up_from_ms`: the wall-clock time (ms) at which the last
    /// completed catch-up took as its window start (immediately before the watcher was
    /// armed), or the rebuild that built this index (before its walk); ADR-0015 section
    /// 2. 0 for
    /// an index no catch-up has finished on. Diagnostic; the catch-up reads it itself.
    ///
    /// # Errors
    ///
    /// [`IndexError::Sqlite`] if the database cannot be opened or the row is missing.
    pub fn caught_up_from_ms(&self) -> Result<i64, IndexError> {
        let conn = schema::open(&crate::index_path(&self.index_dir))?;
        conn.query_row(
            "SELECT caught_up_from_ms FROM index_meta WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .map_err(schema::sqlite)
    }

    /// A writer handle, for callers that want to submit without waiting.
    ///
    /// F-40's guard — that `submit_blocking` cannot be reached because it is off
    /// `IndexWriter` — protects a caller holding `&dyn IndexWriter`, which is what
    /// [`apply`] takes. It does **not** protect a caller holding the concrete
    /// `WriterHandle` this method returns: `submit_blocking` is a public inherent
    /// method on `WriterHandle` itself (code-reviewer, reviewing #90's adoption of
    /// the clone-then-drop-the-lock pattern this method exists for). Nothing here
    /// needs to change today — the trait boundary is exactly as strong as claimed
    /// for a caller that passes the handle straight to `apply`, and every current
    /// caller does — but a save path that instead reaches for `submit_blocking` on
    /// the handle it got from here would be F-19 on a third path, and the type
    /// system would not stop it. The type is public for a reason: it is also how
    /// `rebuild()` reaches `submit_blocking` on purpose. What stops the save path
    /// from doing the same is this comment, not the compiler.
    #[must_use]
    pub fn writer(&self) -> WriterHandle {
        self.actor.handle()
    }

    /// The WAL checkpointer's facts (task #56): the pinned-WAL size, when there is one,
    /// and its counters. Reads atomics only, so a status poll may call it.
    ///
    /// The checkpointer lives and dies with this handle: dropping the handle (vault
    /// close) stops its thread after the writer's last commit.
    #[must_use]
    pub fn wal_health(&self) -> std::sync::Arc<crate::checkpoint::WalHealth> {
        self.actor.wal_health()
    }

    /// The seam that holds a batch before its `COMMIT`, for tests. A handle made by
    /// [`IndexHandle::rebuild_in_place`] has its own; fetch it again.
    #[cfg(any(test, feature = "test-hooks"))]
    #[must_use]
    pub fn commit_gate(&self) -> crate::writer::CommitGate {
        self.actor.commit_gate()
    }

    /// The writer's fault injector, for tests of a write that fails.
    #[cfg(any(test, feature = "test-hooks"))]
    #[must_use]
    pub fn fault_injector(&self) -> crate::writer::FaultInjector {
        self.actor.fault_injector()
    }

    /// What is wrong with this handle's writer, if anything (architecture 3.1.2,
    /// rule 6). A rebuild in place makes a new writer and with it a new one.
    #[must_use]
    pub fn writer_status(&self) -> std::sync::Arc<crate::WriterStatus> {
        self.writer().status()
    }

    /// Where the index lives.
    #[must_use]
    pub fn index_dir(&self) -> &Path {
        &self.index_dir
    }

    /// How many files are listed but not stored locally (`notes.local = 0`), for
    /// `IndexStatus::not_local` (ADR-0018 item 10).
    ///
    /// # Errors
    ///
    /// [`IndexError::Sqlite`] if the database cannot be read.
    pub fn not_local_count(&self) -> Result<u32, IndexError> {
        let conn = schema::open(&crate::index_path(&self.index_dir))?;
        let count: i64 = conn
            .query_row("SELECT count(*) FROM notes WHERE local = 0", [], |row| {
                row.get(0)
            })
            .map_err(schema::sqlite)?;
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    /// How many rows `notes` holds — the count `IndexState::Ready`'s own invariant
    /// already trusts, not one recomputed here.
    ///
    /// Reads `index_meta.note_count` directly rather than `count(*) FROM notes`: the
    /// two are already asserted equal on every open by `schema::inspect`'s
    /// `CountMismatch` check (a disagreement between them means a torn transaction,
    /// not a live vault), so recomputing would spend a table scan re-deriving a number
    /// the open check already stands behind. `count(*)` includes assets as well as
    /// notes (`apply::sync_note_count`'s query has no `kind` filter), which is what
    /// `contracts/ipc.rs`'s `IndexState::Ready.note_count` documents itself as.
    ///
    /// A short-lived read connection rather than the writer (ADR-0001): a plain
    /// `SELECT` needs none of the single-writer's ordering guarantees, and routing it
    /// through the writer's channel would be a round trip to answer a question the
    /// writer has no better view of than any other connection does.
    ///
    /// # Errors
    ///
    /// [`IndexError::Sqlite`] if the database cannot be opened or the row is missing —
    /// the latter should not happen against an index `schema::inspect` reported
    /// `Ready`, since `index_meta` always has exactly one row (`schema/001_init.sql`).
    pub fn note_count(&self) -> Result<u32, IndexError> {
        let path = crate::index_path(&self.index_dir);
        let conn = schema::open(&path)?;
        let count: i64 = conn
            .query_row(
                "SELECT note_count FROM index_meta WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .map_err(schema::sqlite)?;
        // Saturating rather than erroring: a vault holding more than u32::MAX notes
        // is not a case this contract needs to represent faithfully, only harmlessly.
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    /// Index one note. Submits and returns; it does **not** wait.
    ///
    /// This is the save path of architecture §3.1.1, and not waiting is the whole of
    /// it. The UI reports "saved" when the rename completes and learns "indexed" from
    /// `index.changed`; a save that blocked on the writer would put the index back on
    /// the keystroke path, which design goal 2 forbids.
    ///
    /// There is deliberately no `apply_and_wait`. It would be a barrier called once
    /// per note rather than once per phase, and — the reason that actually settles it —
    /// `apply_and_wait()` reads like a write with the wait hidden inside it, one
    /// copy-paste away from the path where waiting is forbidden. A caller that must
    /// wait writes `apply(...)` then `writer().flush()`, which shows the wait at the
    /// call site. That is the benchmark harness's business, not the product's.
    ///
    /// It reads through `source` rather than taking bytes, because the hash is what
    /// the index stores and what both the hash gate and the stale guard compare; a
    /// caller passing bytes would have to hash them itself, and then two places would
    /// define what a note's identity is.
    ///
    /// `echo` is a separate trait object rather than a fourth thing `source` knows how
    /// to do (F-210): once — and only once — the submit below is accepted,
    /// [`EchoGuard::record_echo`] is called with the hash just indexed, so the watcher
    /// recognises the write that produced it and drops the event instead of reindexing
    /// what this call already indexed. Recording only *after* a successful submit is
    /// F-224's resolution to F-196/F-219/F-222: recording before the write could
    /// suppress the only event that would ever have indexed the note, if the submit
    /// that followed was then refused. Late recording removes that race rather than
    /// narrowing it — a refused submit records nothing here, so the watcher's own
    /// event carries the save instead, and a watcher event that wins a race against
    /// this call merely indexes the same note a moment early, which is safe because
    /// `upsert_note` is delete-then-insert by path.
    ///
    /// # Errors
    ///
    /// [`IndexError::QueueFull`] if the writer is behind — ordinary backpressure. No
    /// special recovery is needed on this path any more: nothing was recorded, so the
    /// watcher's own event for this write, whenever it arrives, indexes it normally.
    /// [`IndexError::WriterStopped`] if the writer is gone.
    ///
    /// # Links resolve on this path too (task #13, closing F-244)
    ///
    /// `upsert_note` is delete-then-insert, and `ON DELETE CASCADE` plus
    /// `links.dst_note`'s `ON DELETE SET NULL` (schema/001_init.sql) mean every save
    /// through this path used to null every inbound link to the note before
    /// re-inserting its own rows, with nothing to put them back until the next full
    /// rebuild — FR-NAV-04 (Backlinks, Must at P1), filed as F-244 and fixed as task
    /// #13. `apply::upsert_note` and `apply::upsert_asset` now each call
    /// `resolve_inbound` after re-inserting, scoped to the one note that just changed
    /// rather than the rebuild's full-table `resolve_links`, and `upsert_note` also
    /// calls `resolve_outbound` for its own just-inserted links. Both cost an indexed
    /// lookup (`ix_links_unresolved`, schema/001_init.sql) rather than a table scan,
    /// so this stays inside NFR-PRF-03's 50 ms rather than growing with vault size.
    /// A caller holding `IndexHandle` behind a lock (a `Mutex<Option<IndexHandle>>`,
    /// the shape serat-app's save path uses to keep the writer alive across saves)
    /// does not have to hold that lock for the length of this call. [`apply`] is the
    /// same body, public, taking the writer as `&dyn IndexWriter` — clone a
    /// [`WriterHandle`] out via [`IndexHandle::writer`], drop the lock, then call
    /// `apply(&writer, ...)`. `WriterHandle` is documented cheap and shareable for
    /// exactly this reason. Nothing here changes what's on `IndexWriter`:
    /// `submit_blocking` stays off the trait (F-19/F-40), so a caller holding only a
    /// `WriterHandle` still cannot reach for it, whichever route it came from.
    pub fn apply(
        &self,
        source: &dyn NoteSource,
        parser: &dyn NoteParser,
        echo: &dyn EchoGuard,
        path: &VaultPath,
    ) -> Result<(), IndexError> {
        apply(&self.actor.handle(), source, parser, echo, path)
    }

    /// Replace the index while the vault stays open: call `release`, wait for the
    /// readers, stop this handle's writer, delete the index, rebuild it from `source`,
    /// and open a new handle.
    ///
    /// **Another program may hold the file** (antivirus, backup, a sync tool), which on
    /// Windows stops its removal. That is retried for 2 s; if a file still cannot be
    /// removed and `index.db` is left, it is opened again and comes back in
    /// [`RebuildFailed::kept`] ([`crate::rebuild`] says in which order they go).
    ///
    /// **Readers are waited for.** Every connection this crate opens to read the index
    /// holds a lease, and the file is removed only when none is left, within 10 s. A
    /// reader that outlasts it fails the rebuild before anything has been stopped or
    /// removed, and this handle comes back in [`RebuildFailed::kept`] (task #389).
    ///
    /// **`release` is where a holder that keeps `index.db` open lets go**, and it runs
    /// first. serat-app
    /// passes `|| search_slot.close()` (`SearchSlot::close`, task #52): SQLite on
    /// Windows opens without delete sharing, so a search connection still open makes
    /// the rebuild's `remove_file` fail, reported as [`IndexError::InUse`]. Per-call readers are
    /// already gone by construction; the search connection is the one that lives long
    /// enough to matter. Any other runtime rebuild path must go through here, or call
    /// `SearchSlot::close()` itself before deleting the file.
    ///
    /// The old handle is consumed and does not mark a clean close: the index it
    /// described is being discarded. The caller bumps its handle epoch for the new one.
    ///
    /// `asks.confirm` is asked once the readers are gone, before the writer is stopped:
    /// the folder at the path may by now be an empty mount point, where a rebuild would
    /// make an index of nothing (#455). At a no nothing is removed, and this handle
    /// comes back in [`RebuildFailed::kept`]. It is asked again after each read that
    /// the disk refuses, and at a no there the build fails.
    ///
    /// `asks.closing` is asked only while the rebuild waits for a held batch, every
    /// 50 ms: `true` ends the wait with the batch's error (#423).
    ///
    /// # Errors
    ///
    /// [`RebuildFailed`]. **With no handle in it** (any other failure once the writer
    /// has stopped, `index.db` gone among them) the caller must fall back to
    /// `open_or_rebuild` and report the index as unavailable. The search slot must not
    /// lazily reopen the file between `release()` and the delete; hold its lock across
    /// the call.
    pub fn rebuild_in_place(
        self,
        release: &dyn Fn(),
        source: &dyn NoteSource,
        parser: &dyn NoteParser,
        vault_root: &Path,
        asks: &crate::OpenAsks<'_>,
    ) -> Result<(Self, crate::RebuildReport), RebuildFailed> {
        release();
        let db = crate::index_path(&self.index_dir);
        let removal = match Removal::take(&db, crate::in_use::LIMIT) {
            Ok(removal) => removal,
            Err(error) => {
                return Err(RebuildFailed {
                    error,
                    kept: Some(Box::new(self)),
                });
            }
        };
        if let Err(error) = (asks.confirm)() {
            // Before the handle goes back: its readers take leases again.
            drop(removal);
            return Err(RebuildFailed {
                error,
                kept: Some(Box::new(self)),
            });
        }
        let Self {
            actor,
            index_dir,
            after_unclean_shutdown,
            commit_observer,
            distrusted,
            _lock: lock,
        } = self;
        // A held batch fails its flush once more, and goes with the writer: the rebuild
        // reads every file again (#423).
        let _ = actor.shutdown();
        // The lock this handle held is kept across the rebuild and passed to the new
        // handle, so no other process can slip in between (task #154).
        if let Err(failed) = crate::rebuild::remove_index(&db) {
            // Another program holds a file, and `index.db` is still there and whole:
            // the writer closed its connection, so the index opens as it was.
            let whole = failed.db_left && matches!(failed.error, IndexError::InUse { .. });
            let kept = whole
                .then(|| {
                    Self::open_locked(&index_dir, DEFAULT_QUEUE_DEPTH, lock, commit_observer).ok()
                })
                .flatten()
                .map(|mut handle| {
                    // What this session knew of the index, not what reopening it says.
                    handle.after_unclean_shutdown = after_unclean_shutdown;
                    handle.distrusted = distrusted;
                    Box::new(handle)
                });
            // Readers wait until the old index is open again.
            drop(removal);
            return Err(RebuildFailed {
                error: failed.error,
                kept,
            });
        }
        let report = crate::rebuild::build_locked(
            &crate::rebuild::Build {
                source,
                parser,
                vault_root,
                index_dir: &index_dir,
                queue_depth: DEFAULT_QUEUE_DEPTH,
                confirm: asks.confirm,
            },
            removal,
            asks.closing,
        )?;
        Ok((
            Self::open_locked(&index_dir, DEFAULT_QUEUE_DEPTH, lock, commit_observer)?,
            report,
        ))
    }

    /// The index is known to be damaged and is being kept for now:
    /// [`IndexHandle::close`] then has the next open rebuild it (#423).
    pub fn distrust(&mut self) {
        self.distrusted = true;
    }

    /// Close the index cleanly: apply anything queued, checkpoint, and set the
    /// clean-close marker.
    ///
    /// **Call this** (serat-app: on vault close and at exit). Dropping the handle
    /// stops the writer and loses nothing, but leaves the marker cleared, so the next
    /// session reports an unclean shutdown. The marker no longer changes what the
    /// open-time catch-up does (it always compares mtimes, ADR-0015 §2 as amended);
    /// it is a diagnostic for "a commit may have been lost to a power cut".
    ///
    /// # Errors
    ///
    /// [`IndexError::WriterStopped`] if it had already died.
    pub fn close(self) -> Result<(), IndexError> {
        // The marker not being set (a pinned reader) is not an error; see
        // `WriterHandle::close_clean`.
        //
        // The checkpointer is stopped and joined FIRST (an in-flight PASSIVE finishes).
        // SQLite takes the checkpoint lock without the busy handler, so the writer's
        // TRUNCATE racing a PASSIVE would return busy at once and leave the marker
        // cleared, costing a full catch-up at the next open (task #56, S2).
        let Self {
            mut actor,
            distrusted,
            // Held until the actor has stopped.
            _lock,
            ..
        } = self;
        actor.stop_checkpointer();
        if !distrusted {
            let _marked = actor.handle().close_clean()?;
        } else if let Err(error) = actor.handle().close_distrusted() {
            // Not the close's failure: the next open checks the index instead.
            eprintln!("serat: index: the damaged index was not marked for a rebuild: {error}");
        }
        actor.shutdown()
    }
}

/// [`IndexHandle::apply`]'s body, public and taking the writer as a trait object
/// rather than requiring the whole `IndexHandle`.
///
/// Two reasons this is its own function rather than staying private, both settled
/// with code-reviewer against #90's wiring rather than assumed:
///
/// - **Splitting the writer from the handle removes a lock from the save path.** A
///   caller that must keep `IndexHandle` alive behind a `Mutex` (dropping it stops
///   the writer, so something has to own it) does not have to hold that mutex
///   across a file read, a parse and a submit — clone a [`WriterHandle`] out via
///   [`IndexHandle::writer`] (cheap; documented `Clone` on the handle itself), drop
///   the lock, and call this with the clone. `IndexHandle::apply` still exists and
///   still does the lock-free thing internally; this is for a caller who needs to
///   do it without going through a live `IndexHandle` reference at all.
/// - **Testability**, the original reason this was split out before it was public:
///   the ordering it implements — submit, then record the echo only on success —
///   can be tested against a writer that always refuses and one that always
///   accepts, deterministically and without racing the real writer thread's
///   draining speed (F-58: a test that cannot reliably reach the refusal branch
///   proves nothing about it).
///
/// Exposing this does not weaken F-19/F-40's structural guard: `submit_blocking`
/// stays off `IndexWriter`, so a caller holding a `WriterHandle` through this route
/// still cannot reach for it — no test deletion undoes that, and this function
/// gives out no new way to.
pub fn apply(
    writer: &dyn IndexWriter,
    source: &dyn NoteSource,
    parser: &dyn NoteParser,
    echo: &dyn EchoGuard,
    path: &VaultPath,
) -> Result<(), IndexError> {
    let (op, hash) = match source.load(path) {
        // Only a file that is not there has been deleted. One that exists and cannot be
        // read right now (a scanner holding it on Windows, permissions) keeps its row
        // and submits nothing, with no echo recorded, so the watcher's own event still
        // reaches the note. Nothing was indexed, so there is nothing to record.
        Err(serat_core::VaultError::NotFound { .. }) => {
            (IndexOp::Remove { path: path.clone() }, None)
        }
        // Not stored locally: the path-only row, and no echo (ADR-0018 C4, C5).
        Err(serat_core::VaultError::NotLocal {
            note_kind,
            size,
            mtime_ms,
            ..
        }) => (
            IndexOp::UpsertNotLocal {
                path: path.clone(),
                kind: note_kind,
                size,
                mtime_ms,
            },
            None,
        ),
        Err(_) => return Ok(()),
        Ok(loaded) => {
            let hash = loaded.meta.hash;
            let (op, _, _) = build_op(parser, path, loaded);
            (op, Some(hash))
        }
    };

    // submit, not submit_blocking. On the save path a full queue means the writer is
    // behind, and waiting here is precisely what design goal 2 forbids — the refusal
    // is `?`'d straight back to the caller before anything is recorded below.
    writer.submit(op)?;

    // Late recording (F-224): only once the submit above has actually been accepted.
    // See the doc comment on `IndexHandle::apply` for why "after" rather than "before"
    // is the whole fix.
    if let Some(hash) = hash {
        echo.record_echo(path, hash);
    }
    Ok(())
}

/// Turn a loaded file into the operation that indexes it. The one place a file becomes
/// an op, shared by the save path, the external-change path and the rebuild, so the
/// three cannot disagree about what a vault contains (C-02).
///
/// A note the parser refuses is indexed as a **bare row** (architecture 3.1.2 step 4,
/// task #58): `UpsertNote` with a `ParsedNote` that has only a title from the file
/// stem, and the hash of the bytes that failed so the hash gate works. The writer's
/// upsert removes the path's earlier rows first, in the same transaction, so no stale
/// blocks, fields, links or FTS rows survive an edit into a refused form. The note
/// stays listable, searchable by path and linkable. `notes.unread_reason` says why the
/// parser refused it (#402), and the upsert that reads it again clears that. The
/// returned flag says the parser refused.
///
/// A parser that **panics** on a note refuses it in the same way (#400): every path that
/// indexes comes through here, so one such note costs its own contents and not the
/// thread, the batch or the rebuild it was in. The bytes are only ever read.
///
/// The bare row holds the hash of the bytes, and an unchanged file is never parsed
/// again. So **a change that stops a parser panic bumps `INDEX_VERSION`**, as any change
/// to what is read from unchanged bytes does (ADR-0002). #400's own bump is in
/// version 20.
///
/// One short-lived state is accepted: a file an outside process is still writing in
/// place can be read half-written, refused, and held as a bare row until the next
/// event for that path re-indexes it.
pub(crate) fn build_op(
    parser: &dyn NoteParser,
    path: &VaultPath,
    loaded: LoadedNote,
) -> (IndexOp, Duration, bool) {
    match loaded.meta.kind {
        NoteKind::Asset => (
            IndexOp::UpsertAsset { meta: loaded.meta },
            Duration::ZERO,
            false,
        ),
        NoteKind::Note => {
            let parsing = Instant::now();
            // The parser keeps nothing between notes, so there is no state a panic
            // can leave half-done.
            let result = catch_unwind(AssertUnwindSafe(|| parser.parse(path, &loaded.bytes)));
            let elapsed = parsing.elapsed();
            if result.is_err() {
                eprintln!(
                    "serat: the parser failed on {}; it is indexed by name only",
                    path.as_str()
                );
            }
            let (parsed, unread) = match result {
                Ok(Ok(parsed)) => (Some(parsed), None),
                Ok(Err(ParseError::NotUtf8 { .. })) => (None, Some(UnreadReason::NotUtf8)),
                // A panic, or any other error that leaves the note without structure.
                Ok(Err(_)) | Err(_) => (None, Some(UnreadReason::ParserFailed)),
            };
            let refused = unread.is_some();
            let parsed = parsed.unwrap_or_else(|| serat_core::ParsedNote {
                title: Some(path.stem().to_owned()),
                ..serat_core::ParsedNote::default()
            });
            (
                IndexOp::UpsertNote {
                    meta: loaded.meta,
                    parsed: Box::new(parsed),
                    unread,
                },
                elapsed,
                refused,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `index_meta` says after a distrusted handle has closed.
    fn closed_distrusted(dir: &Path, before_close: impl FnOnce(&IndexHandle)) -> (String, i64) {
        let built = IndexHandle::open(dir).expect("open");
        built.writer().mark_ready("/vault", 0).expect("ready");
        built.close().expect("close");
        // A session of its own, which clears the clean-close marker as it opens.
        let mut handle = IndexHandle::open(dir).expect("open again");
        handle.distrust();
        before_close(&handle);
        // The batch a damaged index keeps is the close's error, as it was before.
        let _ = handle.close();
        crate::schema::open(&crate::index_path(dir))
            .expect("reader")
            .query_row("SELECT state, clean_close FROM index_meta", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .expect("meta")
    }

    struct Nothing;

    impl NoteSource for Nothing {
        fn entries(&self) -> Result<Vec<serat_core::SourceEntry>, serat_core::VaultError> {
            Ok(Vec::new())
        }

        fn load(&self, path: &VaultPath) -> Result<serat_core::LoadedNote, serat_core::VaultError> {
            Err(serat_core::VaultError::NotFound {
                path: path.as_str().to_owned(),
            })
        }
    }

    impl NoteParser for Nothing {
        fn parse(
            &self,
            _: &VaultPath,
            _: &[u8],
        ) -> Result<serat_core::ParsedNote, serat_core::ParseError> {
            Ok(serat_core::ParsedNote::default())
        }
    }

    /// A held batch does not keep the index from being rebuilt: damaged (11) or full
    /// (13).
    #[test]
    fn a_rebuild_in_place_succeeds_with_a_batch_held() {
        for code in [11, 13] {
            let dir = tempfile::tempdir().expect("temp");
            let handle = IndexHandle::open(dir.path()).expect("open");
            handle.writer().mark_ready("/vault", 0).expect("ready");
            handle.fault_injector().fail_every_commit_with(code);
            let path = VaultPath::new("a.pdf").expect("path");
            handle
                .writer()
                .submit_blocking(serat_core::IndexOp::Remove { path })
                .expect("submit");
            let status = handle.writer_status();
            let started = std::time::Instant::now();
            while !status.holding() {
                assert!(started.elapsed().as_secs() < 30, "not held");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let (rebuilt, _) = handle
                .rebuild_in_place(&|| {}, &Nothing, &Nothing, dir.path(), &crate::UNASKED)
                .map_err(|failed| (failed.error, failed.kept.is_some()))
                .expect("rebuilt");
            assert!(!rebuilt.writer_status().holding());
            rebuilt.close().expect("close");
        }
    }

    /// TC-229, this crate's part: the next open finds a rebuild that did not finish.
    #[test]
    fn closing_a_distrusted_handle_has_the_next_open_rebuild() {
        let dir = tempfile::tempdir().expect("temp");
        let meta = closed_distrusted(dir.path(), |handle| {
            // SQLITE_CORRUPT, over a sound file and with a batch that meets it.
            handle.fault_injector().fail_every_commit_with(11);
            let path = VaultPath::new("a.pdf").expect("path");
            handle
                .writer()
                .submit_blocking(serat_core::IndexOp::Remove { path })
                .expect("submit");
        });
        assert_eq!(meta, ("building".to_owned(), 0));
        let inspected = crate::schema::inspect(&crate::index_path(dir.path())).expect("inspect");
        assert_eq!(
            inspected,
            crate::IndexState::Unusable {
                reason: crate::UnusableReason::RebuildInterrupted
            }
        );
    }

    /// TC-229, the second case: where the write fails, the index is left to the check.
    #[test]
    fn a_distrusted_close_that_cannot_write_the_mark_leaves_the_index_ready() {
        let dir = tempfile::tempdir().expect("temp");
        let meta = closed_distrusted(dir.path(), |handle| {
            handle.fault_injector().fail_rebuild_mark();
        });
        assert_eq!(meta, ("ready".to_owned(), 0));
    }
    use serat_core::{ContentHash, NoteMeta, ParseError, ParsedNote, SourceEntry, VaultError};
    use std::sync::Mutex;

    /// A source with exactly one file, whose hash is fixed so a test can assert on it.
    struct OneFile {
        hash: ContentHash,
    }

    impl NoteSource for OneFile {
        fn entries(&self) -> Result<Vec<SourceEntry>, VaultError> {
            unimplemented!("apply never enumerates; only load")
        }

        fn load(&self, path: &VaultPath) -> Result<LoadedNote, VaultError> {
            Ok(LoadedNote {
                meta: NoteMeta {
                    path: path.clone(),
                    hash: self.hash,
                    kind: NoteKind::Note,
                    size: 0,
                    mtime_ms: 0,
                },
                bytes: b"# Note\n".to_vec(),
            })
        }
    }

    /// Parses nothing; just proves `apply` reached the submit step.
    struct TrivialParser;

    impl NoteParser for TrivialParser {
        fn parse(&self, _path: &VaultPath, _bytes: &[u8]) -> Result<ParsedNote, ParseError> {
            Ok(ParsedNote::default())
        }
    }

    /// Records every hash it is told about, so a test can assert exactly what was
    /// recorded and in what order — including "nothing".
    #[derive(Default)]
    struct SpyEcho {
        recorded: Mutex<Vec<(VaultPath, ContentHash)>>,
    }

    impl EchoGuard for SpyEcho {
        fn record_echo(&self, path: &VaultPath, hash: ContentHash) {
            self.recorded
                .lock()
                .expect("lock")
                .push((path.clone(), hash));
        }
    }

    /// A writer that refuses every submission, standing in for "the writer is behind"
    /// without racing a real writer thread's draining speed.
    struct AlwaysFull;

    impl IndexWriter for AlwaysFull {
        fn submit(&self, _op: IndexOp) -> Result<(), IndexError> {
            Err(IndexError::QueueFull { depth: 0 })
        }

        fn flush(&self) -> Result<(), IndexError> {
            Ok(())
        }
    }

    /// A writer that accepts everything, standing in for the ordinary case.
    struct AlwaysAccepts;

    impl IndexWriter for AlwaysAccepts {
        fn submit(&self, _op: IndexOp) -> Result<(), IndexError> {
            Ok(())
        }

        fn flush(&self) -> Result<(), IndexError> {
            Ok(())
        }
    }

    /// Accepts everything, and — the point of it — looks at `echo` from *inside*
    /// `submit`, so the ordering between the two calls is observable rather than
    /// merely asserted (F-243: the earlier version of this test only checked the hash
    /// ended up recorded, which is true whether recording happens before or after
    /// submit, and passed unchanged under a mutation that swapped the order).
    struct OrderingWriter<'a> {
        echo: &'a SpyEcho,
        already_recorded_at_submit_time: Mutex<bool>,
    }

    impl<'a> OrderingWriter<'a> {
        fn new(echo: &'a SpyEcho) -> Self {
            Self {
                echo,
                already_recorded_at_submit_time: Mutex::new(false),
            }
        }
    }

    impl IndexWriter for OrderingWriter<'_> {
        fn submit(&self, _op: IndexOp) -> Result<(), IndexError> {
            let already = !self.echo.recorded.lock().expect("lock").is_empty();
            *self.already_recorded_at_submit_time.lock().expect("lock") = already;
            Ok(())
        }

        fn flush(&self) -> Result<(), IndexError> {
            Ok(())
        }
    }

    fn path(text: &str) -> VaultPath {
        VaultPath::new(text).expect("path")
    }

    #[test]
    fn a_refused_submit_records_no_echo() {
        // F-196 / F-219 / F-222, closed by F-224's late recording rather than narrowed.
        // The old design recorded the hash before the write, so a submit refused here
        // would have left an entry that permanently suppressed the only event that
        // would ever have indexed this note. Under late recording, a refusal must
        // leave the echo suppressor untouched: the setup below genuinely reaches the
        // refusal branch every time, deterministically (F-58), rather than racing a
        // real writer's draining speed as `IndexHandle::with_queue_depth(dir, 1)` does
        // in the integration tests.
        let hash = ContentHash::from_bytes([9u8; 32]);
        let echo = SpyEcho::default();

        let result = apply(
            &AlwaysFull,
            &OneFile { hash },
            &TrivialParser,
            &echo,
            &path("note.md"),
        );

        assert!(
            matches!(result, Err(IndexError::QueueFull { .. })),
            "the refusal was not propagated to the caller: {result:?}"
        );
        assert!(
            echo.recorded.lock().expect("lock").is_empty(),
            "a refused submit recorded an echo; the watcher event that is now the only \
             way this save reaches the index would be suppressed for nothing"
        );
    }

    #[test]
    fn a_successful_submit_records_the_echo_after_not_before() {
        // The mirror case: once the submit is accepted, the echo must be recorded so
        // the watcher drops its own event for the write that already indexed it —
        // otherwise every save is indexed twice, once here and once by the watcher.
        //
        // F-243: asserting only that the hash ends up recorded does not test the
        // ordering the name promises — that is true whether `record_echo` runs before
        // or after `submit`. `OrderingWriter` observes the echo set from inside
        // `submit` itself, so a mutation that swapped the two calls would make this
        // fail rather than pass unchanged.
        let hash = ContentHash::from_bytes([9u8; 32]);
        let echo = SpyEcho::default();
        let writer = OrderingWriter::new(&echo);

        apply(
            &writer,
            &OneFile { hash },
            &TrivialParser,
            &echo,
            &path("note.md"),
        )
        .expect("submit");

        assert!(
            !*writer.already_recorded_at_submit_time.lock().expect("lock"),
            "the echo was recorded before submit ran, not after (F-243)"
        );
        assert_eq!(
            *echo.recorded.lock().expect("lock"),
            vec![(path("note.md"), hash)],
            "a successful submit did not record exactly the hash it indexed"
        );
    }

    #[test]
    fn a_deleted_file_records_no_echo_either() {
        // A Remove op is not a write this vault produced bytes for, so there is no
        // hash to suppress an event for — and none should be invented.
        struct Gone;
        impl NoteSource for Gone {
            fn entries(&self) -> Result<Vec<SourceEntry>, VaultError> {
                unimplemented!()
            }
            fn load(&self, path: &VaultPath) -> Result<LoadedNote, VaultError> {
                Err(VaultError::NotFound {
                    path: path.as_str().to_owned(),
                })
            }
        }

        let echo = SpyEcho::default();
        apply(
            &AlwaysAccepts,
            &Gone,
            &TrivialParser,
            &echo,
            &path("gone.md"),
        )
        .expect("remove");

        assert!(
            echo.recorded.lock().expect("lock").is_empty(),
            "a removal recorded an echo, which has no bytes to be one"
        );
    }
}
