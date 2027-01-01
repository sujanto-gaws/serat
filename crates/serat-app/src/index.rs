//! The index actor thread, and the status it publishes.
//!
//! Architecture §3.4, first row: **the main thread never opens the index.** The actor
//! opens it on its own thread (ADR-0001) and runs the 5–8ms stamp check there (task #68); the
//! shell paints with whatever state the actor has last published. No command in
//! `contracts/ipc.rs` blocks on any of it — `index_status` reads the published value
//! and returns, which is what makes it callable from a render path.
//!
//! That is the load-bearing property of the whole cold start, and it is a property of
//! *this* file: if [`StatusPublisher::status`] ever took a lock the actor holds while
//! doing work, 400 ms would stop being achievable at 20,000 notes for a reason nobody
//! would find by reading `main`.
//!
//! # What P0 has, and does not
//!
//! The thread, the channel, the published state, the throttle and the event are all
//! real and tested. The stamp check itself is written and landed — I6 is
//! `serat_index::open_or_rebuild` — and task #65 is what wires this crate to it:
//! [`SeratIndexOpen`] now constructs the one production [`serat_core::NoteSource`]
//! (`serat_vault::Vault`) and [`serat_core::NoteParser`] (`serat_parse::CommonMarkParser`)
//! `open_or_rebuild` needs and were the reason the wiring was more than a one-line
//! change. [`IndexState::Ready`] is a state the app can now genuinely reach, and
//! [`IndexState::Unavailable`] means what it says: a rebuild failed, or the index
//! could not be reopened after one succeeded. It is still never a fabricated `Ready`
//! — a shell that claimed an index it does not have would make the cold-start number
//! meaningless and would be exactly the kind of test that cannot fail.
//!
//! Task #89 closes the gap #65 deliberately left: the [`serat_index::IndexHandle`]
//! `open_or_rebuild` returns is now kept, handed back through [`IndexOpen::into_handle`]
//! into an [`IndexHandleSlot`], and `AppState::write_file` submits every save through
//! it. Before this, the app opened an index it never updated — correct exactly until
//! the first save (architecture §3.1.1, §3.2).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::ipc::{
    BehindCause, ExtractionStatus, IndexState, IndexStatus, OpeningReason, REFUSED_NAMES_CAP,
    RebuildReason,
};
use crate::startup::Startup;

/// Minimum gap between two `index://status` emissions that do not change the kind of
/// state.
///
/// Ten per second, from architecture §3.1 step 6. A rebuild that emitted per note would
/// spend its time in the IPC bridge instead of in the parser; this is the mechanism
/// that prevents it, not a politeness.
pub const THROTTLE: Duration = Duration::from_millis(100);

/// Somewhere an [`IndexStatus`] can be sent.
///
/// In the application this is `AppHandle::emit`; in a test it is a `Vec`. The
/// abstraction exists so the throttle can be tested without a running Tauri
/// application, and for no other reason.
pub trait StatusSink: Send + Sync + 'static {
    /// Deliver one status to the front end.
    fn emit(&self, status: &IndexStatus);
}

/// Holds the last published index state and emits transitions.
///
/// Two readers with different needs: the front end, which subscribes to
/// `index://status` and must not be flooded, and `index_status()`, which polls and must
/// never block. Both are served from one small mutex that is never held across any work
/// — see the module note.
pub struct StatusPublisher<S> {
    vault_id: String,
    startup: Arc<Startup>,
    sink: S,
    throttle: Duration,
    inner: Mutex<Published>,
    observer: Mutex<Option<Observer>>,
    /// The open vault's refusal log, when this publisher belongs to one. Read at the
    /// moment a status is built, so the count is never older than the poll or the
    /// emission that carries it.
    refusals: Option<serat_vault::RefusalLog>,
    /// The checkpointer's facts, once the vault's `IndexHandle` exists (task #56). Set
    /// by [`IndexActor::spawn`]'s thread; read, as atomics, whenever a status is built.
    wal: Mutex<Option<Arc<serat_index::WalHealth>>>,
    /// Set when the open that created this publisher failed after `vault://opened` had
    /// announced its id (task #90): nothing may carry that id afterwards.
    retired: std::sync::atomic::AtomicBool,
    /// The refused-name count the refusal callback last acted on, [`NOT_EMITTED`]
    /// before the first change. Lets it re-emit only when the count moved.
    last_refused: std::sync::atomic::AtomicU32,
    /// A trailing refusal-count flush is scheduled (task #144): at most one per window.
    flush_pending: std::sync::atomic::AtomicBool,
    /// How many problems the background index check found (0: none), task #69.
    check_problems: std::sync::atomic::AtomicU32,
    /// The online-only count; `u64::MAX` until the index has been read.
    not_local: std::sync::atomic::AtomicU64,
    /// 0: not behind.
    behind: std::sync::atomic::AtomicU8,
    /// `IndexStatus::vault_folder` (#399): also what says that the folder is lost.
    vault_folder: Mutex<Option<crate::ipc::VaultFolderProblem>>,
    /// One restart of the index at a time (#399): *Try again* and the folder's return.
    restarting: Mutex<()>,
    /// `u64::MAX`: not counted.
    unread_notes: std::sync::atomic::AtomicU64,
    /// The extraction queue's state, once it has been started (task #294).
    extraction: Mutex<Option<ExtractionStatus>>,
    /// Serialises building a status and handing it to the sink (task #144 review): two
    /// emitters must not each read a count and then race to the sink, or the older one can
    /// arrive last and the front end keep a stale count. Held across the sink call, which
    /// never calls back into this publisher; the state lock is taken inside it, never the
    /// other way round, and a poll takes only the state lock.
    emit_lock: Mutex<()>,
    /// See [`StatusPublisher::once_ready`].
    on_ready: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

/// Sentinel for `last_refused`: above [`REFUSED_NAMES_CAP`], so no count equals it.
const NOT_EMITTED: u32 = u32::MAX;

#[derive(Debug)]
struct Published {
    state: IndexState,
    since_process_start_ms: u64,
    last_emit: Option<Instant>,
}

/// Called for every state the actor publishes, throttled or not.
///
/// Separate from [`StatusSink`] deliberately. The sink is the *event*, and events are
/// throttled to ten per second; this is the *fact*, and the startup trace has to see
/// every one of them — a `t_usable` precondition that could be dropped by a throttle
/// would be a precondition in name only.
type Observer = Box<dyn Fn(&IndexState) + Send + Sync>;

impl<S> std::fmt::Debug for StatusPublisher<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StatusPublisher")
            .field("vault_id", &self.vault_id)
            .field("state", &self.lock().state)
            .finish_non_exhaustive()
    }
}

impl<S> StatusPublisher<S> {
    fn lock(&self) -> std::sync::MutexGuard<'_, Published> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl<S: StatusSink> StatusPublisher<S> {
    /// Start publishing for `vault_id`, in [`IndexState::Opening`].
    ///
    /// `Opening` is the state the shell paints with. §3.4 measures the open check at
    /// about two milliseconds, so it is rarely seen — but "not known yet" has to be a
    /// value the front end can render rather than a null it has to interpret.
    pub fn new(vault_id: impl Into<String>, startup: Arc<Startup>, sink: S) -> Self {
        Self::with_throttle(vault_id, startup, sink, THROTTLE)
    }

    /// As [`StatusPublisher::new`], with an explicit throttle. For tests.
    pub fn with_throttle(
        vault_id: impl Into<String>,
        startup: Arc<Startup>,
        sink: S,
        throttle: Duration,
    ) -> Self {
        let since_process_start_ms = startup.elapsed_ms() as u64;
        Self {
            vault_id: vault_id.into(),
            startup,
            sink,
            throttle,
            inner: Mutex::new(Published {
                state: IndexState::Opening { reason: None },
                since_process_start_ms,
                last_emit: None,
            }),
            observer: Mutex::new(None),
            refusals: None,
            wal: Mutex::new(None),
            retired: std::sync::atomic::AtomicBool::new(false),
            last_refused: std::sync::atomic::AtomicU32::new(NOT_EMITTED),
            flush_pending: std::sync::atomic::AtomicBool::new(false),
            check_problems: std::sync::atomic::AtomicU32::new(0),
            not_local: std::sync::atomic::AtomicU64::new(u64::MAX),
            behind: std::sync::atomic::AtomicU8::new(0),
            vault_folder: Mutex::new(None),
            restarting: Mutex::new(()),
            unread_notes: std::sync::atomic::AtomicU64::new(u64::MAX),
            extraction: Mutex::new(None),
            emit_lock: Mutex::new(()),
            on_ready: Mutex::new(None),
        }
    }

    /// Start in `Opening` with `reason` (task #117): a deferred open (task #96) says why it
    /// has no actor yet. `None` is the plain `Opening` every publisher starts in.
    #[must_use]
    pub fn with_opening_reason(self, reason: Option<crate::ipc::OpeningReason>) -> Self {
        self.lock().state = IndexState::Opening { reason };
        self
    }

    /// Count the names `refusals` holds into every status this publisher builds
    /// (`IndexStatus::refused_names`, FR-VLT-01, task #34).
    ///
    /// Without it `refused_names` is `None`, which the contract defines as "not
    /// counting" -- the right answer for a publisher with no vault behind it.
    #[must_use]
    pub fn with_refusals(mut self, refusals: serat_vault::RefusalLog) -> Self {
        self.refusals = Some(refusals);
        self
    }

    /// Re-emit the status whenever the refusal log changes (task #35): a name refused by
    /// the watcher after the open changes the count while the state stays `Ready`, and
    /// would otherwise reach a listening front end only with the next state change.
    ///
    /// Call once, right after the publisher is in its `Arc`; a no-op with no log. The
    /// callback holds the publisher weakly: the log is owned by the vault, and a reference
    /// back would make a cycle. It runs on the walk's or the watcher's thread and only
    /// builds a status and hands it to the sink, so it does not block.
    pub fn watch_refusals(self: &Arc<Self>) {
        let Some(refusals) = &self.refusals else {
            return;
        };
        let weak = Arc::downgrade(self);
        refusals.on_change(move || {
            if let Some(publisher) = weak.upgrade() {
                // The count saturates at the cap and the status carries nothing else
                // of the log, so a change that leaves it as it was (a watcher storm
                // past the cap, a changed reason) would stream identical statuses.
                let now = publisher.refused_count().unwrap_or(NOT_EMITTED);
                if publisher.last_refused.swap(now, Ordering::SeqCst) != now {
                    publisher.re_emit_throttled();
                }
            }
        });
    }

    /// [`StatusPublisher::re_emit`] through the throttle (task #144): the first change in a
    /// window emits at once; later ones in the same window schedule one trailing flush at
    /// the window's end, which emits the count as it is then, so a burst of distinct
    /// refused names (a sync tool rewriting a folder) is at most two events and the final
    /// count always lands. A retired publisher emits nothing, pending flush included.
    fn re_emit_throttled(self: &Arc<Self>) {
        let wait = {
            let inner = self.lock();
            match inner.last_emit {
                Some(last) if last.elapsed() < self.throttle => self.throttle - last.elapsed(),
                _ => Duration::ZERO,
            }
        };
        if wait.is_zero() {
            self.re_emit();
            return;
        }
        if self.flush_pending.swap(true, Ordering::SeqCst) {
            return; // a flush is already scheduled and will read the latest count
        }
        let weak = Arc::downgrade(self);
        let spawned = std::thread::Builder::new()
            .name("serat-refusal-flush".to_owned())
            .spawn(move || {
                std::thread::sleep(wait);
                if let Some(publisher) = weak.upgrade() {
                    // Cleared before the status is built: a change after this point
                    // schedules the next flush, one before it is in the count read below.
                    publisher.flush_pending.store(false, Ordering::SeqCst);
                    publisher.re_emit();
                }
            });
        if spawned.is_err() {
            // No thread: emit now rather than lose the count (goal 5).
            self.flush_pending.store(false, Ordering::SeqCst);
            self.re_emit();
        }
    }

    /// Carry the checkpointer's pinned-WAL fact into every status this publisher builds
    /// (`IndexStatus::wal_pinned_bytes`, task #56), and re-emit the status whenever the
    /// fact appears, changes or clears, because it is not part of the state and would
    /// otherwise reach a listening front end only with the next state change.
    ///
    /// The callback holds the publisher weakly: the health is owned by the index handle,
    /// and a reference back would make a cycle.
    pub fn watch_wal(self: &Arc<Self>, health: Arc<serat_index::WalHealth>) {
        let weak = Arc::downgrade(self);
        health.on_change(move || {
            if let Some(publisher) = weak.upgrade() {
                publisher.re_emit();
            }
        });
        *self
            .wal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(health);
    }

    /// The checkpointer's facts, once the vault's `IndexHandle` exists. Read-only; the
    /// `--bench-save-list` run reads it to tag each save sample (task #196).
    #[must_use]
    pub fn wal_health(&self) -> Option<Arc<serat_index::WalHealth>> {
        self.wal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The pinned-WAL size, if the checkpointer reports one. Atomics only.
    fn wal_pinned_bytes(&self) -> Option<u64> {
        self.wal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .and_then(|health| health.pinned_bytes())
    }

    /// Watch every published state, including the ones the throttle swallows.
    ///
    /// One observer; installing a second replaces the first. Called before the actor
    /// is spawned, so nothing is missed.
    pub fn on_publish(&self, observer: impl Fn(&IndexState) + Send + Sync + 'static) {
        *self
            .observer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(observer));
    }

    /// Run `then` once, after the next `Ready` has been stored and emitted, on the thread
    /// that published it. An `Unavailable` that comes first drops it.
    pub(crate) fn once_ready(&self, then: impl FnOnce() + Send + 'static) {
        *self
            .on_ready
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(then));
    }

    /// The current status, without blocking and without touching SQLite.
    ///
    /// This is `index_status()`. It reads what the actor last published and returns.
    #[must_use]
    pub fn status(&self) -> IndexStatus {
        let inner = self.lock();
        IndexStatus {
            vault_id: self.vault_id.clone(),
            state: inner.state.clone(),
            since_process_start_ms: inner.since_process_start_ms,
            refused_names: self.refused_count(),
            wal_pinned_bytes: self.wal_pinned_bytes(),
            index_check_problems: self.check_problems(),
            not_local: self.not_local(),
            behind: self.behind(&inner.state),
            vault_folder: self.vault_folder(),
            unread_notes: self.unread_notes(&inner.state),
            extraction: self.extraction(),
            root: None,
        }
    }

    /// Held from the look at the state to the `Opening` of a restart, so that two do not
    /// start side by side. Never taken with the open-vault lock held.
    pub(crate) fn restarting(&self) -> std::sync::MutexGuard<'_, ()> {
        self.restarting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// What is said of the vault's folder; `Some` while it is lost.
    pub(crate) fn vault_folder(&self) -> Option<crate::ipc::VaultFolderProblem> {
        *self
            .vault_folder
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Record what is wrong with the vault's folder, and send the status when that changes.
    pub(crate) fn set_vault_folder(&self, problem: Option<crate::ipc::VaultFolderProblem>) {
        let changed = std::mem::replace(
            &mut *self
                .vault_folder
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            problem,
        ) != problem;
        if changed {
            self.re_emit();
        }
    }

    /// Record why search is behind, or that it is not, and send the status when that
    /// changes (#423).
    pub fn set_behind(&self, cause: Option<BehindCause>) {
        let code = match cause {
            None => 0,
            Some(BehindCause::Locked) => 1,
            Some(BehindCause::DiskFull) => 2,
            Some(BehindCause::ReadOnly) => 3,
            Some(BehindCause::Other) => 4,
        };
        if self.behind.swap(code, Ordering::SeqCst) != code {
            self.re_emit();
        }
    }

    /// `IndexStatus::behind`: only a `Ready` index is said to be behind.
    fn behind(&self, state: &IndexState) -> Option<BehindCause> {
        if !matches!(state, IndexState::Ready { .. }) {
            return None;
        }
        match self.behind.load(Ordering::SeqCst) {
            1 => Some(BehindCause::Locked),
            2 => Some(BehindCause::DiskFull),
            3 => Some(BehindCause::ReadOnly),
            4 => Some(BehindCause::Other),
            _ => None,
        }
    }

    fn not_local(&self) -> Option<u32> {
        u32::try_from(self.not_local.load(Ordering::Relaxed)).ok()
    }

    /// Record what an index snapshot leaves out: the online-only files (ADR-0018 item 10)
    /// and the notes Serat could not read (#402). A changed online-only count is sent at
    /// once, with both; a change of the other alone goes through the status throttle.
    pub fn set_left_out(self: &Arc<Self>, not_local: u32, unread_notes: u32) {
        let unread = u64::from(unread_notes);
        let unread_changed = self.unread_notes.swap(unread, Ordering::SeqCst) != unread;
        if self.not_local.swap(u64::from(not_local), Ordering::Relaxed) != u64::from(not_local) {
            self.re_emit();
        } else if unread_changed {
            self.re_emit_throttled();
        }
    }

    /// `IndexStatus::unread_notes`: only a `Ready` index has one. The count is stored
    /// whatever the state, because the first snapshot can arrive before `Ready` is.
    fn unread_notes(&self, state: &IndexState) -> Option<u32> {
        if !matches!(state, IndexState::Ready { .. }) {
            return None;
        }
        u32::try_from(self.unread_notes.load(Ordering::SeqCst)).ok()
    }

    fn extraction(&self) -> Option<ExtractionStatus> {
        self.extraction
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Record the extraction queue's state and, if it changed, re-emit the status: it is
    /// not part of the index state (task #294).
    pub fn set_extraction(&self, status: ExtractionStatus) {
        let old = self
            .extraction
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .replace(status.clone());
        if old != Some(status) {
            self.re_emit();
        }
    }

    /// Say nothing of extraction from the next status on.
    pub fn clear_extraction(&self) {
        *self
            .extraction
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    fn check_problems(&self) -> Option<u32> {
        match self.check_problems.load(Ordering::Relaxed) {
            0 => None,
            n => Some(n),
        }
    }

    /// Record that the background index check found `problems` (or, with `None`, that the
    /// rebuild it led to has finished), and re-emit the status: the fact is not part of the
    /// state and would otherwise reach a listening front end only with the next state change
    /// (task #69). Zero is "none".
    pub fn set_check_problems(&self, problems: Option<u32>) {
        self.check_problems
            .store(problems.unwrap_or(0), Ordering::Relaxed);
        self.re_emit();
    }

    /// `RefusalLog::len()`, saturating at [`REFUSED_NAMES_CAP`]; `None` with no log.
    ///
    /// `len()` is the count of distinct stored paths and the length of the
    /// `refused_names` list. It is deliberately not added to `overflowed()`, which
    /// counts refusal *events* past the cap (a path refused twice counts twice) and
    /// would overstate the number of names. The log already stops storing at the
    /// same cap, so the `min` is a belt over braces: the contract's "saturates at
    /// 1000" holds even if the log's bound is later raised.
    fn refused_count(&self) -> Option<u32> {
        self.refusals.as_ref().map(|log| {
            u32::try_from(log.len())
                .unwrap_or(REFUSED_NAMES_CAP)
                .min(REFUSED_NAMES_CAP)
        })
    }

    fn emit_guard(&self) -> std::sync::MutexGuard<'_, ()> {
        self.emit_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The vault this publisher belongs to.
    #[must_use]
    pub fn vault_id(&self) -> &str {
        &self.vault_id
    }

    /// Stop emitting for good: the open this belongs to failed (task #90). Statuses
    /// already in flight on another thread are not recalled; the caller joins the actor
    /// after retiring, so none can start afterwards.
    pub fn retire(&self) {
        self.retired
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Whether [`StatusPublisher::retire`] has been called.
    #[must_use]
    pub fn is_retired(&self) -> bool {
        self.retired.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Emit the current state again, unthrottled, so a fact that is not part of the
    /// state -- the refused-name count, which the walk changes while the state stays
    /// `Ready` -- reaches a front end that only listens (invalidation, not proof:
    /// `index_status()` is still what establishes it).
    pub fn re_emit(&self) {
        if self.is_retired() {
            return;
        }
        let _emitting = self.emit_guard();
        let status = self.status();
        self.lock().last_emit = Some(Instant::now());
        if self.is_retired() {
            return;
        }
        self.sink.emit(&status);
    }

    /// Publish a new state.
    ///
    /// The stored state is updated every time, so a poll never sees a stale value. The
    /// *emission* is throttled, and only within one kind of state: a change of kind —
    /// `Opening` to `Rebuilding`, `Rebuilding` to `Ready` — is always emitted
    /// immediately, because throttling a transition is how a UI ends up showing
    /// "rebuilding" over a finished index.
    ///
    /// Returns whether an event was emitted, which is what the throttle test asserts.
    pub fn publish(&self, state: IndexState) -> bool {
        if self.is_retired() {
            return false;
        }
        let now_ms = self.startup.elapsed_ms() as u64;

        // Before the throttle, and outside the state lock: the observer records facts
        // the trace depends on, and a throttled event must not be able to hide one.
        if let Some(observer) = self
            .observer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            observer(&state);
        }
        // What was behind was the index that is going; the next tick says anew.
        if !matches!(state, IndexState::Ready { .. }) {
            self.behind.store(0, Ordering::SeqCst);
        }
        // After the observer, which stops any snapshot still on its way (#402).
        if !matches!(state, IndexState::Ready { .. }) {
            self.unread_notes.store(u64::MAX, Ordering::SeqCst);
        }

        let emitting = self.emit_guard();
        let ended = is_terminal(&state).then_some(matches!(state, IndexState::Ready { .. }));
        let status = {
            let mut inner = self.lock();
            // A change of `Opening`'s reason is a transition too: a reason that clears
            // must not be held back by the throttle (task #117).
            let transition = kind_of(&inner.state) != kind_of(&state)
                || matches!(
                    (&inner.state, &state),
                    (IndexState::Opening { reason: a }, IndexState::Opening { reason: b }) if a != b
                );
            let due = inner
                .last_emit
                .is_none_or(|last| last.elapsed() >= self.throttle);

            inner.state = state;
            inner.since_process_start_ms = now_ms;

            if !transition && !due {
                return false;
            }
            inner.last_emit = Some(Instant::now());
            IndexStatus {
                vault_id: self.vault_id.clone(),
                state: inner.state.clone(),
                since_process_start_ms: inner.since_process_start_ms,
                refused_names: self.refused_count(),
                wal_pinned_bytes: self.wal_pinned_bytes(),
                index_check_problems: self.check_problems(),
                not_local: self.not_local(),
                behind: self.behind(&inner.state),
                vault_folder: self.vault_folder(),
                unread_notes: self.unread_notes(&inner.state),
                extraction: self.extraction(),
                root: None,
            }
        };

        // Emitted outside the lock. Holding it across the IPC bridge would let a slow
        // front end block `index_status()`, which is the one thing this type promises
        // it cannot do.
        if self.is_retired() {
            return false;
        }
        self.sink.emit(&status);
        // Taken before the next publish can set another, run once that publish is free
        // to start.
        let then = ended.and_then(|ready| {
            let then = self
                .on_ready
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            then.filter(|_| ready)
        });
        drop(emitting);
        if let Some(then) = then {
            then();
        }
        true
    }
}

/// The discriminant of an [`IndexState`], for deciding what counts as a transition.
///
/// A `Rebuilding` whose `done` moved is progress; a `Rebuilding` that became `Ready` is
/// a transition. `PartialEq` on the whole value would make every progress tick a
/// transition and defeat the throttle entirely.
fn kind_of(state: &IndexState) -> u8 {
    match state {
        IndexState::Opening { .. } => 0,
        IndexState::Ready { .. } => 1,
        IndexState::Rebuilding { .. } => 2,
        IndexState::Unavailable { .. } => 3,
    }
}

/// Whether this state is the open check's *last word* — the one after which the actor
/// has nothing further to publish and its [`serat_index::IndexHandle`], if it produced
/// one, exists.
///
/// Distinct from [`kind_of`], which answers a different question (is this a transition
/// the throttle must let through). `Opening` is not terminal because the check has not
/// run; `Rebuilding` is not terminal because it is progress, and holding it back is the
/// one thing [`IndexActor::spawn`] must never do.
fn is_terminal(state: &IndexState) -> bool {
    match state {
        IndexState::Ready { .. } | IndexState::Unavailable { .. } => true,
        IndexState::Opening { .. } | IndexState::Rebuilding { .. } => false,
    }
}

/// Opening an index, as the actor thread performs it.
///
/// A trait rather than a function so the actor — the thread, the publishing, the
/// ordering — can be driven by a scripted implementation in a test. It is **not** a
/// device for avoiding a dependency edge: `serat-app` depends on `serat-index` already
/// (architecture §2.1), and the real implementation lives one type below.
pub trait IndexOpen: Send + 'static {
    /// Open the index at `index_dir` for the vault rooted at `vault_root`, publishing
    /// each state as it is reached.
    ///
    /// Runs on the actor's own thread and may block for as long as it needs to. The
    /// contract is that it publishes; it returns nothing, because nothing on the main
    /// thread is waiting for it.
    fn open(&mut self, vault_root: &Path, index_dir: &Path, publish: &dyn Fn(IndexState));

    /// [`IndexOpen::open`] for an opener that may wait (task #155): `cancelled` says the
    /// publisher was retired, so a wait should end and publish nothing more. The actor
    /// calls this one. Defaults to `open`, so every opener that never waits is unchanged.
    fn open_cancellable(
        &mut self,
        vault_root: &Path,
        index_dir: &Path,
        publish: &dyn Fn(IndexState),
        cancelled: &dyn Fn() -> bool,
    ) {
        let _ = cancelled;
        self.open(vault_root, index_dir, publish);
    }

    /// The incremental writer this opener produced, if `open` got far enough to build
    /// one. Called once, by [`IndexActor::spawn`]'s thread, immediately after `open`
    /// returns.
    ///
    /// Defaults to `None` so every existing test double keeps compiling unchanged —
    /// most of them have no real [`serat_index::IndexHandle`] to offer and do not need
    /// one, because nothing in this file's own tests submits an incremental write.
    /// [`SeratIndexOpen`] is the one implementation that overrides it.
    fn into_handle(self) -> Option<serat_index::IndexHandle>
    where
        Self: Sized,
    {
        None
    }

    /// Hand the opener the observer the writer it builds must call after each non-bulk
    /// commit (ADR-0020 decision 3). Called once, before the actor thread starts.
    /// Required, with no default, so an opener that wraps another one cannot forget to
    /// forward it and leave its vault announcing nothing; a test double that builds no
    /// writer writes `let _ = observer;`.
    fn install_commit_observer(&mut self, observer: serat_index::CommitObserver);

    /// The open vault (tasks #394 and #399): an opener that makes an index makes none in
    /// a folder that is not the vault's, as [`Vault::check_folder_and_witness`] has it.
    /// Called once, before the actor thread starts. No default, for the reason given
    /// above.
    ///
    /// [`Vault::check_folder_and_witness`]: serat_vault::Vault::check_folder_and_witness
    fn expect_folder(&mut self, vault: Arc<serat_vault::Vault>);
}

/// Whether an index may be made in the folder at `root` (architecture §3.4, rule 1).
/// Without an open vault to ask, which only a test has, a folder is enough.
///
/// # Errors
///
/// [`IndexError::VaultFolder`] for a folder that is gone or not recognised;
/// [`IndexError::Io`] for one that cannot be looked at. [`said`] has the sentence for the
/// user.
///
/// [`IndexError::VaultFolder`]: serat_core::IndexError::VaultFolder
/// [`IndexError::Io`]: serat_core::IndexError::Io
pub(crate) fn check_folder(
    root: &Path,
    vault: Option<&serat_vault::Vault>,
) -> Result<(), serat_core::IndexError> {
    let unopened = |err: &dyn std::fmt::Display| serat_core::IndexError::Io {
        message: format!("the vault folder could not be opened to check its index: {err}"),
    };
    let Some(vault) = vault else {
        let meta = std::fs::metadata(root).map_err(|err| unopened(&err))?;
        return if meta.is_dir() {
            Ok(())
        } else {
            Err(unopened(&"it is not a folder"))
        };
    };
    match vault.check_folder_and_witness("") {
        Ok(()) => Ok(()),
        Err(serat_core::VaultError::VaultFolder { problem, .. }) => {
            Err(serat_core::IndexError::VaultFolder { problem })
        }
        Err(serat_core::VaultError::Io { message, .. }) => Err(unopened(&message)),
        Err(err) => Err(unopened(&err)),
    }
}

/// What the user is told of an error of [`check_folder`]: the message alone, without the
/// words [`serat_core::IndexError`] puts before it.
fn said(error: &serat_core::IndexError) -> String {
    match error {
        serat_core::IndexError::Io { message } => message.clone(),
        other => other.to_string(),
    }
}

/// A test hook run at a point of the open, on the actor's thread.
#[cfg(test)]
#[derive(Clone)]
pub(crate) struct Hook(pub(crate) Arc<dyn Fn() + Send + Sync>);

#[cfg(test)]
impl std::fmt::Debug for Hook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Hook")
    }
}

/// Where [`AppState::write_file`](crate::state::AppState::write_file) finds the
/// [`serat_index::IndexHandle`] once the actor thread has produced one.
///
/// `Arc<Mutex<Option<..>>>` rather than a channel the caller waits on: `open_vault`
/// must return before the open check — possibly a full rebuild — has finished
/// (§3.4), so there is a real window in which a save can land before a handle exists.
/// A save in that window is not an error; it degrades to the watcher's slower path
/// (FR-VLT-04) instead of NFR-PRF-03's, because nothing recorded an echo for it —
/// design goal 5, applied to a race rather than to a missing capability.
pub type IndexHandleSlot = std::sync::Arc<Mutex<Option<serat_index::IndexHandle>>>;

/// App-owned identity of the index database a vault currently has: bumped by
/// [`IndexActor::spawn`]'s thread each time it puts a new handle in the
/// [`IndexHandleSlot`]. [`crate::reads::SearchSlot`] keys its connection on it, because
/// file metadata is not an identity (NTFS tunnelling lets a recreated `index.db`
/// inherit the old creation time).
pub type HandleEpoch = Arc<std::sync::atomic::AtomicU64>;

/// The real open check, wired to the vault and the production parser.
///
/// Architecture §3.4 specifies six ordered steps over `user_version`, `index_meta` and
/// `count(*) FROM notes`, measured at 5–8ms on the 20k fixture (task #68); every one of them
/// reads SQLite, so every one of them lives in `serat-index` (§2.1: `serat-app` owns
/// no domain logic) as [`serat_index::open_or_rebuild`]. This type is the wiring, not
/// a second copy of the check: it opens the one production [`serat_vault::Vault`] as
/// the [`serat_core::NoteSource`] and hands `open_or_rebuild` the one production
/// [`serat_parse::CommonMarkParser`] as the [`serat_core::NoteParser`], because a
/// rebuild has no other way to read or parse a note and duplicating either here would
/// be exactly the divergence §2.1 rules out.
///
/// The [`serat_index::IndexHandle`] `open_or_rebuild` returns is used here for
/// [`serat_index::IndexHandle::note_count`] — read once, to answer the one question
/// [`IndexState::Ready`] carries that `open_or_rebuild`'s status stream does not — and
/// then **kept**, in `handle` below, so [`IndexOpen::into_handle`] can hand it to the
/// actor thread that owns this opener. Task #65 dropped it here deliberately, because
/// nothing on that branch submitted incremental writes to it; task #89 is the writer,
/// and holding the handle open is what makes submitting to it possible at all.
#[derive(Debug)]
pub struct SeratIndexOpen {
    handle: Option<serat_index::IndexHandle>,
    /// Called by the writer after each non-bulk commit (ADR-0020 decision 3). The handle
    /// keeps it, so the actor a runtime rebuild starts reports to it too.
    commit_observer: Option<serat_index::CommitObserver>,
    /// How long to wait between attempts while another process holds the writer lock.
    retry_every: Duration,
    /// How long to keep trying before reporting `Unavailable`.
    retry_bound: Duration,
    /// The open vault, asked before an index is made in its folder.
    vault: Option<Arc<serat_vault::Vault>>,
    #[cfg(test)]
    after_lock: Option<Hook>,
    #[cfg(test)]
    while_waiting: Option<Hook>,
    /// Before each file a rebuild at this opening reads.
    #[cfg(test)]
    loading: Option<Hook>,
}

/// The `Unavailable` text once the wait for another holder of the index writer lock is over
/// (task #155; wording ratified by the architect). "Session", not "window": the holder can be a
/// benchmark run, another open in this process, or a lock the operating system has not released.
pub(crate) fn held_gave_up_message(bound: Duration) -> String {
    format!(
        "Another Serat session still had this vault's index open after waiting {} seconds.",
        bound.as_secs()
    )
}

/// Between attempts while another process holds the index writer lock (task #155).
pub const HELD_RETRY_EVERY: Duration = Duration::from_secs(2);

/// The longest an open waits for another process's writer lock before giving up with
/// `Unavailable` (task #155). Long enough for a crashed process's lock to be released by the
/// operating system (Windows' `LockFileEx` delay is seconds) or a benchmark run to finish;
/// short enough that a window that will never get the index says so within a minute.
pub const HELD_RETRY_BOUND: Duration = Duration::from_secs(60);

impl Default for SeratIndexOpen {
    fn default() -> Self {
        Self {
            handle: None,
            commit_observer: None,
            retry_every: HELD_RETRY_EVERY,
            retry_bound: HELD_RETRY_BOUND,
            vault: None,
            #[cfg(test)]
            after_lock: None,
            #[cfg(test)]
            while_waiting: None,
            #[cfg(test)]
            loading: None,
        }
    }
}

impl SeratIndexOpen {
    /// Shorter waits, for tests.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_retry(mut self, every: Duration, bound: Duration) -> Self {
        self.retry_every = every;
        self.retry_bound = bound;
        self
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) fn after_lock(mut self, hook: impl Fn() + Send + Sync + 'static) -> Self {
        self.after_lock = Some(Hook(Arc::new(hook)));
        self
    }

    /// Run `hook` after each attempt that found the lock held, once the wait has been
    /// published and before it sleeps.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn while_waiting(mut self, hook: impl Fn() + Send + Sync + 'static) -> Self {
        self.while_waiting = Some(Hook(Arc::new(hook)));
        self
    }
}

impl IndexOpen for SeratIndexOpen {
    fn open(&mut self, vault_root: &Path, index_dir: &Path, publish: &dyn Fn(IndexState)) {
        self.open_cancellable(vault_root, index_dir, publish, &|| false);
    }

    fn open_cancellable(
        &mut self,
        vault_root: &Path,
        index_dir: &Path,
        publish: &dyn Fn(IndexState),
        cancelled: &dyn Fn() -> bool,
    ) {
        let source = match serat_vault::Vault::open(vault_root) {
            Ok(vault) => vault,
            Err(err) => {
                // The caller already opened this same root successfully before
                // spawning the actor (`AppState::open_vault_with`); reaching this
                // arm means the directory went away or became unreadable in the
                // gap, which is design goal 5's territory, not a bug to unwrap past.
                // A folder that is gone is said with its own sentence.
                let message = match check_folder(vault_root, self.vault.as_deref()) {
                    Err(problem) => said(&problem),
                    Ok(()) => {
                        format!("the vault folder could not be opened to check its index: {err}")
                    }
                };
                publish(IndexState::Unavailable {
                    message,
                    path: index_dir.display().to_string(),
                });
                return;
            }
        };
        let parser = serat_parse::CommonMarkParser;

        // Task #155: another process holding the writer lock is a wait, not an end. Each
        // attempt publishes `Opening` first, so while waiting that plain `Opening` is
        // dropped (the reason stays on screen), and the reason is cleared once, right before
        // the first state the real open produces (the sequence architecture 3.4 states).
        let started = Instant::now();
        let waiting = std::cell::Cell::new(false);
        let cleared = std::cell::Cell::new(false);
        let clear_reason = || {
            if waiting.get() && !cleared.get() {
                cleared.set(true);
                publish(IndexState::Opening { reason: None });
            }
        };
        let unavailable = |message: String| IndexState::Unavailable {
            message,
            path: index_dir.display().to_string(),
        };
        // Task #394: asked before every attempt, because taking the lock creates
        // `.serat/`, and again once it is held.
        let refused = std::cell::RefCell::new(None);
        // serat-index asks before the lock and again under it (task #399): the hook is
        // for the second.
        #[cfg(test)]
        let asked = std::cell::Cell::new(0);
        let confirm = || {
            #[cfg(test)]
            if let Some(hook) = &self.after_lock
                && asked.replace(asked.get() + 1) == 1
            {
                (hook.0)();
            }
            check_folder(vault_root, self.vault.as_deref()).inspect_err(|error| {
                refused.replace(Some(said(error)));
            })
        };
        let result = loop {
            if let Err(error) = check_folder(vault_root, self.vault.as_deref()) {
                clear_reason();
                publish(unavailable(said(&error)));
                return;
            }
            let bulk = source.bulk();
            #[cfg(test)]
            let bulk =
                crate::state::Hooked(&bulk, self.loading.as_ref().map(|hook| Arc::clone(&hook.0)));
            #[cfg(test)]
            asked.set(0);
            let attempt = serat_index::open_or_rebuild_confirmed(
                vault_root,
                index_dir,
                &bulk,
                &parser,
                &|status| {
                    // `Ready` is deliberately not published from here: `open_or_rebuild`
                    // reaches it before the `IndexHandle` it is about to return exists
                    // (see the function's own ordering guarantee), so there is nothing to
                    // read `note_count` from yet. The real `Ready` — carrying a real count
                    // — is published below, once the handle is in hand. Skipping it here
                    // does not reorder anything §3.4 depends on: the load-bearing ordering
                    // this task must preserve is `Rebuilding` before the rebuild starts,
                    // which this closure still forwards immediately, and untouched.
                    if let Some(state) = map_open_status(status, index_dir) {
                        // `open_or_rebuild` reports `Unavailable` and then returns the error;
                        // the error arms below publish the terminal state, and an attempt
                        // that will be retried must not leave one behind.
                        if matches!(state, IndexState::Unavailable { .. })
                            || (waiting.get() && matches!(state, IndexState::Opening { .. }))
                        {
                            return;
                        }
                        clear_reason();
                        publish(state);
                    }
                },
                self.commit_observer.clone(),
                &serat_index::OpenAsks {
                    confirm: &confirm,
                    closing: cancelled,
                },
            );
            match attempt {
                Err(serat_core::IndexError::HeldByAnotherProcess { .. })
                    if started.elapsed() < self.retry_bound =>
                {
                    if !waiting.replace(true) {
                        publish(IndexState::Opening {
                            reason: Some(OpeningReason::IndexHeldByAnotherProcess),
                        });
                    }
                    #[cfg(test)]
                    if let Some(hook) = &self.while_waiting {
                        (hook.0)();
                    }
                    // In slices, so a retired publisher ends the wait promptly.
                    let wake = Instant::now() + self.retry_every;
                    while Instant::now() < wake {
                        if cancelled() {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(25).min(self.retry_every));
                    }
                    if cancelled() {
                        return;
                    }
                }
                other => break other,
            }
        };
        if let Some(message) = refused.take() {
            clear_reason();
            publish(unavailable(message));
            return;
        }

        match result {
            Ok((handle, _report)) => match handle.note_count() {
                Ok(note_count) => {
                    clear_reason();
                    publish(IndexState::Ready { note_count });
                    // Kept, not dropped (task #89): this is the handle `write_file`
                    // will submit saves through, once `into_handle` hands it on.
                    self.handle = Some(handle);
                }
                Err(err) => publish(IndexState::Unavailable {
                    message: format!(
                        "the index opened but its note count could not be read: {err}"
                    ),
                    path: index_dir.display().to_string(),
                }),
            },
            // Task #154: another Serat process (or a benchmark run) holds this vault's
            // index writer lock. Its own sentence, because the user can act on it.
            Err(serat_core::IndexError::HeldByAnotherProcess { .. }) => {
                clear_reason();
                publish(IndexState::Unavailable {
                    message: held_gave_up_message(self.retry_bound),
                    path: index_dir.display().to_string(),
                });
            }
            // A note read while the index was built met the folder's no: nothing else
            // is to be said.
            Err(err @ serat_core::IndexError::VaultFolder { .. }) => {
                clear_reason();
                publish(unavailable(err.to_string()));
            }
            Err(err) => publish(IndexState::Unavailable {
                message: format!("the index could not be opened or rebuilt: {err}"),
                path: index_dir.display().to_string(),
            }),
        }
    }

    fn into_handle(self) -> Option<serat_index::IndexHandle> {
        self.handle
    }

    fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
        self.commit_observer = Some(observer);
    }

    fn expect_folder(&mut self, vault: Arc<serat_vault::Vault>) {
        self.vault = Some(vault);
    }
}

/// Map one [`serat_index::IndexStatus`] onto the contract's [`IndexState`], or
/// `None` for the one variant this file answers itself (see [`SeratIndexOpen::open`]).
///
/// Exhaustive by construction — no wildcard arm — because `serat_index::IndexStatus`
/// and `IndexState` are deliberately the same outcomes under two names (§2.1:
/// `serat-index` may not link `contracts/`), and this match is the one place the two
/// could silently drift if a variant were ever added to one and not mapped here.
fn map_open_status(status: serat_index::IndexStatus, index_dir: &Path) -> Option<IndexState> {
    match status {
        serat_index::IndexStatus::Opening => Some(IndexState::Opening { reason: None }),
        // Task #120. Not a contract state and deliberately not one: the index is
        // usable, nothing is rebuilding, and inventing an `IndexState` for it would put
        // a transient on the wire that every consumer would have to learn to ignore.
        // It reaches a user through boot info, which is where the ruling put it, and
        // that is `serat-app`'s to wire when boot info exists -- named here rather than
        // dropped silently, because a status the shell swallows and a status nobody
        // publishes look identical from outside (F-459's own complaint).
        serat_index::IndexStatus::RootAdopted { .. } => None,
        serat_index::IndexStatus::Rebuilding { reason } => Some(IndexState::Rebuilding {
            reason: map_rebuild_reason(reason),
            // `open_or_rebuild` does not report walk/index progress yet — there is
            // no producer of it on this branch — so these are an honest "unknown",
            // not a fabricated count. A future progress-reporting task widens
            // `open_or_rebuild`'s status stream, not this mapping.
            done: 0,
            total: 0,
            walk_complete: false,
        }),
        serat_index::IndexStatus::Ready => None,
        serat_index::IndexStatus::Unavailable => Some(IndexState::Unavailable {
            message: "the rebuild of the index failed".to_owned(),
            path: index_dir.display().to_string(),
        }),
    }
}

/// Map one [`serat_index::RebuildReason`] onto the contract's [`RebuildReason`].
///
/// Exhaustive by construction, for the same reason as [`map_open_status`]:
/// `serat-index` cannot depend on `contracts/` (§2.1), so this file is the one place
/// the two enumerations are asserted to agree. `UserRequested` has no `serat_index`
/// counterpart — the open check cannot produce it, only a future manual-rebuild
/// command can — so it is not a case this match needs to cover.
fn map_rebuild_reason(reason: serat_index::RebuildReason) -> RebuildReason {
    match reason {
        serat_index::RebuildReason::NoIndex => RebuildReason::NoIndex,
        serat_index::RebuildReason::Corrupt => RebuildReason::Corrupt,
        serat_index::RebuildReason::SchemaChanged => RebuildReason::IndexVersion,
        serat_index::RebuildReason::Interrupted => RebuildReason::Interrupted,
        // The contract's variant keeps its name for now: renaming it moves a
        // `ts-rs`-generated type and a frontend string, which is architect's and
        // vue-frontend-dev's to take. `serat_index`'s side is renamed on task #120
        // because the old name asserted a rationale that is false of the case it was
        // named after -- `notes.path` is vault-relative, so a vault that moved keeps a
        // correct index. This arm is where the two disagree, and it is the only place
        // they can.
        serat_index::RebuildReason::ForeignVault => RebuildReason::VaultMoved,
    }
}

/// The index actor: one thread, owning the index, publishing what it finds.
#[derive(Debug)]
pub struct IndexActor {
    handle: Option<std::thread::JoinHandle<()>>,
    exited: Arc<AtomicBool>,
}

/// Sets its flag on drop: the thread's exit, normal or by panic.
struct ExitFlag(Arc<AtomicBool>);

impl Drop for ExitFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Actors detached past their deadline, by the vault root that holds the index they
/// may still be writing (task #96, architecture §3.4 "What a failed open leaves
/// behind"). ADR-0001's single writer: while an entry here is live, no second actor may
/// open the same `index.db`. An entry is dropped the first time it is looked up after
/// its flag has fired.
///
/// Keyed by the root's **file identity** ([`serat_vault::FileIdentity`], read once by
/// `Vault::open`; a value, no handle is kept), not by its path, so a case-insensitive
/// mount or a bind mount that reaches one directory by two names still has one key. The
/// index is always `<root>/.serat/index.db`, so one root is one index; the root is used
/// rather than `.serat` because `.serat` may not exist yet when an actor is registered.
/// Fired entries are pruned on every `register`, `live` and `live_count`.
///
/// **Limits.** The registry is per `AppState` (each owns one unless `with_detached` shares
/// it), not per process, so a second `AppState` in the same process does not see what the
/// first detached. A second *Serat process* (or a second open in this one) is stopped by the cross-process
/// writer lock, `serat_index::lock` (task #154), which refuses it with
/// `IndexError::HeldByAnotherProcess`; this registry is what supplies the wait for a
/// detached actor to finish. If a platform cannot give
/// an identity, the actor is not recorded and a log line says so.
#[derive(Debug, Default)]
pub struct DetachedWriters {
    by_root: Mutex<std::collections::HashMap<serat_vault::FileIdentity, Vec<Arc<AtomicBool>>>>,
}

impl DetachedWriters {
    /// Record an actor that has not exited.
    pub fn register(&self, root: Option<serat_vault::FileIdentity>, exited: Arc<AtomicBool>) {
        let Some(key) = root else {
            eprintln!(
                "serat: a vault root cannot be identified; a detached index thread is not recorded"
            );
            return;
        };
        let mut map = self
            .by_root
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Self::prune(&mut map);
        map.entry(key).or_default().push(exited);
    }

    fn prune(map: &mut std::collections::HashMap<serat_vault::FileIdentity, Vec<Arc<AtomicBool>>>) {
        map.retain(|_, flags| {
            flags.retain(|f| !f.load(Ordering::SeqCst));
            !flags.is_empty()
        });
    }

    /// A flag that fires when the last live detached actor on `root`'s index has
    /// exited, or `None` if none is live.
    #[must_use]
    pub fn live(&self, root: Option<serat_vault::FileIdentity>) -> Option<DetachedWait> {
        let key = root?;
        let mut map = self
            .by_root
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Self::prune(&mut map);
        Some(DetachedWait(map.get(&key)?.clone()))
    }

    /// How many detached actors are live. For tests and diagnostics.
    #[must_use]
    pub fn live_count(&self) -> usize {
        let mut map = self
            .by_root
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Self::prune(&mut map);
        map.values().map(Vec::len).sum()
    }
}

/// The detached actors a new actor on the same file must wait for.
#[derive(Debug)]
pub struct DetachedWait(Vec<Arc<AtomicBool>>);

impl DetachedWait {
    /// Whether every one of them has exited.
    #[must_use]
    pub fn done(&self) -> bool {
        self.0.iter().all(|f| f.load(Ordering::SeqCst))
    }
}

impl IndexActor {
    /// Spawn the actor.
    ///
    /// Returns as soon as the thread is created. Nothing about this call is
    /// proportional to the size of the vault, and nothing on the main thread waits for
    /// what the thread does next — which is the first row of §3.4's table, expressed as
    /// code rather than as a comment.
    ///
    /// `epoch` is bumped whenever the slot receives a handle (see [`HandleEpoch`]).
    ///
    /// Also returns an [`IndexHandleSlot`], empty until `opener` finishes and
    /// [`IndexOpen::into_handle`] fills it (task #89). The caller polls it rather than
    /// waiting on it, for the same reason the caller does not wait on this thread at
    /// all: a save that lands before the slot is filled degrades to the watcher path
    /// instead of blocking.
    ///
    /// # The terminal state is published after the slot is filled (#119, F-382)
    ///
    /// [`IndexOpen::open`] publishes `Ready` or `Unavailable` from *inside* itself, and
    /// [`IndexOpen::into_handle`] cannot run until `open` has returned. So the state
    /// that tells [`Startup::mark_index_settled`] the open check is over was, until
    /// this task, observable while the slot was still empty — F-382 named that window
    /// and called it narrow without measuring it. This thread therefore holds the last
    /// terminal state back and publishes it *after* `into_handle` has filled the slot,
    /// which turns the race into an ordering: a caller that has seen `Ready` finds a
    /// handle, because the slot write happens-before the publish on this one thread and
    /// both cross a mutex.
    ///
    /// **Intermediate states are not held back, and that constraint outranks the race
    /// it closes.** `Rebuilding` is forwarded the instant the opener publishes it, so
    /// `mark_index_settled` still fires *before* a rebuild starts and the shell still
    /// comes up on the vault that needs one most — §3.4's first precondition, and the
    /// reason written above that mark's own signature. Deferring everything until the
    /// slot was filled would make the shell wait for `Ready`, which is strictly worse
    /// than the window it would close.
    ///
    /// This does not close, and cannot close, the window a save hits *during* a
    /// rebuild. The slot is legitimately empty for the length of one, `Rebuilding`
    /// settles the mark by design, and a save landing there degrades to the watcher
    /// path — that is F-450, and it is not a defect. What is closed is the ordering
    /// between the open check's *last word* and the handle it produced.
    ///
    /// One consequence, stated rather than guarded: an opener that publishes a terminal
    /// state and then panics now leaves the published state at `Opening` instead of at
    /// that terminal state. A panicking opener already loses its handle and its thread
    /// with no recovery path, so this changes what an already-unhandled failure looks
    /// like, not whether it is handled. Neither implementation in this crate can reach
    /// it: [`SeratIndexOpen::open`] returns on every error rather than unwinding.
    ///
    /// # Errors
    ///
    /// Only if the operating system refuses to create a thread, in which case the
    /// caller publishes [`IndexState::Unavailable`] and the shell runs on as an editor.
    pub fn spawn<S: StatusSink, O: IndexOpen>(
        publisher: Arc<StatusPublisher<S>>,
        opener: O,
        vault_root: PathBuf,
        index_dir: PathBuf,
        epoch: HandleEpoch,
    ) -> std::io::Result<(Self, IndexHandleSlot)> {
        let slot: IndexHandleSlot = Arc::new(Mutex::new(None));
        let actor = Self::spawn_into(
            Arc::clone(&slot),
            publisher,
            opener,
            vault_root,
            index_dir,
            epoch,
        )?;
        Ok((actor, slot))
    }

    /// [`IndexActor::spawn`] filling a slot the caller already holds, which is what lets
    /// an actor be started *later* (task #96: after a detached one has exited) while the
    /// vault that owns the slot is already open.
    ///
    /// # Errors
    ///
    /// As [`IndexActor::spawn`].
    pub fn spawn_into<S: StatusSink, O: IndexOpen>(
        slot: IndexHandleSlot,
        publisher: Arc<StatusPublisher<S>>,
        opener: O,
        vault_root: PathBuf,
        index_dir: PathBuf,
        epoch: HandleEpoch,
    ) -> std::io::Result<Self> {
        let slot_for_thread = slot;
        let exited = Arc::new(AtomicBool::new(false));
        let exit_flag = ExitFlag(Arc::clone(&exited));
        let handle = std::thread::Builder::new()
            .name("serat-index".to_owned())
            .spawn(move || {
                // Set when this thread ends, however it ends (task #96). The captures
                // are rebound *after* the flag so they drop first -- locals drop in
                // reverse order, closure captures only after every local -- which makes
                // the flag the last thing to go even on a panic: it means "the handle
                // is closed", not merely "the thread is ending".
                let _exit = exit_flag;
                let (slot_for_thread, publisher, mut opener) = (slot_for_thread, publisher, opener);
                // The opener's last word, withheld until the slot below is filled. A
                // `RefCell` and not a `Mutex`: `publish` is a `&dyn Fn` with no `Send`
                // bound, so it cannot leave this thread, and only `open` can call it.
                let terminal: std::cell::RefCell<Option<IndexState>> =
                    std::cell::RefCell::new(None);
                opener.open_cancellable(
                    &vault_root,
                    &index_dir,
                    &|state| {
                        if is_terminal(&state) {
                            // Last one wins. Nothing in this crate publishes two, but
                            // keeping the latest is the only answer that cannot publish a
                            // state the opener has already superseded.
                            *terminal.borrow_mut() = Some(state);
                        } else {
                            publisher.publish(state);
                        }
                    },
                    &|| publisher.is_retired(),
                );
                if let Some(index_handle) = opener.into_handle() {
                    // The checkpointer lives with this handle (stopped when the slot's
                    // handle is dropped on vault close); the status carries its fact.
                    publisher.watch_wal(index_handle.wal_health());
                    *slot_for_thread
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(index_handle);
                    epoch.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                if let Some(state) = terminal.borrow_mut().take() {
                    publisher.publish(state);
                }
                // A vault that closed or failed to open while this thread was still working
                // retired the publisher before looking in the slot; the handle that
                // arrived afterwards is closed here, so the exit flag (set last, as
                // this closure's final act) means "connection closed" and not merely
                // "thread over" (task #96).
                if publisher.is_retired()
                    && let Some(handle) = slot_for_thread
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .take()
                    && let Err(err) = handle.close()
                {
                    eprintln!("serat: the index did not close cleanly: {err}");
                }
            })?;
        Ok(Self {
            handle: Some(handle),
            exited,
        })
    }

    /// The flag the actor's thread sets as it ends.
    #[must_use]
    pub fn exited(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.exited)
    }

    /// Hand an actor that may still be running to `registry` without waiting for it.
    /// Returns whether it had already finished.
    pub fn detach_into(
        &mut self,
        root: Option<serat_vault::FileIdentity>,
        registry: &DetachedWriters,
    ) -> bool {
        if self.exited.load(Ordering::SeqCst) {
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
            return true;
        }
        self.handle = None;
        registry.register(root, Arc::clone(&self.exited));
        false
    }

    /// [`IndexActor::join_within`], registering the actor in `registry` when the
    /// deadline expires (task #96).
    pub fn join_or_register(
        &mut self,
        deadline: Duration,
        root: Option<serat_vault::FileIdentity>,
        registry: &DetachedWriters,
    ) -> bool {
        if self.join_within(deadline) {
            return true;
        }
        registry.register(root, Arc::clone(&self.exited));
        false
    }

    /// Wait, at most `deadline`, for the actor to finish; past it the thread is
    /// detached and `false` is returned. A failed open uses this (task #90): the
    /// publisher is retired first so nothing further is emitted, but a detached actor
    /// may still be inside a synchronous rebuild and writing `index.db` -- that residue
    /// is accepted rather than holding `opening` (and so a window close) for a whole
    /// rebuild.
    pub fn join_within(&mut self, deadline: Duration) -> bool {
        let Some(handle) = self.handle.take() else {
            return true;
        };
        let limit = Instant::now() + deadline;
        while !handle.is_finished() {
            if Instant::now() >= limit {
                eprintln!("serat: the index thread did not stop within {deadline:?}; detached");
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = handle.join();
        true
    }

    /// Wait for the actor to finish, unbounded. Tests only: nothing a user waits on may
    /// call it.
    #[cfg(test)]
    pub fn join(&mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// The index directory for a vault: `.serat/` under the root (C-02 — disposable).
#[must_use]
pub fn index_dir_for(vault_root: &Path) -> PathBuf {
    vault_root.join(".serat")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::RebuildReason;

    /// Collects everything emitted, so the throttle can be counted.
    #[derive(Clone, Default)]
    struct Recorder(Arc<Mutex<Vec<IndexStatus>>>);

    impl Recorder {
        fn taken(&self) -> Vec<IndexStatus> {
            self.0.lock().expect("not poisoned").clone()
        }
    }

    impl StatusSink for Recorder {
        fn emit(&self, status: &IndexStatus) {
            self.0.lock().expect("not poisoned").push(status.clone());
        }
    }

    fn publisher(throttle: Duration) -> (Arc<StatusPublisher<Recorder>>, Recorder) {
        let recorder = Recorder::default();
        let publisher = Arc::new(StatusPublisher::with_throttle(
            "vault-1",
            Arc::new(Startup::begin()),
            recorder.clone(),
            throttle,
        ));
        (publisher, recorder)
    }

    /// TC-220: sent once with the cause, again when it changes, once more without it at
    /// the end, and never for a state that is not `Ready`.
    #[test]
    fn behind_is_sent_when_it_changes_and_only_while_ready() {
        use crate::ipc::BehindCause::{DiskFull, Locked};
        // No throttle: the sends counted are the ones asked for.
        let (publisher, recorder) = publisher(Duration::ZERO);
        publisher.publish(IndexState::Ready { note_count: 1 });
        let sent = || {
            let all = recorder.0.lock().expect("not poisoned");
            all.iter().skip(1).map(|s| s.behind).collect::<Vec<_>>()
        };
        for cause in [None, Some(Locked), Some(Locked), Some(DiskFull), None, None] {
            publisher.set_behind(cause);
        }
        assert_eq!(sent(), [Some(Locked), Some(DiskFull), None]);

        publisher.set_behind(Some(Locked));
        publisher.publish(rebuilding(0));
        assert_eq!(publisher.status().behind, None);
        // What was behind went with that index: the next `Ready` does not bring it back.
        publisher.publish(IndexState::Ready { note_count: 1 });
        assert_eq!(publisher.status().behind, None);
        publisher.publish(rebuilding(0));
        publisher.set_behind(Some(Locked));
        assert_eq!(publisher.status().behind, None);
    }

    fn rebuilding(done: u32) -> IndexState {
        IndexState::Rebuilding {
            reason: RebuildReason::NoIndex,
            done,
            total: 20_200,
            walk_complete: true,
        }
    }

    // Task #117. Mutant, run by hand: dropping the reason comparison from `publish`'s
    // transition test makes the clear below throttled (`false`) and this fail.
    #[test]
    fn an_opening_reason_is_polled_and_its_clearing_is_emitted_through_the_throttle() {
        use crate::ipc::OpeningReason::PreviousIndexStillClosing;
        let recorder = Recorder::default();
        let publisher = StatusPublisher::with_throttle(
            "vault-1",
            Arc::new(Startup::begin()),
            recorder.clone(),
            Duration::from_secs(60),
        )
        .with_opening_reason(Some(PreviousIndexStillClosing));
        assert_eq!(
            publisher.status().state,
            IndexState::Opening {
                reason: Some(PreviousIndexStillClosing)
            }
        );
        // An unthrottled first emit, then the clear inside the 60 s window.
        assert!(publisher.publish(IndexState::Opening {
            reason: Some(PreviousIndexStillClosing)
        }));
        assert!(
            publisher.publish(IndexState::Opening { reason: None }),
            "the clearing of a reason is a transition, not a throttled tick"
        );
        assert_eq!(
            recorder.taken().last().map(|s| s.state.clone()),
            Some(IndexState::Opening { reason: None })
        );
    }

    #[test]
    fn the_pinned_wal_fact_rides_on_the_status_and_is_re_emitted_when_it_changes() {
        // Task #56. The fact is not part of the state, so a listening front end gets it
        // only if the change itself emits; and a poll reads it without SQLite.
        let (publisher, recorder) = publisher(Duration::from_secs(60));
        assert_eq!(publisher.status().wal_pinned_bytes, None);

        let health = Arc::new(serat_index::WalHealth::default());
        publisher.watch_wal(Arc::clone(&health));
        assert_eq!(publisher.status().wal_pinned_bytes, None);
        assert!(recorder.taken().is_empty());

        health.set_pinned_for_test(Some(70 * 1024 * 1024));
        assert_eq!(publisher.status().wal_pinned_bytes, Some(70 * 1024 * 1024));
        let seen = recorder.taken();
        assert_eq!(seen.len(), 1, "the change did not emit: {seen:?}");
        assert_eq!(seen[0].wal_pinned_bytes, Some(70 * 1024 * 1024));

        // Unchanged is not a change; clearing is.
        health.set_pinned_for_test(Some(70 * 1024 * 1024));
        assert_eq!(recorder.taken().len(), 1);
        // A size that only moves is carried by the next poll, not emitted.
        health.set_pinned_for_test(Some(80 * 1024 * 1024));
        assert_eq!(recorder.taken().len(), 1);
        assert_eq!(publisher.status().wal_pinned_bytes, Some(80 * 1024 * 1024));
        health.set_pinned_for_test(None);
        assert_eq!(publisher.status().wal_pinned_bytes, None);
        assert_eq!(recorder.taken().len(), 2);
        assert_eq!(recorder.taken()[1].wal_pinned_bytes, None);
    }

    #[test]
    fn a_refusal_storm_past_the_cap_emits_only_while_the_count_moves() {
        // Task #35 S1'. The log counts overflowed refusals as changes, the status does
        // not carry them: identical statuses must not stream to the webview.
        let recorder = Recorder::default();
        let log = serat_vault::RefusalLog::new();
        let publisher = Arc::new(
            StatusPublisher::with_throttle(
                "vault-1",
                Arc::new(Startup::begin()),
                recorder.clone(),
                Duration::from_millis(150),
            )
            .with_refusals(log.clone()),
        );
        publisher.watch_refusals();

        for i in 0..REFUSED_NAMES_CAP {
            log.record_for_test(&format!("n-{i:05}.md"), "r");
        }
        // The burst is collapsed by the throttle (task #144); the trailing flush lands the
        // final count once the window ends.
        std::thread::sleep(Duration::from_millis(400));
        let settled = recorder.taken().len();
        assert!(settled <= 2, "{settled} events for one burst");
        for _ in 0..50 {
            log.record_for_test("overflow.md", "r");
        }
        log.record_for_test("n-00000.md", "a new reason");
        std::thread::sleep(Duration::from_millis(400));
        assert!(
            recorder.taken().len() <= settled + 1,
            "a change the status cannot show was emitted"
        );
        assert_eq!(
            recorder.taken().last().expect("emitted").refused_names,
            Some(REFUSED_NAMES_CAP)
        );
    }

    // #402. Mutants, run by hand: clearing on every state, or not clearing, or not gating on
    // `Ready`, each fail an assertion here.
    #[test]
    fn the_unread_count_is_shown_only_while_ready_and_may_arrive_first() {
        let (publisher, recorder) = publisher(Duration::ZERO);
        let weak = Arc::downgrade(&publisher);
        // A snapshot that is faster than the state: it delivers from the observer, which
        // `publish` calls before it stores `Ready`.
        publisher.on_publish(move |state| {
            if matches!(state, IndexState::Ready { note_count: 1 })
                && let Some(publisher) = weak.upgrade()
            {
                publisher.set_left_out(0, 3);
                assert_eq!(publisher.status().unread_notes, None, "not Ready yet");
            }
        });
        publisher.publish(IndexState::Ready { note_count: 1 });
        assert_eq!(publisher.status().unread_notes, Some(3));
        assert_eq!(
            recorder.taken().last().expect("emitted").unread_notes,
            Some(3)
        );

        publisher.publish(IndexState::Rebuilding {
            reason: crate::ipc::RebuildReason::UserRequested,
            done: 0,
            total: 0,
            walk_complete: false,
        });
        assert_eq!(publisher.status().unread_notes, None);
        publisher.publish(IndexState::Ready { note_count: 2 });
        assert_eq!(
            publisher.status().unread_notes,
            None,
            "the old index's count is gone"
        );
        publisher.set_left_out(0, 0);
        assert_eq!(publisher.status().unread_notes, Some(0));
    }

    // #402. Mutant, run by hand: `re_emit()` for the throttled call sends 50 events.
    #[test]
    fn a_count_that_keeps_changing_is_throttled_and_the_last_one_arrives() {
        let (publisher, recorder) = publisher(Duration::from_millis(200));
        publisher.publish(IndexState::Ready { note_count: 1 });
        publisher.set_left_out(0, 0);
        let before = recorder.taken().len();
        for count in 1..=50 {
            publisher.set_left_out(0, count);
        }
        std::thread::sleep(Duration::from_millis(600));
        let taken = recorder.taken();
        assert!(taken.len() <= before + 2, "{} events", taken.len() - before);
        assert_eq!(taken.last().expect("emitted").unread_notes, Some(50));
        publisher.set_left_out(0, 50);
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(recorder.taken().len(), taken.len(), "no change, no event");
    }

    // Task #144. Mutant, run by hand: calling `re_emit()` instead of `re_emit_throttled()` in
    // `watch_refusals` makes the first test see 200 events.
    #[test]
    fn a_burst_of_refusals_inside_one_window_is_at_most_two_events_and_the_last_has_the_count() {
        let recorder = Recorder::default();
        let log = serat_vault::RefusalLog::new();
        let publisher = Arc::new(
            StatusPublisher::with_throttle(
                "vault-1",
                Arc::new(Startup::begin()),
                recorder.clone(),
                Duration::from_millis(200),
            )
            .with_refusals(log.clone()),
        );
        publisher.watch_refusals();
        for i in 0..200 {
            log.record_for_test(&format!("aux-{i:03}.md"), "r");
        }
        std::thread::sleep(Duration::from_millis(500));
        let taken = recorder.taken();
        assert!(taken.len() <= 2, "{} events for one burst", taken.len());
        assert_eq!(
            taken.last().expect("emitted").refused_names,
            Some(200),
            "the final count must land"
        );
    }

    // Task #144 review. Mutant, run by hand: dropping the `emit_guard()` in `re_emit` lets the
    // second emitter reach the sink before the first, and the last event carries count 0.
    #[test]
    fn a_slow_emitter_cannot_deliver_an_older_count_after_a_newer_one() {
        struct SlowFirst(Recorder, std::sync::atomic::AtomicBool);
        impl StatusSink for SlowFirst {
            fn emit(&self, status: &IndexStatus) {
                if !self.1.swap(true, Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(250));
                }
                self.0.emit(status);
            }
        }
        let recorder = Recorder::default();
        let log = serat_vault::RefusalLog::new();
        let publisher = Arc::new(
            StatusPublisher::with_throttle(
                "vault-1",
                Arc::new(Startup::begin()),
                SlowFirst(recorder.clone(), std::sync::atomic::AtomicBool::new(false)),
                Duration::from_secs(60),
            )
            .with_refusals(log.clone()),
        );
        let first = {
            let publisher = Arc::clone(&publisher);
            std::thread::spawn(move || publisher.re_emit()) // builds count 0, then sits in the sink
        };
        std::thread::sleep(Duration::from_millis(60));
        log.record_for_test("a.md", "r"); // the count is now 1
        let second = {
            let publisher = Arc::clone(&publisher);
            std::thread::spawn(move || publisher.re_emit())
        };
        first.join().expect("first");
        second.join().expect("second");
        assert_eq!(
            recorder.taken().last().expect("emitted").refused_names,
            Some(1),
            "the last event carries a stale count"
        );
    }

    #[test]
    fn retiring_during_a_pending_refusal_flush_emits_nothing() {
        let recorder = Recorder::default();
        let log = serat_vault::RefusalLog::new();
        let publisher = Arc::new(
            StatusPublisher::with_throttle(
                "vault-1",
                Arc::new(Startup::begin()),
                recorder.clone(),
                Duration::from_millis(200),
            )
            .with_refusals(log.clone()),
        );
        publisher.watch_refusals();
        log.record_for_test("a.md", "r"); // leading edge: one event
        log.record_for_test("b.md", "r"); // schedules the trailing flush
        publisher.retire();
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(recorder.taken().len(), 1, "a retired publisher emitted");
    }

    #[test]
    fn a_poll_always_sees_the_latest_state_even_when_the_event_was_throttled() {
        // The distinction the type exists for. Throttling the *event* is required;
        // throttling the *value* would make index_status() lie.
        let (publisher, recorder) = publisher(Duration::from_secs(60));
        publisher.publish(rebuilding(1));
        for done in 2..=500 {
            publisher.publish(rebuilding(done));
        }

        assert_eq!(
            publisher.status().state,
            rebuilding(500),
            "the poll must see the newest state, not the last one emitted"
        );
        assert_eq!(
            recorder.taken().len(),
            1,
            "500 progress ticks inside one throttle window are one event"
        );
    }

    #[test]
    fn progress_is_throttled_but_a_change_of_state_never_is() {
        // The mutation this catches: dropping the `transition` term from `publish` so
        // the throttle applies to everything. The UI then shows "rebuilding" over a
        // finished index until the next tick that happens to be due.
        let (publisher, recorder) = publisher(Duration::from_secs(60));

        assert!(
            publisher.publish(rebuilding(1)),
            "Opening -> Rebuilding is a transition"
        );
        assert!(
            !publisher.publish(rebuilding(2)),
            "progress inside the window"
        );
        assert!(
            !publisher.publish(rebuilding(3)),
            "progress inside the window"
        );
        assert!(
            publisher.publish(IndexState::Ready { note_count: 20_200 }),
            "Rebuilding -> Ready must be emitted however recently we emitted"
        );

        let emitted = recorder.taken();
        assert_eq!(emitted.len(), 2, "{emitted:?}");
        assert_eq!(emitted[0].state, rebuilding(1));
        assert_eq!(emitted[1].state, IndexState::Ready { note_count: 20_200 });
    }

    #[test]
    fn the_throttle_lets_progress_through_once_the_window_has_passed() {
        // Without this, `progress_is_throttled...` would also pass against an
        // implementation that emitted progress exactly once and then never again.
        let (publisher, recorder) = publisher(Duration::from_millis(10));
        publisher.publish(rebuilding(1));
        for done in 2..=6 {
            std::thread::sleep(Duration::from_millis(12));
            assert!(
                publisher.publish(rebuilding(done)),
                "tick {done} was due and should have been emitted"
            );
        }
        assert_eq!(recorder.taken().len(), 6);
    }

    #[test]
    fn the_observer_sees_states_the_throttle_swallows() {
        // The startup trace's index-settled mark rides on this. If the observer were
        // called from the emit path instead, a `Rebuilding` that lost its event to the
        // throttle would never settle the mark, and `vault_usable` would wait for a
        // state change that had already happened.
        let (publisher, recorder) = publisher(Duration::from_secs(60));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        publisher.on_publish(move |state| sink.lock().expect("not poisoned").push(state.clone()));

        for done in 1..=5 {
            publisher.publish(rebuilding(done));
        }

        assert_eq!(
            recorder.taken().len(),
            1,
            "the throttle should have swallowed four of the five events"
        );
        assert_eq!(
            seen.lock().expect("not poisoned").len(),
            5,
            "the observer must see every published state, throttled or not"
        );
    }

    #[test]
    fn every_status_carries_the_vault_it_belongs_to() {
        // A front end that has switched vaults discards statuses that do not match
        // (contracts/ipc.rs, IndexStatus::vault_id). It cannot do that if we do not
        // stamp them.
        let (publisher, recorder) = publisher(Duration::ZERO);
        publisher.publish(IndexState::Ready { note_count: 3 });
        assert_eq!(publisher.status().vault_id, "vault-1");
        assert!(recorder.taken().iter().all(|s| s.vault_id == "vault-1"));
    }

    #[test]
    fn the_actor_publishes_from_its_own_thread_and_the_caller_does_not_wait() {
        /// Publishes a full rebuild, slowly enough that a caller who waited would be
        /// caught doing so.
        struct SlowRebuild;
        impl IndexOpen for SlowRebuild {
            fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
                let _ = observer;
            }

            fn expect_folder(&mut self, vault: std::sync::Arc<serat_vault::Vault>) {
                let _ = vault;
            }

            fn open(&mut self, _root: &Path, _dir: &Path, publish: &dyn Fn(IndexState)) {
                std::thread::sleep(Duration::from_millis(80));
                publish(IndexState::Rebuilding {
                    reason: RebuildReason::NoIndex,
                    done: 0,
                    total: 0,
                    walk_complete: false,
                });
                std::thread::sleep(Duration::from_millis(80));
                publish(IndexState::Ready { note_count: 7 });
            }
        }

        let (publisher, recorder) = publisher(Duration::ZERO);
        let started = Instant::now();
        let (mut actor, _handle) = IndexActor::spawn(
            Arc::clone(&publisher),
            SlowRebuild,
            PathBuf::from("."),
            PathBuf::from("./.serat"),
            HandleEpoch::default(),
        )
        .expect("spawn");
        let spawn_cost = started.elapsed();

        // §3.4: the main thread never opens the index. If `spawn` ever became
        // synchronous this is the assertion that notices.
        assert!(
            spawn_cost < Duration::from_millis(50),
            "spawning the index actor blocked the caller for {spawn_cost:?}"
        );
        assert_eq!(
            publisher.status().state,
            IndexState::Opening { reason: None },
            "the shell paints Opening while the actor is still working"
        );

        actor.join();
        assert_eq!(
            publisher.status().state,
            IndexState::Ready { note_count: 7 }
        );
        assert_eq!(recorder.taken().len(), 2);
    }

    /// A throwaway, empty vault directory, unique per test run.
    ///
    /// Real directories rather than `.` or a fixed name: task #65's wiring runs a
    /// genuine `open_or_rebuild` (real SQLite file, real `.serat/`), and a fixed or
    /// relative root would create that state in whatever directory `cargo test`
    /// happens to run from — the failure this replaces (`PathBuf::from(".")` against
    /// the crate's own source tree) rather than merely a narrower one.
    fn throwaway_vault(name: &str) -> PathBuf {
        let dir =
            crate::test_temp_dir().join(format!("serat-app-index-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("fixture");
        dir
    }

    #[test]
    fn the_p0_open_check_now_reaches_a_real_ready_over_an_empty_vault() {
        // #65: SeratIndexOpen is wired to the real check. An empty vault has no
        // `.serat/`, so the check reaches `NoIndex`, `open_or_rebuild` runs a
        // (trivial) rebuild, and the state that would make the cold-start number
        // meaningless — a fabricated `Ready` — is exactly what this is not: the
        // count came from a database `open_or_rebuild` actually built.
        let root = throwaway_vault("ready");
        let (publisher, _) = publisher(Duration::ZERO);
        let (mut actor, handle_slot) = IndexActor::spawn(
            Arc::clone(&publisher),
            SeratIndexOpen::default(),
            root.clone(),
            index_dir_for(&root),
            HandleEpoch::default(),
        )
        .expect("spawn");
        actor.join();

        assert_eq!(
            publisher.status().state,
            IndexState::Ready { note_count: 0 },
            "an empty vault should index to zero notes, not stay Unavailable"
        );
        assert!(
            handle_slot.lock().expect("not poisoned").is_some(),
            "task #89: a successful open must hand its IndexHandle on through \
             into_handle, not drop it"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_wiring_publishes_rebuilding_before_the_rebuild_starts_and_ready_after() {
        // The ordering `open_or_rebuild`'s own doc calls load-bearing (§3.4:
        // `t_usable` waits for the index state to be *known*, and `Rebuilding`
        // settles that as much as `Ready` does): reordering or swallowing it here
        // would let the window's cold-start budget silently start including a full
        // reindex. `on_publish` sees every state, throttled or not, so this pins
        // the sequence rather than only the final value.
        let root = throwaway_vault("ordering");
        let (publisher, _) = publisher(Duration::from_secs(60));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        publisher.on_publish(move |state| sink.lock().expect("not poisoned").push(state.clone()));

        let (mut actor, _handle) = IndexActor::spawn(
            Arc::clone(&publisher),
            SeratIndexOpen::default(),
            root.clone(),
            index_dir_for(&root),
            HandleEpoch::default(),
        )
        .expect("spawn");
        actor.join();

        assert_eq!(
            seen.lock().expect("not poisoned").clone(),
            vec![
                IndexState::Opening { reason: None },
                IndexState::Rebuilding {
                    reason: RebuildReason::NoIndex,
                    done: 0,
                    total: 0,
                    walk_complete: false,
                },
                IndexState::Ready { note_count: 0 },
            ]
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_slot_is_filled_before_the_terminal_state_and_rebuilding_still_flows_before_it() {
        // #119, closing the window F-382 named and F-449 measured the wrong thing
        // with. Two rows in one sequence, because the fix has two halves that pull
        // against each other:
        //
        //   Ready       must not be observable while the slot is empty  -> `true`
        //   Rebuilding  must still be observable while it is            -> `false`
        //
        // A "fix" that deferred *every* state until the slot was filled satisfies the
        // first and breaks the second: that is the shell waiting for `Ready`, which
        // §3.4's first precondition forbids and which `mark_index_settled`'s own doc
        // explains is worse than the race it would close. So the `false` on the
        // `Rebuilding` row is exactly as load-bearing as the `true` on the `Ready`
        // one, and neither assertion is worth having without the other.
        //
        // Deterministic rather than raced: the opener blocks on a barrier until the
        // test has handed the observer the slot, so every publish below happens with
        // the slot already reachable and the observation is never "not yet shared".
        struct Scripted {
            start: Arc<std::sync::Barrier>,
            handle: Option<serat_index::IndexHandle>,
        }
        impl IndexOpen for Scripted {
            fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
                let _ = observer;
            }

            fn expect_folder(&mut self, vault: std::sync::Arc<serat_vault::Vault>) {
                let _ = vault;
            }

            fn open(&mut self, _root: &Path, _dir: &Path, publish: &dyn Fn(IndexState)) {
                self.start.wait();
                publish(IndexState::Rebuilding {
                    reason: RebuildReason::NoIndex,
                    done: 0,
                    total: 0,
                    walk_complete: false,
                });
                publish(IndexState::Ready { note_count: 0 });
            }

            fn into_handle(self) -> Option<serat_index::IndexHandle> {
                self.handle
            }
        }

        // A real `IndexHandle`, built by the production opener against a real
        // database, rather than a stand-in: what is under test is when the slot is
        // filled, and a slot filled with something the application would never put
        // there proves less than it appears to.
        let root = throwaway_vault("slot-ordering");
        let mut real = SeratIndexOpen::default();
        real.open(&root, &index_dir_for(&root), &|_| {});
        let handle = real
            .into_handle()
            .expect("the production opener produced a handle over a real index");

        let (publisher, _) = publisher(Duration::ZERO);
        let slot_cell: Arc<std::sync::OnceLock<IndexHandleSlot>> =
            Arc::new(std::sync::OnceLock::new());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let cell = Arc::clone(&slot_cell);
        let sink = Arc::clone(&seen);
        publisher.on_publish(move |state| {
            // `on_publish` and not the sink: the throttle must not be able to decide
            // what this test sees (`the_observer_sees_states_the_throttle_swallows`).
            let filled = cell
                .get()
                .expect("the actor is released only after the slot has been shared")
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_some();
            sink.lock()
                .expect("not poisoned")
                .push((state.clone(), filled));
        });

        let start = Arc::new(std::sync::Barrier::new(2));
        let (mut actor, slot) = IndexActor::spawn(
            Arc::clone(&publisher),
            Scripted {
                start: Arc::clone(&start),
                handle: Some(handle),
            },
            root.clone(),
            index_dir_for(&root),
            HandleEpoch::default(),
        )
        .expect("spawn");
        slot_cell.set(Arc::clone(&slot)).expect("shared once");
        start.wait();
        actor.join();

        assert_eq!(
            seen.lock().expect("not poisoned").clone(),
            vec![
                (
                    IndexState::Rebuilding {
                        reason: RebuildReason::NoIndex,
                        done: 0,
                        total: 0,
                        walk_complete: false,
                    },
                    false,
                ),
                (IndexState::Ready { note_count: 0 }, true),
            ],
            "the state that settles the open check must not be observable before the \
             handle it produced is reachable (#119/F-382), and the states that \
             precede it must still be published while the slot is empty (§3.4)"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn only_the_states_that_end_the_open_check_are_deferred() {
        // code-reviewer's SHOULD-FIX on #119, by mutation: splitting `Unavailable`
        // out of `is_terminal` -- so it publishes from inside `open()` instead of
        // being deferred -- left all 108 tests green. The behavioural tests could not
        // see it, because on the `Unavailable` path `into_handle()` returns `None`,
        // so there is no handle for the publish to race and *both* orderings are
        // correct today. What was unpinned was the **classification**, and pinning it
        // directly is cheaper than proving its consequences.
        //
        // Each row is a decision, and two of them are load-bearing:
        //
        //   `Rebuilding` false -- deferring it would make the shell wait for `Ready`
        //       and hang for the length of a rebuild on exactly the vault where the
        //       window most needs to be up (§3.4's first precondition, and the reason
        //       written above `Startup::mark_index_settled`).
        //
        //   `Unavailable` true -- the deferral is uniform across terminal states *by
        //       design*, not conditional on a handle having appeared. `is_terminal`'s
        //       own doc says so ("its `IndexHandle`, **if it produced one**, exists"),
        //       and until this test nothing held it to that. A later reader who
        //       simplified the arm to just `Ready` would get a green suite, and any
        //       future opener that published `Unavailable` while still yielding a
        //       handle -- a degraded-but-open index is the obvious candidate --
        //       would silently reopen F-382's window on that path with nothing
        //       objecting.
        for (state, expected) in [
            (IndexState::Ready { note_count: 0 }, true),
            (
                IndexState::Unavailable {
                    message: "the rebuild failed".to_owned(),
                    path: "/vault/.serat".to_owned(),
                },
                true,
            ),
            (IndexState::Opening { reason: None }, false),
            (
                IndexState::Rebuilding {
                    reason: RebuildReason::NoIndex,
                    done: 0,
                    total: 0,
                    walk_complete: false,
                },
                false,
            ),
        ] {
            assert_eq!(
                is_terminal(&state),
                expected,
                "{state:?} is classified wrongly: the deferral must cover every \
                 state after which the open check is over, and no state \
                 before it"
            );
        }
    }

    #[test]
    fn an_open_that_produced_no_handle_still_publishes_its_terminal_state() {
        // The other half of #119's deferral, and the reason it is a deferral rather
        // than a condition on the handle existing. `Unavailable` is terminal with
        // nothing to wait for, and `into_handle` returning `None` must not swallow it:
        // if it did, the shell would sit on `Opening` forever on exactly the vault
        // whose index failed, and `mark_index_settled` -- which fires on `Unavailable`
        // as readily as on `Ready` -- would never fire at all, so `t_usable` would
        // never be reached and the vault would never be declared usable.
        struct FailsWithNoHandle;
        impl IndexOpen for FailsWithNoHandle {
            fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
                let _ = observer;
            }

            fn expect_folder(&mut self, vault: std::sync::Arc<serat_vault::Vault>) {
                let _ = vault;
            }

            fn open(&mut self, _root: &Path, _dir: &Path, publish: &dyn Fn(IndexState)) {
                publish(IndexState::Unavailable {
                    message: "the rebuild failed".to_owned(),
                    path: "/vault/.serat".to_owned(),
                });
                // into_handle() is not overridden: the trait default returns None.
            }
        }

        let (publisher, recorder) = publisher(Duration::ZERO);
        let (mut actor, slot) = IndexActor::spawn(
            Arc::clone(&publisher),
            FailsWithNoHandle,
            PathBuf::from("."),
            PathBuf::from("./.serat"),
            HandleEpoch::default(),
        )
        .expect("spawn");
        actor.join();

        let expected = IndexState::Unavailable {
            message: "the rebuild failed".to_owned(),
            path: "/vault/.serat".to_owned(),
        };
        assert_eq!(
            publisher.status().state,
            expected,
            "a terminal state held back for the slot must still be published when \
             the slot is never filled"
        );
        assert_eq!(
            recorder
                .taken()
                .iter()
                .map(|s| &s.state)
                .collect::<Vec<_>>(),
            vec![&expected],
            "and emitted exactly once, not swallowed and not duplicated"
        );
        assert!(
            slot.lock().expect("not poisoned").is_none(),
            "there was no handle to fill it with"
        );
    }

    #[test]
    fn the_index_directory_is_dot_serat_under_the_root() {
        assert_eq!(
            index_dir_for(Path::new("/vault")),
            PathBuf::from("/vault").join(".serat")
        );
    }

    /// TC-228: the rebuild an opening makes is told when the vault closes, so it does not
    /// sit out its wait for a held batch. The batch is held by a lock on the new index,
    /// taken as the first file is read. Nothing here waits for a time to pass: the wait
    /// either asks whether to end, or it does not.
    #[test]
    fn a_close_ends_the_held_wait_of_an_openings_rebuild() {
        let dir = crate::test_temp_dir().join(format!("serat-open-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("fixture");
        std::fs::write(dir.join("a.md"), "# a\n").expect("fixture");
        let index_dir = dir.join(".serat");
        let db = serat_index::index_path(&index_dir);
        let lock: Arc<Mutex<Option<rusqlite::Connection>>> = Arc::default();
        let locked = Arc::new(AtomicBool::new(false));
        let (taking, taken) = (Arc::clone(&lock), Arc::clone(&locked));
        let mut opener = SeratIndexOpen {
            loading: Some(Hook(Arc::new(move || {
                let mut held = taking.lock().expect("lock");
                if held.is_none() {
                    let conn = rusqlite::Connection::open(&db).expect("db");
                    conn.busy_timeout(Duration::from_secs(5)).expect("timeout");
                    conn.execute_batch("BEGIN IMMEDIATE").expect("locked");
                    *held = Some(conn);
                    taken.store(true, Ordering::SeqCst);
                }
            }))),
            ..SeratIndexOpen::default()
        };
        let asked = std::sync::atomic::AtomicUsize::new(0);
        let closed = || {
            let held = locked.load(Ordering::SeqCst);
            if held {
                asked.fetch_add(1, Ordering::SeqCst);
            }
            held
        };
        opener.open_cancellable(&dir, &index_dir, &|_| {}, &closed);
        lock.lock().expect("lock").take();
        assert!(asked.load(Ordering::SeqCst) > 0, "the wait never asked");
        assert!(opener.into_handle().is_none(), "nothing was built");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #455: the folder goes while an opening's build reads the notes, and an empty one
    /// stands at its path. The state is `Unavailable`, never `Ready` without the rest;
    /// with the folder back a try has every note. (Windows refuses the rename.)
    #[cfg(unix)]
    #[test]
    fn a_folder_that_goes_during_an_openings_build_leaves_the_index_unavailable() {
        let base = crate::test_temp_dir().join(format!("serat-open-swap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, away) = (base.join("vault"), base.join("away"));
        std::fs::create_dir_all(&root).expect("fixture");
        let _base = crate::TestDir::new(base);
        for n in 0..12 {
            std::fs::write(root.join(format!("{n}.md")), "text\n").expect("fixture");
        }
        let vault = Arc::new(serat_vault::Vault::open(&root).expect("vault"));
        let states: Arc<Mutex<Vec<IndexState>>> = Arc::default();
        let said = Arc::clone(&states);
        let publish = move |state| said.lock().expect("states").push(state);
        let reads = std::sync::atomic::AtomicUsize::new(0);
        let swap = (root.clone(), away.clone());
        let mut opener = SeratIndexOpen {
            loading: Some(Hook(Arc::new(move || {
                if reads.fetch_add(1, Ordering::SeqCst) == 10 {
                    std::fs::rename(&swap.0, &swap.1).expect("move away");
                    std::fs::create_dir(&swap.0).expect("the mount point");
                }
            }))),
            ..SeratIndexOpen::default()
        };
        opener.expect_folder(Arc::clone(&vault));
        opener.open_cancellable(&root, &index_dir_for(&root), &publish, &|| false);
        let last = states.lock().expect("states").pop();
        // The folder's sentence alone: nothing was listed.
        let sentence = serat_core::FolderProblem::NotRecognised.to_string();
        assert!(
            matches!(&last, Some(IndexState::Unavailable { message, .. }) if *message == sentence),
            "{last:?}"
        );
        assert!(opener.into_handle().is_none());
        assert!(std::fs::read_dir(&root).expect("dir").next().is_none());

        std::fs::remove_dir(&root).expect("the mount point goes");
        std::fs::rename(&away, &root).expect("move back");
        let mut again = SeratIndexOpen::default();
        again.expect_folder(vault);
        again.open_cancellable(&root, &index_dir_for(&root), &publish, &|| false);
        let last = states.lock().expect("states").pop();
        assert!(
            matches!(last, Some(IndexState::Ready { note_count: 12 })),
            "{last:?}"
        );
    }
}
