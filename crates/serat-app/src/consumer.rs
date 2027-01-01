//! The consumer of what changes behind Serat's back, and `index://changed`
//! (architecture section 3.1.2 steps 1-6; FR-VLT-04, NFR-REL-01, NFR-REL-02;
//! ADR-0011, ADR-0015 section 2).
//!
//! No domain logic. Every comparison, hash gate and submit is
//! [`serat_index::external::Reconciler`]'s; this module chooses which of its three entry
//! points a watcher output needs, and tells the front end when the index changed.
//!
//! | Watcher output | Entry point |
//! |---|---|
//! | the coalesced paths, drained as one batch | `index_paths` |
//! | `VaultEvent::DirChanged(d)` | `reconcile_dir` over `Vault::walk_dir(d)` |
//! | `RescanRequired`, or an overflow ticket | `catch_up(.., PathsAndMtime)` over `Vault::walk()` |
//! | open (index `Ready`, not rebuilt) | `catch_up(.., PathsAndMtime)` over the open's one walk |
//!
//! Every submit is on ADR-0011's bulk side (`submit_blocking`, inside the reconciler),
//! and every call here runs on the vault thread or on the open's catch-up thread, never
//! on the webview thread or the save path.
//!
//! # Locks
//!
//! The consumer takes leaf locks only and never blocks on application state
//! (architecture 2.2): the handle slot's mutex (held to build a `Reconciler`, which is
//! two clones, and released before any work), [`ChangeNotifier`]'s mutex, and the
//! journal's. None is held across another, across I/O or across a wait.
//!
//! # The journal, and the one race it closes
//!
//! The open's catch-up compares a walk with the rows the index holds *after* the walk.
//! A file created while the walk was running, and indexed by the watcher's batch before
//! the comparison read its rows, is in the rows and not in the walk: the catch-up would
//! remove it, and nothing would ever mention it again. So from the moment the walk
//! starts until the catch-up has finished, every path and directory the consumer
//! handles is also journaled, and the catch-up replays the journal through the same
//! hash-gated entry points when it is done. The replay reads the disk as it is now, so
//! a file that was created is re-added and a file that was deleted is removed again.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serat_core::{
    IndexCause, IndexError, IndexErrorKind, LoadedNote, NoteSource, SourceEntry, VaultError,
    VaultPath,
};
use serat_index::WriterStatus;
use serat_index::external::{CatchUp, ChangeSignal, Outcome, Reconciler};
use serat_parse::CommonMarkParser;
use serat_vault::{BulkRead, Vault};

use crate::index::IndexHandleSlot;
use crate::ipc::{IndexChanged, IndexState};
use crate::state::Events;
use crate::vault::Latch;

/// Paths held while the index has no handle, before the consumer gives up listing them
/// and asks for a catch-up instead.
const DEFERRED_CAP: usize = 4096;

/// How long after a read gave up on a leased file it is tried again.
const LEASE_RETRY: Duration = Duration::from_secs(60);

/// How long the index must have been behind before it is said (#423).
const BEHIND_AFTER: Duration = Duration::from_secs(10);
/// The wait after a first failure, and the longest one (#423).
const FAILING_FIRST: Duration = Duration::from_secs(1);
const FAILING_CAP: Duration = Duration::from_secs(60);

/// A round that failed and that no comparison has made up for since (architecture 3.1.2,
/// rule 4).
#[derive(Debug, Clone, Copy)]
struct Failing {
    since: Instant,
    cause: IndexCause,
    wait: Duration,
    due: Instant,
}

/// What this opening knows of its index's health (#423).
#[derive(Debug, Default)]
struct Health {
    failing: Option<Failing>,
    /// The writer whose refused saves were last counted, and how many.
    refused: Option<(Arc<WriterStatus>, u64)>,
    /// The writer whose damage has been acted on.
    damaged: Option<Arc<WriterStatus>>,
    /// The one rebuild for damage of this opening has been asked for.
    rebuild_spent: bool,
    /// Damaged, and nothing more will be done about it.
    stuck: bool,
    /// Why search has been said to be behind, while it still is.
    said_behind: Option<IndexCause>,
}

const FAILED_LINE: &str = "the index could not be brought up to date; trying again";
const RECOVERED_LINE: &str = "the index is up to date again";

/// Of what has stood for [`BEHIND_AFTER`] at `now`, the cause of the first in rule 6's
/// order: the held batch, `failing`, re-coercion, extraction.
fn first_standing(
    troubles: serat_index::Troubles,
    failing: Option<(Instant, IndexCause)>,
    now: Instant,
) -> Option<IndexCause> {
    [
        troubles.batch.map(|t| (t.since, t.cause)),
        failing,
        troubles.recoercion.map(|t| (t.since, t.cause)),
        troubles.extraction.map(|t| (t.since, t.cause)),
    ]
    .into_iter()
    .flatten()
    .find(|(since, _)| now.saturating_duration_since(*since) >= BEHIND_AFTER)
    .map(|(_, cause)| cause)
}

/// Told that the index is damaged and is to be rebuilt, with the status of the writer whose
/// index it is. `false`: the rebuild could not be started.
type OnDamage = Arc<dyn Fn(Arc<WriterStatus>) -> bool + Send + Sync>;
/// Told on every tick why the index is behind, if it is.
type OnBehind = Arc<dyn Fn(Option<IndexCause>) + Send + Sync>;

/// How long after a rebuild or a comparison the notes the disk refused are tried once
/// more (#404).
const LATER_TRY: Duration = Duration::from_secs(30);

/// How many of them one tick reads; the watcher's events go between two batches.
const LATER_BATCH: usize = 64;

/// The one later try at the notes the disk refused (#404; US-05, FR-NAV-01): a virus scan
/// or a short network fault would otherwise leave them listed for the whole session.
#[derive(Debug, Default)]
pub struct LaterTry(Mutex<Later>);

#[derive(Debug, Default)]
struct Later {
    due: Option<Instant>,
    /// What is left of the try that is running.
    pending: VecDeque<VaultPath>,
    /// Between a `Rebuilding` and its `Ready`.
    rebuilding: bool,
}

impl LaterTry {
    fn lock(&self) -> std::sync::MutexGuard<'_, Later> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn arm(&self) {
        self.lock().due = Some(Instant::now() + LATER_TRY);
    }

    /// A rebuild drops the try that was owed and sets its own when it ends: no comparison
    /// follows one.
    pub fn index_published(&self, state: &IndexState) {
        match state {
            IndexState::Rebuilding { .. } => {
                *self.lock() = Later {
                    rebuilding: true,
                    ..Later::default()
                };
            }
            IndexState::Ready { .. } => {
                if std::mem::take(&mut self.lock().rebuilding) {
                    self.arm();
                }
            }
            IndexState::Unavailable { .. } => self.lock().rebuilding = false,
            IndexState::Opening { .. } => {}
        }
    }
}

/// Which notes the last index snapshot has as `not_readable`.
type RefusedNotes = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

/// The most refused reads one tick tries again, so that events go in between.
const REFUSED_BATCH: usize = 256;

/// The paths a watcher round was refused, each with the time of its last refusal: the end
/// of a lock raises no event, so each is read once more after [`LEASE_RETRY`] (#404;
/// FR-VLT-04, FR-VLT-12, NFR-REL-01; architecture 3.1.2). At most [`DEFERRED_CAP`].
type RefusedReads = Mutex<HashMap<VaultPath, Instant>>;

/// `index://changed`, throttled (architecture 3.1 step 6) and numbered.
///
/// One per open vault. [`ChangeNotifier::changed`] is called by the writer's commit
/// observer ([`ChangeNotifier::commit_observer`]) after every non-bulk committed batch,
/// whoever submitted it (the save path, the consumer, the catch-up), and once by a
/// runtime rebuild when it completes; the consumer's tick calls [`ChangeNotifier::poll`]
/// for the trailing edge. Nothing else announces (ADR-0020 decision 3), so an event
/// carrying a generation never precedes the commit it reports.
///
/// **Lock invariant (ADR-0020 decision 3, N3).** The observer runs on the index writer's
/// thread, so everything it takes must never be held by a thread that waits on the
/// writer. It takes, one after another and never nested: inside `on_change`'s observer,
/// the [`QueryService`](crate::query::QueryService)'s cache mutex and then the
/// [`Switcher`](crate::switcher::Switcher)'s work mutex (each held for one store); then
/// the notifier's own mutex (held across `Events::emit_changed`, whose sink only queues
/// and takes a read lock on the sink table). So no holder of the cache mutex, the
/// switcher's work mutex or the notifier mutex may call `flush`, `close`,
/// `close_clean`, `submit_blocking` or join the writer while holding it. Every such call
/// in this crate (`OpenVault::shut_down`'s `handle.close()`, `rebuild_open_index`'s
/// `rebuild_in_place`, the reconciler's own flush inside `Consumer::index_paths`) is made
/// with none of them held; `the_announcing_path_never_waits_on_the_writer` pins it.
///
/// The event is emitted while the notifier's lock is held, so generations reach the
/// sink in order. The sink is `AppHandle::emit`, which queues and returns, and takes no
/// lock of this crate's.
pub struct ChangeNotifier {
    vault_id: String,
    events: Arc<Events>,
    inner: Mutex<NotifierState>,
    observer: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>,
}

struct NotifierState {
    signal: ChangeSignal,
    closed: bool,
}

impl std::fmt::Debug for ChangeNotifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChangeNotifier")
            .field("vault_id", &self.vault_id)
            .finish_non_exhaustive()
    }
}

impl ChangeNotifier {
    /// A notifier for `vault_id` emitting through `events`.
    #[must_use]
    pub fn new(vault_id: String, events: Arc<Events>) -> Self {
        Self::with_interval(vault_id, events, serat_index::external::CHANGE_INTERVAL)
    }

    /// As [`ChangeNotifier::new`] with a chosen interval. For tests.
    #[must_use]
    pub fn with_interval(vault_id: String, events: Arc<Events>, interval: Duration) -> Self {
        Self {
            vault_id,
            events,
            inner: Mutex::new(NotifierState {
                signal: ChangeSignal::new(interval),
                closed: false,
            }),
            observer: std::sync::OnceLock::new(),
        }
    }

    /// Call `observer` after every change, before the throttle: the switcher rebuilds
    /// its corpus 500 ms after the *last* change, which is not the last emission.
    /// Installed once; a second call is ignored.
    pub fn on_change(&self, observer: impl Fn() + Send + Sync + 'static) {
        let _ = self.observer.set(Box::new(observer));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, NotifierState> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn emit(&self, state: &NotifierState, generation: Option<u64>) {
        if let Some(generation) = generation
            && !state.closed
        {
            self.events.emit_changed(&IndexChanged {
                vault_id: self.vault_id.clone(),
                generation,
            });
        }
    }

    /// The index changed: run the observer, then emit now if the interval allows, else
    /// on a later [`ChangeNotifier::poll`]. The observer is first so that a view that
    /// asks again on the event never finds a cache not yet invalidated.
    pub fn changed(&self) {
        if let Some(observer) = self.observer.get() {
            observer();
        }
        let mut state = self.lock();
        let generation = state.signal.changed(Instant::now());
        self.emit(&state, generation);
    }

    /// The observer to install on the vault's index writer: every non-bulk committed
    /// batch calls [`ChangeNotifier::changed`], after `COMMIT`. Weak, so the writer
    /// thread does not keep the notifier alive past its vault. After
    /// [`ChangeNotifier::close`] it emits nothing, which is how the last save's
    /// post-commit event is suppressed at close.
    #[must_use]
    pub fn commit_observer(self: &Arc<Self>) -> serat_index::CommitObserver {
        let weak = Arc::downgrade(self);
        serat_index::CommitObserver::new(move |_batch| {
            if let Some(notifier) = weak.upgrade() {
                notifier.changed();
            }
        })
    }

    /// Emit the trailing edge if one is owed, and say when to look again.
    pub fn poll(&self, now: Instant) -> Option<Instant> {
        let mut state = self.lock();
        let generation = state.signal.due(now);
        self.emit(&state, generation);
        state.signal.next_due()
    }

    /// The current generation, for a front end that polls.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.lock().signal.generation()
    }

    /// Whether [`ChangeNotifier::close`] has run. Tests.
    #[cfg(test)]
    pub(crate) fn is_closed(&self) -> bool {
        self.lock().closed
    }

    /// Emit nothing further: the vault is closing, and a stale thread (the catch-up)
    /// may still be finishing.
    pub fn close(&self) {
        self.lock().closed = true;
    }
}

#[derive(Debug, Default)]
struct Deferred {
    paths: BTreeSet<VaultPath>,
    rescan: bool,
}

#[derive(Debug, Default)]
struct Journal {
    paths: BTreeSet<VaultPath>,
    dirs: BTreeSet<VaultPath>,
    /// A `RescanRequired` (or an overflow of this journal) arrived inside the window:
    /// the replay re-runs the whole-vault rescan instead of listing anything.
    rescan: bool,
}

impl Journal {
    fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.dirs.is_empty() && !self.rescan
    }

    /// Cap like [`DEFERRED_CAP`]: a walk that never finishes cannot grow this without
    /// bound, and an overflow is a full rescan in the replay.
    fn add_paths(&mut self, paths: &[VaultPath]) {
        if self.rescan {
            return;
        }
        self.paths.extend(paths.iter().cloned());
        self.enforce_cap();
    }

    fn add_dir(&mut self, dir: &VaultPath) {
        if self.rescan {
            return;
        }
        self.dirs.insert(dir.clone());
        self.enforce_cap();
    }

    fn enforce_cap(&mut self) {
        if self.paths.len() + self.dirs.len() > DEFERRED_CAP {
            self.paths.clear();
            self.dirs.clear();
            self.rescan = true;
        }
    }
}

/// The vault as the reconciler's note source, refusing reads once the vault is closing:
/// a catch-up over 50,000 files then finishes in the time it takes to skip them, rather
/// than holding the close (a skipped file keeps its row; see `Reconciler`). The error is
/// deliberately not `NotFound`, which would remove the row.
struct Stoppable<'a> {
    vault: &'a Vault,
    stop: &'a AtomicBool,
    /// Set for a catch-up, whose waits for leased files share one allowance.
    bulk: Option<BulkRead<'a>>,
    refused: &'a RefusedReads,
    /// Whether a refusal is entered there: only for a round of `Indexer::index_paths`.
    record: bool,
    /// Loads that shared a catch-up's allowance for leased files.
    #[cfg(test)]
    bulk_loads: &'a std::sync::atomic::AtomicUsize,
    /// Run once, before the next file is read.
    #[cfg(test)]
    before_load: &'a Mutex<Option<LoadHook>>,
}

#[cfg(test)]
type LoadHook = Box<dyn FnOnce(&Vault) + Send>;

impl NoteSource for Stoppable<'_> {
    fn entries(&self) -> Result<Vec<SourceEntry>, VaultError> {
        self.vault.entries()
    }

    fn load(&self, path: &VaultPath) -> Result<LoadedNote, VaultError> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(VaultError::Stopped {
                path: path.to_string(),
            });
        }
        #[cfg(test)]
        {
            let hook = self.before_load.lock().expect("hook").take();
            if let Some(hook) = hook {
                hook(self.vault);
            }
        }
        #[cfg(test)]
        if self.bulk.is_some() {
            self.bulk_loads.fetch_add(1, Ordering::SeqCst);
        }
        let loaded = match &self.bulk {
            Some(bulk) => bulk.load(path),
            None => self.vault.load(path),
        };
        let mut refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        match &loaded {
            Ok(_) => {
                refused.remove(path);
            }
            Err(VaultError::Io { .. } | VaultError::VaultFolder { .. })
                if self.record && (refused.len() < DEFERRED_CAP || refused.contains_key(path)) =>
            {
                refused.insert(path.clone(), Instant::now());
            }
            Err(_) => {}
        }
        drop(refused);
        loaded
    }
}

/// Decides, once per open vault, whether the open's catch-up runs and which walk feeds
/// it (ADR-0015 section 2, FR-VLT-04). Owned by the application, not by `open_tree`:
/// a vault whose tree nobody has opened still reconciles what changed while it was
/// closed, and a vault whose tree was opened while the index was still `Opening` does
/// too.
///
/// Whoever wants the walk calls [`OpenCatchUp::claim`]: it waits, with a bound, for the
/// index to settle, and grants the walk at most once, and only if the index is `Ready`
/// and was not rebuilt this session (a rebuild is itself the reconciliation). A stream
/// that has been opened ([`OpenCatchUp::attach_tree`]) takes precedence over the
/// application's own trigger, so one walk serves both the tree and the catch-up; a
/// later `open_tree` (a reload) or a restarted session is refused the claim and walks
/// name-and-kind only, with no journal and no second catch-up.
#[derive(Debug)]
pub struct OpenCatchUp {
    settled: Latch,
    /// Set once the vault's index actor exists. The settle clock does not start before
    /// it: an open that had to wait for a detached actor (task #96) publishes nothing
    /// for however long that takes, and a clock running over the wait would give the
    /// open's catch-up up for good.
    actor_started: Latch,
    /// Called when a claim is refused because the index never settled: the catch-up
    /// that did not run is owed as a rescan instead of being dropped.
    on_unsettled: Mutex<Option<Owe>>,
    bound: Duration,
    grace: Duration,
    state: Mutex<Claim>,
    /// Signalled when a tree attaches or the vault is cancelled.
    attached: std::sync::Condvar,
}

/// The unsettled callback, wrapped so `OpenCatchUp` keeps its `Debug`.
struct Owe(Box<dyn Fn() + Send + Sync>);

impl std::fmt::Debug for Owe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Owe")
    }
}

#[derive(Debug, Default)]
struct Claim {
    ready: bool,
    rebuilt: bool,
    claimed: bool,
    tree_attached: bool,
    cancelled: bool,
    /// The trigger refused itself because a tree was attached.
    stood_aside: bool,
}

/// How long a claimant waits for the index to settle.
pub const SETTLE_BOUND: Duration = Duration::from_secs(30);

/// How long the application's own trigger waits, after the gate and the index have
/// settled, for the front end's `open_tree` to arrive before walking on its own: the
/// window is visible at about the moment the gate opens, and a front end that mounts a
/// few hundred milliseconds later would otherwise cause a second enumeration. **When no
/// tree mounts it adds up to this long to `t0_to_walk_complete_ms`**; it is skipped when
/// the first paint never arrived, and when the index was rebuilt (nothing to claim).
pub const TREE_GRACE: Duration = Duration::from_millis(750);

impl OpenCatchUp {
    /// A coordinator that waits at most `bound` for the index to settle, and the
    /// application's own trigger at most `grace` more for a tree to attach.
    #[must_use]
    pub fn new(bound: Duration, grace: Duration) -> Self {
        let this = Self::build(bound, grace);
        this.actor_started.set();
        this
    }

    fn build(bound: Duration, grace: Duration) -> Self {
        let actor_started = Latch::default();
        Self {
            settled: Latch::default(),
            actor_started,
            on_unsettled: Mutex::new(None),
            bound,
            grace,
            state: Mutex::new(Claim::default()),
            attached: std::sync::Condvar::new(),
        }
    }

    /// As [`OpenCatchUp::new`], for an open whose index actor does not exist yet: no
    /// claimant starts its settle clock until [`OpenCatchUp::actor_started`] (or a
    /// cancel).
    #[must_use]
    pub fn awaiting_actor(bound: Duration, grace: Duration) -> Self {
        Self::build(bound, grace)
    }

    /// Run the unsettled callback: the open's catch-up did not happen.
    fn owe(&self) {
        if let Some(owe) = self
            .on_unsettled
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            (owe.0)();
        }
    }

    /// The index actor now exists; claimants' settle clocks start.
    pub fn actor_started(&self) {
        self.actor_started.set();
    }

    /// What to do when a claim gives up because the index never settled.
    pub fn on_unsettled(&self, f: impl Fn() + Send + Sync + 'static) {
        *self
            .on_unsettled
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Owe(Box::new(f)));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Claim> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every state the publisher publishes.
    pub fn index_published(&self, state: &IndexState) {
        {
            let mut claim = self.lock();
            match state {
                IndexState::Ready { .. } => claim.ready = true,
                IndexState::Rebuilding { .. } => {
                    claim.ready = false;
                    claim.rebuilt = true;
                }
                _ => {}
            }
        }
        if !matches!(state, IndexState::Opening { .. }) {
            self.settled.set();
        }
    }

    /// The vault is closing: wake every claimant and grant nothing further.
    pub fn cancel(&self) {
        self.lock().cancelled = true;
        self.actor_started.set();
        self.settled.set();
        self.attached.notify_all();
    }

    /// `open_tree` was called: the tree's walk will ask for the claim itself.
    pub fn attach_tree(&self) {
        self.lock().tree_attached = true;
        self.attached.notify_all();
    }

    /// `open_tree` failed to start its thread after [`OpenCatchUp::attach_tree`]: the
    /// trigger may walk after all (if it has not already stood aside, see `claim`).
    pub fn detach_tree(&self) {
        let mut claim = self.lock();
        claim.tree_attached = false;
        if claim.stood_aside && !claim.claimed {
            eprintln!(
                "serat: the tree's thread could not start after the open's trigger stood \
                 aside; the open's catch-up is owed to the next open"
            );
        }
    }

    /// Whether a tree stream is attached.
    #[must_use]
    pub fn tree_attached(&self) -> bool {
        self.lock().tree_attached
    }

    /// Whether the caller's walk is the open's one authoritative walk. `from_tree` is
    /// the tree's own request; the other caller is the application's trigger, which
    /// stands aside for a tree.
    #[must_use]
    pub fn claim(&self, from_tree: bool) -> bool {
        self.claim_inner(from_tree, false, false)
    }

    /// The application's own trigger's claim. `painted` is whether the first paint
    /// arrived (no paint, no tree to wait for); `bench_walk` is the benchmark's need for
    /// a walk even when the index was rebuilt. The grace for a tree is spent only when
    /// there is something to claim (or the benchmark needs the walk), and only after a
    /// paint.
    #[must_use]
    pub fn claim_standalone(&self, painted: bool, bench_walk: bool) -> bool {
        self.claim_inner(false, painted, bench_walk)
    }

    fn claim_inner(&self, from_tree: bool, wait_for_tree: bool, bench_walk: bool) -> bool {
        // The tree never waits for an actor that does not exist yet (FR-VLT-01's 2 s,
        // goal 5): it is refused at once and walks name-and-kind only, and the
        // catch-up it would have fed is owed as a rescan.
        if from_tree && !self.actor_started.is_set() {
            self.owe();
            return false;
        }
        // The application's own trigger runs on a thread of its own and may wait: this
        // ends when the actor is spawned, when its spawn failed (the caller starts it
        // regardless) or at the vault's cancel.
        while !self.actor_started.wait(Duration::from_secs(1)) {}
        if !self.settled.wait(self.bound) {
            eprintln!(
                "serat: the index had not settled after {:?}; the open's catch-up is owed \
                 as a rescan",
                self.bound
            );
            self.owe();
            return false;
        }
        let mut claim = self.lock();
        if !from_tree
            && wait_for_tree
            && !claim.tree_attached
            && !claim.cancelled
            && ((claim.ready && !claim.rebuilt) || bench_walk)
        {
            // The grace window: the front end's tree, if it is coming, is coming now.
            claim = self
                .attached
                .wait_timeout_while(claim, self.grace, |c| !c.tree_attached && !c.cancelled)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        if !from_tree && claim.tree_attached {
            claim.stood_aside = true;
        }
        if claim.cancelled
            || claim.claimed
            || !claim.ready
            || claim.rebuilt
            || (!from_tree && claim.tree_attached)
        {
            return false;
        }
        claim.claimed = true;
        true
    }

    /// Whether the claim has been granted.
    #[must_use]
    pub fn claimed(&self) -> bool {
        self.lock().claimed
    }
}

/// On unwind out of the catch-up: close the journal and owe a rescan.
struct UnwindGuard<'a>(&'a Indexer);

impl Drop for UnwindGuard<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.walk_failed();
        }
    }
}

/// What runs once the open's catch-up has finished (see [`Indexer::on_caught_up`]).
type CaughtUpHook = Arc<dyn Fn(bool) + Send + Sync>;

/// Brings the index into agreement with the disk, for one open vault.
pub struct Indexer {
    health: Mutex<Health>,
    on_damage: Mutex<Option<OnDamage>>,
    on_behind: Mutex<Option<OnBehind>>,
    /// Added to the clock `failing` and `behind` are timed by. Zero but in tests.
    moved: Mutex<Duration>,
    /// Where a test has stopped that clock.
    #[cfg(test)]
    stopped_at: Mutex<Option<Instant>>,
    /// What was logged of the index's health. For tests.
    #[cfg(test)]
    said: Mutex<Vec<&'static str>>,
    /// Whole-vault walks started. For tests.
    #[cfg(test)]
    walks: std::sync::atomic::AtomicUsize,
    /// The error the next round is to end with. For tests.
    #[cfg(test)]
    round_error: Mutex<Option<IndexError>>,
    /// Make every walk fail. For tests.
    #[cfg(test)]
    walk_fails: AtomicBool,
    later: Arc<LaterTry>,
    refused: Mutex<Option<RefusedNotes>>,
    refused_reads: RefusedReads,
    #[cfg(test)]
    bulk_loads: std::sync::atomic::AtomicUsize,
    vault: Arc<Vault>,
    slot: IndexHandleSlot,
    notifier: Arc<ChangeNotifier>,
    deferred: Mutex<Deferred>,
    journal: Mutex<Option<Journal>>,
    /// The vault is closing: reconciliation reads are refused ([`Stoppable`]).
    stop: AtomicBool,
    /// Wall-clock ms taken immediately before the session's watcher was armed (ADR-0015
    /// section 2 as amended; task #78); the open's catch-up records it as
    /// `caught_up_from_ms` when it completes. 0 until [`Indexer::window_opened`] has
    /// been called, which makes the next catch-up hash every file: conservative, never
    /// wrong.
    window_start_ms: AtomicI64,
    /// When the index writer was last given work (task #69: the background check waits for
    /// it to be idle).
    activity: Arc<crate::quick_check::Activity>,
    /// Called once the open's catch-up has finished, with whether the previous session ended
    /// uncleanly (task #69).
    after_catch_up: Mutex<Option<CaughtUpHook>>,
    /// The catch-up found no index handle yet and owes a rescan; the hook runs once that
    /// rescan has run (task #69), so an unclean open cannot skip its background check.
    hook_owed: AtomicBool,
    #[cfg(test)]
    before_load: Mutex<Option<LoadHook>>,
}

impl std::fmt::Debug for Indexer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Indexer").finish_non_exhaustive()
    }
}

impl Indexer {
    /// An indexer over `slot`, the place the index actor puts its handle.
    #[must_use]
    pub fn new(vault: Arc<Vault>, slot: IndexHandleSlot, notifier: Arc<ChangeNotifier>) -> Self {
        Self {
            health: Mutex::default(),
            on_damage: Mutex::new(None),
            on_behind: Mutex::new(None),
            moved: Mutex::default(),
            #[cfg(test)]
            stopped_at: Mutex::default(),
            #[cfg(test)]
            said: Mutex::default(),
            #[cfg(test)]
            walks: std::sync::atomic::AtomicUsize::default(),
            #[cfg(test)]
            round_error: Mutex::default(),
            #[cfg(test)]
            walk_fails: AtomicBool::default(),
            later: Arc::default(),
            refused: Mutex::new(None),
            refused_reads: Mutex::default(),
            #[cfg(test)]
            bulk_loads: Default::default(),
            vault,
            slot,
            notifier,
            deferred: Mutex::new(Deferred::default()),
            journal: Mutex::new(None),
            stop: AtomicBool::new(false),
            window_start_ms: AtomicI64::new(0),
            activity: Arc::new(crate::quick_check::Activity::new()),
            after_catch_up: Mutex::new(None),
            hook_owed: AtomicBool::new(false),
            #[cfg(test)]
            before_load: Mutex::new(None),
        }
    }

    /// The writer's activity clock, shared with the save path.
    #[must_use]
    pub fn activity(&self) -> &Arc<crate::quick_check::Activity> {
        &self.activity
    }

    /// Run `f` when the open's catch-up has finished, with whether the previous session
    /// ended uncleanly. One hook; a second call replaces the first.
    pub fn on_caught_up(&self, f: impl Fn(bool) + Send + Sync + 'static) {
        *self
            .after_catch_up
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(f));
    }

    /// The vault is closing: abandon work in progress, including the detached catch-up
    /// thread, and start none.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// Whether the vault is closing.
    #[must_use]
    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn source(&self) -> Stoppable<'_> {
        Stoppable {
            vault: &self.vault,
            stop: &self.stop,
            bulk: None,
            refused: &self.refused_reads,
            record: false,
            #[cfg(test)]
            bulk_loads: &self.bulk_loads,
            #[cfg(test)]
            before_load: &self.before_load,
        }
    }

    fn bulk_source(&self) -> Stoppable<'_> {
        Stoppable {
            bulk: Some(self.vault.bulk()),
            ..self.source()
        }
    }

    /// Read again the files that were given up on because another process held a lease
    /// on them, `age` or longer ago (task #388). Nothing else would: the end of a lease
    /// changes no file and raises no event.
    pub(crate) fn retry_leased(&self, age: Duration) {
        let paths = self.vault.leased_since(age);
        if !paths.is_empty() {
            self.index_paths_from(&self.bulk_source(), &paths);
        }
    }

    /// Share `later` with whoever sees the index's states.
    #[must_use]
    pub fn with_later_try(mut self, later: Arc<LaterTry>) -> Self {
        self.later = later;
        self
    }

    /// Where the later try gets its paths: no index read on the vault thread.
    pub fn refused_notes_from(&self, f: impl Fn() -> Vec<String> + Send + Sync + 'static) {
        *self.refused.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(f));
    }

    /// One batch of the later try, if it is due. Past the watcher's queue, so it cannot
    /// overflow it into a rescan, and it sets no further try. Returns `now` while there is
    /// more, so the loop takes the watcher's events and comes back.
    fn try_refused(&self, now: Instant) -> Option<Instant> {
        if self.stopped() {
            return None;
        }
        {
            let later = self.later.lock();
            if later.pending.is_empty() && later.due.is_none_or(|due| now < due) {
                return later.due;
            }
        }
        // With no handle the paths would be deferred and come back through `index_paths`,
        // which enters refusals: the try stays owed instead.
        self.reconciler()?;
        let due = {
            let mut later = self.later.lock();
            let due = later.due.is_some_and(|due| now >= due);
            if due {
                later.due = None;
            }
            due
        };
        if due {
            let source = self
                .refused
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let paths = source.map(|f| f()).unwrap_or_default();
            self.later.lock().pending = paths
                .iter()
                .filter_map(|path| VaultPath::new(path).ok())
                .collect();
        }
        let batch: Vec<VaultPath> = {
            let mut later = self.later.lock();
            let count = later.pending.len().min(LATER_BATCH);
            later.pending.drain(..count).collect()
        };
        self.index_paths_from(&self.bulk_source(), &batch);
        let later = self.later.lock();
        if later.pending.is_empty() {
            later.due
        } else {
            Some(now)
        }
    }

    /// Whether a later try is owed. For tests.
    #[cfg(test)]
    pub(crate) fn later_try_owed(&self) -> bool {
        self.later.lock().due.is_some()
    }

    /// Read once more the files a watcher round was refused `age` or longer ago. A path
    /// refused now is not entered again: it waits for its next event or comparison. Only
    /// with an index handle, and through the bulk source, so that leased files share one
    /// wait.
    fn retry_refused(&self, age: Duration) {
        let refused = || {
            self.refused_reads
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        };
        if refused().is_empty() || self.reconciler().is_none() {
            return;
        }
        let paths: Vec<VaultPath> = {
            let mut refused = refused();
            let due: Vec<VaultPath> = refused
                .iter()
                .filter(|(_, at)| at.elapsed() >= age)
                .take(REFUSED_BATCH)
                .map(|(path, _)| path.clone())
                .collect();
            for path in &due {
                refused.remove(path);
            }
            due
        };
        self.index_paths_from(&self.bulk_source(), &paths);
    }

    /// The change notifier, shared with the save path.
    #[must_use]
    pub fn notifier(&self) -> &Arc<ChangeNotifier> {
        &self.notifier
    }

    /// `None` with no handle, and while the writer holds a batch: nothing new is taken in
    /// then, and no walk starts (architecture 3.1.2, rule 3).
    fn reconciler(&self) -> Option<Reconciler> {
        let guard = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        guard
            .as_ref()
            .filter(|handle| !handle.writer_status().holding())
            .map(Reconciler::new)
    }

    fn writer_status(&self) -> Option<Arc<WriterStatus>> {
        let guard = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        guard.as_ref().map(serat_index::IndexHandle::writer_status)
    }

    fn health(&self) -> std::sync::MutexGuard<'_, Health> {
        self.health.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now(&self) -> Instant {
        let now = Instant::now();
        #[cfg(test)]
        let now = self.stopped_at.lock().expect("clock").unwrap_or(now);
        now + *self.moved.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Stop the clock, so that only [`Indexer::advance`] moves it. For tests.
    #[cfg(test)]
    pub(crate) fn stop_clock(&self) {
        *self.stopped_at.lock().expect("clock") = Some(Instant::now());
    }

    /// Make every walk fail, or no longer. For tests.
    #[cfg(test)]
    pub(crate) fn fail_walks(&self, fail: bool) {
        self.walk_fails.store(fail, Ordering::SeqCst);
    }

    /// Whole-vault walks started. For tests.
    #[cfg(test)]
    pub(crate) fn walk_count(&self) -> usize {
        self.walks.load(Ordering::SeqCst)
    }

    /// The wait `failing` stands with. For tests.
    #[cfg(test)]
    pub(crate) fn failing_wait(&self) -> Option<Duration> {
        self.health().failing.map(|failing| failing.wait)
    }

    /// Log `line`, of the index's health.
    fn say(&self, line: &'static str) {
        #[cfg(test)]
        self.said.lock().expect("said").push(line);
        eprintln!("serat: {line}");
    }

    /// Move the clock on. For tests.
    #[cfg(test)]
    pub(crate) fn advance(&self, by: Duration) {
        *self.moved.lock().expect("moved") += by;
    }

    /// The next round ends with `error`, whatever it did. For tests.
    #[cfg(test)]
    pub(crate) fn fail_next_round(&self, error: IndexError) {
        *self.round_error.lock().expect("round error") = Some(error);
    }

    fn walk(&self) -> Result<Vec<SourceEntry>, VaultError> {
        #[cfg(test)]
        if self.walk_fails.load(Ordering::SeqCst) {
            return Err(VaultError::Io {
                path: String::new(),
                message: "a walk that fails".to_owned(),
            });
        }
        self.vault.walk()
    }

    /// Call `f` when the index is damaged and to be rebuilt. It must not block.
    pub fn on_damage(&self, f: impl Fn(Arc<WriterStatus>) -> bool + Send + Sync + 'static) {
        *self
            .on_damage
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(f));
    }

    /// Call `f` on every tick with why the index is behind, if it is.
    pub fn on_behind(&self, f: impl Fn(Option<IndexCause>) + Send + Sync + 'static) {
        *self
            .on_behind
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(f));
    }

    /// Forget what was wrong: the index is tried again from the start (*Try again*).
    pub fn reset_health(&self) {
        *self.health() = Health::default();
    }

    /// A rebuild read everything into a new index.
    pub(crate) fn index_rebuilt(&self) {
        let mut health = self.health();
        health.failing = None;
        health.stuck = false;
        health.said_behind = None;
    }

    /// The rebuild for damage kept the old index, and nothing more will end that.
    pub(crate) fn damage_kept(&self) {
        let writer = self.writer_status();
        let mut health = self.health();
        health.damaged = writer;
        health.stuck = true;
    }

    /// Whether damage stands that nothing more will be done about.
    pub(crate) fn damage_stands(&self) -> bool {
        self.health().stuck
    }

    /// Damage, wherever it was met: the handle is distrusted at once, so that a close from
    /// now on has the next open rebuild; the first time in an opening it is rebuilt.
    fn damage_met(&self) {
        let writer = {
            let mut guard = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(handle) = guard.as_mut() else {
                return;
            };
            handle.distrust();
            handle.writer_status()
        };
        {
            let mut health = self.health();
            if health
                .damaged
                .as_ref()
                .is_some_and(|met| Arc::ptr_eq(met, &writer))
            {
                return;
            }
            health.damaged = Some(Arc::clone(&writer));
            if std::mem::replace(&mut health.rebuild_spent, true) {
                health.stuck = true;
                return;
            }
        }
        eprintln!("serat: the index is damaged; rebuilding it");
        let hook = self
            .on_damage
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(hook) = hook
            && !hook(writer)
        {
            self.damage_kept();
        }
    }

    /// What the writer says of itself: damage, and saves it refused while it held a batch,
    /// which a comparison finds once the batch is stored.
    fn watch_writer(&self) {
        let Some(writer) = self.writer_status() else {
            return;
        };
        if writer.damaged() {
            self.damage_met();
        }
        if writer.holding() {
            return;
        }
        let refused = writer.refused_saves();
        let more = {
            let mut health = self.health();
            let before = match &health.refused {
                Some((of, count)) if Arc::ptr_eq(of, &writer) => *count,
                _ => 0,
            };
            health.refused = Some((writer, refused));
            refused > before
        };
        if more {
            self.deferred().rescan = true;
        }
    }

    /// Why search is behind, if it is (rule 6): damage at once, else the first of the
    /// troubles that has stood for [`BEHIND_AFTER`]. Once said it stays, with its last
    /// cause, until no trouble stands, damage waiting for its rebuild included, and no
    /// comparison is owed: a comparison that fails
    /// after a held batch was stored has not caught search up.
    fn behind(&self) -> Option<IndexCause> {
        // With no handle the state says what there is to say.
        let writer = self.writer_status()?;
        // Read before what is owed: a batch stored in between then leaves its debt seen.
        let troubles = writer.troubles();
        // A catch-up in progress (the journal is open) is a comparison still owed, and so
        // are the paths not yet taken in.
        let catching_up = self.journal().is_some();
        let owed = {
            let deferred = self.deferred();
            catching_up || deferred.rescan || !deferred.paths.is_empty()
        };
        let now = self.now();
        let mut health = self.health();
        let failing = health.failing.map(|f| (f.since, f.cause));
        let standing = if health.stuck {
            Some(IndexCause::Other)
        } else {
            first_standing(troubles, failing, now)
        };
        // Refused saves not yet counted are a comparison the next tick will owe.
        let refused = health
            .refused
            .as_ref()
            .filter(|(of, _)| Arc::ptr_eq(of, &writer))
            .map_or(0, |(_, count)| *count);
        let unsettled = troubles != serat_index::Troubles::default()
            || failing.is_some()
            || owed
            || writer.refused_saves() > refused
            // Damage that waits for its rebuild, which may wait for a running check.
            || health
                .damaged
                .as_ref()
                .is_some_and(|met| Arc::ptr_eq(met, &writer));
        health.said_behind = standing.or(health.said_behind.filter(|_| unsettled));
        health.said_behind
    }

    fn report_behind(&self) {
        let hook = self
            .on_behind
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(hook) = hook {
            hook(self.behind());
        }
    }

    /// A round failed. `comparison`: it compared the whole vault.
    fn failed(&self, error: Option<&IndexError>, comparison: bool) {
        if self.stopped() {
            return;
        }
        // The rebuild reads everything again.
        if error.is_some_and(|e| e.kind() == IndexErrorKind::Damaged) {
            self.damage_met();
            // No comparison is owed for it any more: left standing, its due time would
            // have every tick walk the whole vault where the index is kept.
            self.health().failing = None;
            return;
        }
        // A held batch, a close or a rebuild is not a failure of the round's own. The
        // comparison is owed, and runs as soon as there is something to run it.
        let held = self.writer_status().is_some_and(|w| w.holding());
        if held || matches!(error, Some(IndexError::WriterStopped | IndexError::Holding)) {
            self.deferred().rescan = true;
            return;
        }
        // A walk that fails has no SQLite code.
        let cause = error.map_or(IndexCause::Other, IndexError::cause);
        let now = self.now();
        let mut health = self.health();
        match &mut health.failing {
            Some(failing) => {
                failing.cause = cause;
                if comparison {
                    failing.wait = (failing.wait * 2).min(FAILING_CAP);
                    failing.due = now + failing.wait;
                }
            }
            None => {
                self.say(FAILED_LINE);
                health.failing = Some(Failing {
                    since: now,
                    cause,
                    wait: FAILING_FIRST,
                    due: now + FAILING_FIRST,
                });
            }
        }
    }

    /// A comparison went through: nothing is left to make up for.
    fn compared(&self) {
        if self.health().failing.take().is_some() {
            self.say(RECOVERED_LINE);
        }
    }

    /// Whether the previous session ended uncleanly, as the open index reports it.
    fn unclean(&self) -> bool {
        self.slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(serat_index::IndexHandle::opened_after_unclean_shutdown)
    }

    fn deferred(&self) -> std::sync::MutexGuard<'_, Deferred> {
        self.deferred.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn journal(&self) -> std::sync::MutexGuard<'_, Option<Journal>> {
        self.journal.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What a reconciliation did: tell the front end, or remember that the index may
    /// now disagree with the disk.
    fn settle(&self, result: Result<Outcome, IndexError>, comparison: bool) {
        #[cfg(test)]
        let result = match self.round_error.lock().expect("round error").take() {
            Some(error) => Err(error),
            None => result,
        };
        match result {
            // Nothing is announced here (ADR-0020 decision 3): a reconciliation that
            // changed the index did so through a committed batch, and the writer's commit
            // observer announced it after that commit.
            Ok(_) if comparison => self.compared(),
            Ok(_) => {}
            // Partly submitted: the only safe reading is that a catch-up is owed.
            Err(error) => self.failed(Some(&error), comparison),
        }
    }

    /// One drained batch of watcher paths (architecture 3.1.2 step 1).
    pub fn index_paths(&self, paths: &[VaultPath]) {
        let source = Stoppable {
            record: true,
            ..self.source()
        };
        self.index_paths_from(&source, paths);
    }

    fn index_paths_from(&self, source: &Stoppable<'_>, paths: &[VaultPath]) {
        if paths.is_empty() || self.stopped() {
            return;
        }
        self.activity.touch();
        if let Some(journal) = self.journal().as_mut() {
            journal.add_paths(paths);
        }
        let Some(reconciler) = self.reconciler() else {
            self.defer(paths);
            return;
        };
        let parser = CommonMarkParser::new();
        let vault = &*self.vault;
        self.settle(
            reconciler.index_paths(
                source,
                &parser,
                &|path, hash| vault.echo().take_echo(path, hash),
                paths,
            ),
            false,
        );
    }

    /// `VaultEvent::DirChanged(dir)`: one subtree.
    pub fn dir_changed(&self, dir: &VaultPath) {
        if self.stopped() {
            return;
        }
        self.activity.touch();
        if let Some(journal) = self.journal().as_mut() {
            journal.add_dir(dir);
        }
        let Some(reconciler) = self.reconciler() else {
            self.deferred().rescan = true;
            return;
        };
        self.reconcile_dir(&reconciler, dir);
    }

    fn reconcile_dir(&self, reconciler: &Reconciler, dir: &VaultPath) {
        let entries = match self.vault.walk_dir(dir) {
            Ok(entries) => entries,
            Err(_) => {
                self.failed(None, false);
                return;
            }
        };
        let parser = CommonMarkParser::new();
        self.settle(
            reconciler.reconcile_dir(&self.source(), &parser, dir, &entries),
            false,
        );
    }

    /// `RescanRequired` or an overflow: the whole vault, mtimes included.
    ///
    /// Inside the open's journal window it is journaled instead, and the replay runs it
    /// once the catch-up has finished: the catch-up's own comparison is what is in
    /// progress, and a rescan racing it would compare against rows it is still writing.
    pub fn rescan(&self) {
        if self.stopped() {
            return;
        }
        if let Some(journal) = self.journal().as_mut() {
            journal.rescan = true;
            return;
        }
        let Some(reconciler) = self.reconciler() else {
            self.deferred().rescan = true;
            return;
        };
        self.rescan_with(&reconciler);
    }

    fn rescan_with(&self, reconciler: &Reconciler) {
        #[cfg(test)]
        self.walks.fetch_add(1, Ordering::SeqCst);
        match self.walk() {
            Ok(entries) => {
                let parser = CommonMarkParser::new();
                self.settle(
                    reconciler.catch_up(
                        &self.bulk_source(),
                        &parser,
                        &entries,
                        CatchUp::PathsAndMtime,
                        // Compare only: ADR-0015 section 2 lets the open-time catch-up and a
                        // finished rebuild move the window, nothing else.
                        None,
                    ),
                    true,
                );
                self.later.arm();
            }
            Err(_) => self.failed(None, true),
        }
    }

    fn defer(&self, paths: &[VaultPath]) {
        let mut deferred = self.deferred();
        if deferred.rescan {
            return;
        }
        deferred.paths.extend(paths.iter().cloned());
        if deferred.paths.len() > DEFERRED_CAP {
            deferred.paths.clear();
            deferred.rescan = true;
        }
    }

    /// Work that arrived while the index had no handle (a rebuild was running), or
    /// that a failed reconciliation left owed. Called on the consumer's tick; a no-op
    /// until a handle exists.
    pub fn retry_deferred(&self) {
        self.retry_leased(LEASE_RETRY);
        self.retry_refused(LEASE_RETRY);
        // A comparison owed for a failure waits its turn; one owed for anything else is
        // due now.
        let now = self.now();
        let failing_due = self
            .health()
            .failing
            .is_some_and(|failing| now >= failing.due);
        {
            let deferred = self.deferred();
            if deferred.paths.is_empty() && !deferred.rescan && !failing_due {
                return;
            }
        }
        if self.reconciler().is_none() {
            return;
        }
        let (paths, rescan) = {
            let mut deferred = self.deferred();
            (
                std::mem::take(&mut deferred.paths),
                std::mem::take(&mut deferred.rescan),
            )
        };
        if rescan || failing_due {
            self.rescan();
        } else {
            let paths: Vec<VaultPath> = paths.into_iter().collect();
            self.index_paths(&paths);
        }
        // The catch-up that found no handle owed this rescan; now the handle is here, so the
        // background check it would have started is started (task #69).
        if self.hook_owed.swap(false, Ordering::SeqCst) {
            self.run_caught_up_hook(self.unclean());
        }
    }

    /// Records the open-time window start: the time taken immediately before the
    /// watcher is armed, which the open's catch-up hands to the reconciler (task #78).
    /// Call before any walk.
    pub fn window_opened(&self, ms: i64) {
        self.window_start_ms.store(ms, Ordering::SeqCst);
    }

    /// The open's authoritative walk is about to start: journal what the consumer
    /// handles until the catch-up has finished. The window start is not touched here:
    /// it predates the watcher ([`Indexer::window_opened`]).
    pub fn walk_started(&self) {
        *self.journal() = Some(Journal::default());
    }

    /// Whether a whole-vault rescan is owed. For tests.
    #[cfg(test)]
    pub(crate) fn rescan_owed(&self) -> bool {
        self.deferred().rescan
    }

    /// A rebuild that gave up may have cost a round its reader: compare everything on
    /// the next tick.
    pub(crate) fn owe_rescan_after_rebuild(&self) {
        self.deferred().rescan = true;
    }

    /// Record that the open's catch-up did not run and a rescan is owed. The
    /// caught-up hook runs after that rescan.
    pub fn owe_rescan(&self) {
        self.deferred().rescan = true;
        self.hook_owed.store(true, Ordering::SeqCst);
    }

    /// The walk that was to feed the catch-up failed or panicked: close the journal
    /// (it would otherwise grow for the rest of the session) and owe a whole-vault
    /// rescan, which is what the catch-up would have been.
    pub fn walk_failed(&self) {
        *self.journal() = None;
        self.owe_rescan();
    }

    /// The open's catch-up (ADR-0015 section 2): `entries` are the tree walk's, sorted.
    /// Runs on the caller's thread; the application gives it one of its own. Replays
    /// the journal when done (module note).
    pub fn catch_up(&self, entries: &[SourceEntry]) {
        if self.stopped() {
            *self.journal() = None;
            return;
        }
        let Some(reconciler) = self.reconciler() else {
            // `Ready` is published before the actor's handle reaches the slot, and a
            // rebuild takes the handle out; either way the comparison is owed, and a
            // rescan is it. (The open's own rebuild never gets here: it is not claimed.)
            *self.journal() = None;
            self.deferred().rescan = true;
            self.hook_owed.store(true, Ordering::SeqCst);
            return;
        };
        // A panic below (the reconciler, the replay) must not leave the journal open for
        // the rest of the session, which would swallow every `RescanRequired`.
        let _unwind = UnwindGuard(self);
        self.activity.touch();
        let parser = CommonMarkParser::new();
        // The architect's ruling (ADR-0015 section 2): the open compares mtimes whatever
        // the last shutdown was. The marker only schedules the background quick_check (task
        // #69, `crate::quick_check`), started from the hook below once this catch-up is done.
        let unclean = self.unclean();
        if unclean {
            eprintln!("serat: the previous session did not close cleanly; comparing mtimes");
        }
        self.settle(
            reconciler.catch_up(
                &self.bulk_source(),
                &parser,
                entries,
                CatchUp::PathsAndMtime,
                Some(self.window_start_ms.load(Ordering::SeqCst)),
            ),
            true,
        );
        self.replay_journal();
        self.later.arm();
        self.activity.touch();
        self.run_caught_up_hook(unclean);
    }

    fn run_caught_up_hook(&self, unclean: bool) {
        let hook = self
            .after_catch_up
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(hook) = hook {
            hook(unclean);
        }
    }

    /// Replays what the consumer journaled while the walk and catch-up ran. A catch-up
    /// that was stopped mid-run (the vault is closing) skips the replay: whatever it
    /// left is found by the next open's catch-up, which compares every mtime, so the
    /// index self-heals (C-02).
    fn replay_journal(&self) {
        loop {
            let batch = {
                let mut guard = self.journal();
                match guard.as_mut() {
                    Some(journal) if !journal.is_empty() && !self.stopped() => {
                        std::mem::take(journal)
                    }
                    _ => {
                        *guard = None;
                        return;
                    }
                }
            };
            // Asked before each round: a batch held meanwhile ends the replay, and what
            // it had is owed as one comparison.
            let Some(reconciler) = self.reconciler() else {
                *self.journal() = None;
                self.deferred().rescan = true;
                return;
            };
            if batch.rescan {
                // Covers every path and directory in the batch.
                self.rescan_with(&reconciler);
                continue;
            }
            for dir in &batch.dirs {
                self.reconcile_dir(&reconciler, dir);
            }
            let paths: Vec<VaultPath> = batch.paths.into_iter().collect();
            let parser = CommonMarkParser::new();
            self.settle(
                reconciler.index_paths(&self.source(), &parser, &|_, _| false, &paths),
                false,
            );
        }
    }

    /// The consumer's tick: owed work, then the trailing `index://changed`. Returns when
    /// the tick next has something to do.
    pub fn tick(&self, now: Instant) -> Option<Instant> {
        if !self.stopped() {
            self.watch_writer();
        }
        self.retry_deferred();
        let more = self.try_refused(now);
        if !self.stopped() {
            self.report_behind();
        }
        match (more, self.notifier.poll(now)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::unread_tests::Refused;
    use serat_core::IndexWriter as _;
    use serat_index::IndexHandle;

    // #404. Mutants, run by hand: no batching leaves the first tick with nothing more to do;
    // arming in `try_refused` leaves a try owed after it; no reset on `Rebuilding` keeps the
    // old time.
    #[test]
    fn the_later_try_is_one_in_batches_and_a_rebuild_sets_it_anew() {
        let dir = vault_dir("later");
        let (indexer, _) = indexer(&dir, slot_with(&dir));
        let asked = Arc::new(Mutex::new(0));
        let count = Arc::clone(&asked);
        indexer.refused_notes_from(move || {
            *count.lock().expect("asked") += 1;
            (0..LATER_BATCH + 1).map(|i| format!("{i}.md")).collect()
        });
        let after = || Instant::now() + LATER_TRY + Duration::from_secs(1);
        let ready = IndexState::Ready { note_count: 0 };
        let rebuilding = IndexState::Rebuilding {
            reason: crate::ipc::RebuildReason::UserRequested,
            done: 0,
            total: 0,
            walk_complete: false,
        };

        // A `Ready` that follows no rebuild owes nothing.
        indexer.later.index_published(&ready);
        assert!(!indexer.later_try_owed());
        indexer.later.index_published(&rebuilding);
        indexer.later.index_published(&ready);
        assert!(indexer.later_try_owed());
        indexer.later.index_published(&rebuilding);
        assert!(!indexer.later_try_owed(), "the new rebuild sets its own");
        indexer.later.index_published(&ready);

        assert!(indexer.try_refused(Instant::now()).is_some());
        assert_eq!(*asked.lock().expect("asked"), 0, "not due");
        let now = after();
        assert_eq!(indexer.try_refused(now), Some(now), "a batch is left");
        assert_eq!(indexer.try_refused(after()), None);
        assert_eq!(indexer.try_refused(after()), None);
        assert_eq!(*asked.lock().expect("asked"), 1);
        assert!(!indexer.later_try_owed(), "it sets no further one");

        // A closing vault reads nothing more.
        indexer.later.arm();
        indexer.stop();
        assert_eq!(indexer.try_refused(after()), None);
        assert_eq!(*asked.lock().expect("asked"), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn reconciler_flush(indexer: &Indexer) {
        let slot = indexer.slot.lock().expect("slot");
        let handle = slot.as_ref().expect("handle");
        handle.writer().flush().expect("flush");
    }

    fn waiting(indexer: &Indexer) -> usize {
        indexer.refused_reads.lock().expect("refused").len()
    }

    /// Nothing is read: the hook set for the next read is still there.
    fn reads_nothing(indexer: &Indexer, round: impl FnOnce()) -> bool {
        *indexer.before_load.lock().expect("hook") = Some(Box::new(|_: &Vault| {}));
        round();
        indexer.before_load.lock().expect("hook").take().is_some()
    }

    // #404. Mutants, run by hand: no `record` in `index_paths`, or no retry from the tick,
    // leaves the old row; `record` in `source()` or `bulk_source()` enters a path again;
    // the retry through `source()` counts no bulk load.
    #[test]
    fn a_file_refused_in_a_watcher_round_is_read_once_more() {
        let dir = vault_dir("refused-note");
        let outside = vault_dir("refused-note-outside");
        let (indexer, _) = indexer(&dir, slot_with(&dir));
        let a = VaultPath::new("a.md").expect("path");
        let c = VaultPath::new("c.md").expect("path");
        indexer.index_paths(std::slice::from_ref(&a));
        reconciler_flush(&indexer);
        let old = hash_of(&dir, "a.md").expect("row");

        std::fs::write(dir.join("a.md"), "# a, edited\n").expect("edit");
        let Some(mut edited) = Refused::hold(&dir.join("a.md")) else {
            return;
        };
        let mut new = Refused::new(&outside, &dir, "c.md").expect("refused");
        indexer.index_paths(&[a.clone(), c.clone()]);
        reconciler_flush(&indexer);
        assert_eq!(waiting(&indexer), 2);
        assert_eq!(
            hash_of(&dir, "a.md"),
            Some(old.clone()),
            "the text from before"
        );
        assert_eq!(hash_of(&dir, "c.md"), None);
        // Not yet due.
        assert!(reads_nothing(&indexer, || {
            indexer.tick(Instant::now());
        }));

        edited.free();
        new.free();
        let bulk = indexer.bulk_loads.load(Ordering::SeqCst);
        // Sixty seconds on: the tick does it.
        let then = Instant::now()
            .checked_sub(LEASE_RETRY)
            .expect("the clock has run that long");
        for at in indexer.refused_reads.lock().expect("refused").values_mut() {
            *at = then;
        }
        indexer.tick(Instant::now());
        reconciler_flush(&indexer);
        assert_ne!(hash_of(&dir, "a.md"), Some(old));
        assert!(hash_of(&dir, "c.md").is_some());
        assert_eq!(indexer.bulk_loads.load(Ordering::SeqCst), bulk + 2);
        assert_eq!(waiting(&indexer), 0);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn the_later_try_waits_for_an_index_handle() {
        let dir = vault_dir("later-no-handle");
        let (indexer, _) = indexer(&dir, slot_with(&dir));
        let asked = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&asked);
        indexer.refused_notes_from(move || {
            flag.store(true, Ordering::SeqCst);
            vec!["a.md".to_owned()]
        });
        indexer.later.arm();
        let due = Instant::now() + LATER_TRY * 2;
        let handle = indexer.slot.lock().expect("slot").take();
        assert_eq!(indexer.try_refused(due), None);
        assert!(!asked.load(Ordering::SeqCst), "nothing taken");
        assert!(indexer.later_try_owed());
        assert!(indexer.deferred().paths.is_empty(), "nothing deferred");

        *indexer.slot.lock().expect("slot") = handle;
        assert_eq!(indexer.try_refused(due), None);
        assert!(asked.load(Ordering::SeqCst));
        assert!(!indexer.later_try_owed());
        reconciler_flush(&indexer);
        assert!(hash_of(&dir, "a.md").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_still_refused_is_not_read_a_third_time_and_only_a_watcher_round_enters_one() {
        let dir = vault_dir("refused-again");
        let outside = vault_dir("refused-again-outside");
        let (indexer, _) = indexer(&dir, slot_with(&dir));
        let c = VaultPath::new("c.md").expect("path");
        let Some(mut held) = Refused::new(&outside, &dir, "c.md") else {
            return;
        };

        // Comparisons, and the 30 s try, enter nothing.
        indexer.rescan();
        indexer.walk_started();
        indexer.dir_changed(&VaultPath::new("sub").expect("path"));
        let entries = indexer.vault.walk().expect("walk");
        indexer.catch_up(&entries);
        assert_eq!(waiting(&indexer), 0);
        indexer.refused_notes_from(|| vec!["c.md".to_owned()]);
        indexer.later.arm();
        indexer.try_refused(Instant::now() + LATER_TRY * 2);
        assert_eq!(waiting(&indexer), 0);

        indexer.index_paths(std::slice::from_ref(&c));
        assert_eq!(waiting(&indexer), 1);
        indexer.retry_refused(Duration::ZERO);
        assert_eq!(waiting(&indexer), 0, "refused again, and not entered");
        assert!(reads_nothing(&indexer, || indexer.retry_refused(Duration::ZERO)));

        // A path that a later read does not refuse is taken off.
        indexer.index_paths(std::slice::from_ref(&c));
        held.free();
        indexer.rescan();
        assert_eq!(waiting(&indexer), 0);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&outside);
    }

    /// Counts the files it is asked for and gives each one line.
    #[derive(Default)]
    struct Lines(std::sync::atomic::AtomicUsize);

    impl serat_core::AssetExtractor for Lines {
        fn claims(&self, mime: &str) -> Option<serat_core::ExtractorVersion> {
            (mime == "application/pdf").then_some(serat_core::ExtractorVersion {
                name: "pdf",
                version: 1,
            })
        }

        fn extract(
            &self,
            _: &VaultPath,
            _: serat_core::ContentHash,
        ) -> serat_core::ExtractionOutcome {
            self.0.fetch_add(1, Ordering::SeqCst);
            let line = serat_core::ExtractedBlock {
                kind: "para",
                heading_level: None,
                text: "the text of the binary".to_owned(),
                locator: "p:1".to_owned(),
                heading_path: Vec::new(),
            };
            serat_core::ExtractionOutcome::Extracted {
                extractor: serat_core::ExtractorVersion {
                    name: "pdf",
                    version: 1,
                },
                extracted_at: 1,
                page_count: Some(1),
                needs_ocr: false,
                truncated: false,
                blocks: Box::new(std::iter::once(Ok(line))),
            }
        }

        fn is_current(&self, _: &str, _: serat_core::ContentHash) -> bool {
            true
        }
    }

    #[test]
    fn an_online_only_binary_refused_on_the_disk_is_indexed_by_the_retry() {
        let dir = vault_dir("refused-binary");
        std::fs::write(dir.join("doc.pdf"), "%PDF").expect("fixture");
        let away = Arc::new(AtomicBool::new(true));
        let marked = Arc::clone(&away);
        let vault = Vault::open(&dir)
            .expect("vault")
            .with_not_local(move |rel| rel == "doc.pdf" && marked.load(Ordering::SeqCst));
        let notifier = Arc::new(ChangeNotifier::new(
            "v1".to_owned(),
            Arc::new(Events::default()),
        ));
        let indexer = Indexer::new(Arc::new(vault), slot_with(&dir), notifier);
        let online_only = || {
            reconciler_flush(&indexer);
            let conn = rusqlite::Connection::open(dir.join(".serat").join("index.db")).expect("db");
            conn.query_row("SELECT count(*) FROM notes WHERE local = 0", [], |row| {
                row.get::<_, i64>(0)
            })
            .expect("count")
        };
        let pdf = VaultPath::new("doc.pdf").expect("path");
        indexer.index_paths(std::slice::from_ref(&pdf));
        assert_eq!(online_only(), 1);
        // The extraction queue, with an extractor in this process.
        let extracted = Arc::new(Lines::default());
        let queue = {
            let slot = indexer.slot.lock().expect("slot");
            serat_index::ExtractionQueue::start(
                &dir.join(".serat"),
                slot.as_ref().expect("handle").writer(),
                Arc::clone(&extracted) as Arc<dyn serat_core::AssetExtractor>,
                serat_index::QueueOptions::default(),
            )
            .expect("queue")
        };
        let text = || {
            let conn = rusqlite::Connection::open(dir.join(".serat").join("index.db")).ok()?;
            conn.query_row(
                "SELECT b.text FROM blocks b JOIN notes n ON n.id = b.note_id \
                 WHERE n.path = 'doc.pdf'",
                [],
                |row| row.get::<_, String>(0),
            )
            .ok()
        };

        away.store(false, Ordering::SeqCst);
        let Some(mut held) = Refused::hold(&dir.join("doc.pdf")) else {
            return;
        };
        indexer.index_paths(std::slice::from_ref(&pdf));
        assert_eq!(online_only(), 1, "the row stays");
        assert_eq!(waiting(&indexer), 1);

        assert_eq!(
            extracted.0.load(Ordering::SeqCst),
            0,
            "online only: not extracted"
        );
        held.free();
        indexer.retry_refused(Duration::ZERO);
        assert_eq!(online_only(), 0);
        let deadline = Instant::now() + Duration::from_secs(20);
        while text().is_none() {
            assert!(Instant::now() < deadline, "no text was extracted");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(text().as_deref(), Some("the text of the binary"));
        drop(queue);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refused_reads_are_tried_in_batches_and_at_most_so_many_are_held() {
        let dir = vault_dir("refused-many");
        let (indexer, _) = indexer(&dir, slot_with(&dir));
        let path = |i: usize| VaultPath::new(format!("{i}.md")).expect("path");
        indexer
            .refused_reads
            .lock()
            .expect("refused")
            .extend((0..300).map(|i| (path(i), Instant::now())));
        // With no index handle they are kept for when there is one.
        let handle = indexer.slot.lock().expect("slot").take();
        indexer.retry_refused(Duration::ZERO);
        assert_eq!(waiting(&indexer), 300);
        *indexer.slot.lock().expect("slot") = handle;
        indexer.retry_refused(Duration::ZERO);
        assert_eq!(waiting(&indexer), 300 - REFUSED_BATCH);
        // An event between two ticks is handled, ahead of the rest.
        std::fs::write(dir.join("event.md"), "# event\n").expect("new");
        indexer.index_paths(&[VaultPath::new("event.md").expect("path")]);
        reconciler_flush(&indexer);
        assert!(hash_of(&dir, "event.md").is_some());
        assert_eq!(waiting(&indexer), 300 - REFUSED_BATCH);
        indexer.retry_refused(Duration::ZERO);
        assert_eq!(waiting(&indexer), 0);

        indexer
            .refused_reads
            .lock()
            .expect("refused")
            .extend((0..DEFERRED_CAP).map(|i| (path(i), Instant::now())));
        // A folder reported as a path is refused too.
        std::fs::create_dir(dir.join("folder.md")).expect("folder");
        indexer.index_paths(&[VaultPath::new("folder.md").expect("path")]);
        assert_eq!(waiting(&indexer), DEFERRED_CAP);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A vault with notes in two folders, indexed in a folder of its own, so that the
    /// vault can be moved with the index open.
    fn indexed_apart(name: &str) -> (std::path::PathBuf, std::path::PathBuf, Indexer) {
        let (dir, index) = (vault_dir(name), vault_dir(&format!("{name}-index")));
        for sub in ["one", "two"] {
            std::fs::create_dir(dir.join(sub)).expect("fixture");
            std::fs::write(dir.join(sub).join("n.md"), "# n\n").expect("fixture");
        }
        let (indexer, _) = indexer(&dir, slot_with(&index));
        indexer.catch_up(&walk(&indexer));
        reconciler_flush(&indexer);
        assert!(hash_of(&index, "two/n.md").is_some());
        (dir, index, indexer)
    }

    /// Task #399: the folder goes while the open's walk runs, and is back before it
    /// ends. The walk is an error, so no catch-up takes its short listing.
    #[test]
    fn a_folder_gone_during_a_walk_removes_no_row() {
        let (dir, index, indexer) = indexed_apart("mid-walk");
        let away = dir.with_extension("away");
        let _ = std::fs::remove_dir_all(&away);
        let (mut step, mut entries) = (0, Vec::new());
        let walked = indexer.vault.walk_tree_with_metadata("", |folder, listed| {
            step += 1;
            match step {
                1 => std::fs::rename(&dir, &away).expect("go"),
                2 => std::fs::rename(&away, &dir).expect("return"),
                _ => {}
            }
            entries.extend(serat_core::source_entries(folder, &listed));
        });
        if walked.is_ok() {
            entries.sort_by(|a, b| a.path.as_str().cmp(b.path.as_str()));
            indexer.catch_up(&entries);
            reconciler_flush(&indexer);
        }
        for note in ["a.md", "one/n.md", "two/n.md"] {
            assert!(hash_of(&index, note).is_some(), "{note}");
        }
        assert!(walked.is_err());
        let _ = std::fs::rename(&away, &dir);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&index);
    }

    /// A note whose read the folder refused is kept for the later try, as one the disk
    /// refused is.
    #[test]
    fn a_read_refused_for_the_folder_is_tried_again() {
        let (dir, index, indexer) = indexed_apart("folder-refused");
        let away = dir.with_extension("away");
        let _ = std::fs::remove_dir_all(&away);
        std::fs::rename(&dir, &away).expect("go");
        std::fs::create_dir(&dir).expect("empty");
        indexer.index_paths(&[p("a.md")]);
        reconciler_flush(&indexer);
        assert_eq!(waiting(&indexer), 1);
        assert!(hash_of(&index, "a.md").is_some(), "the row stays");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&away);
        let _ = std::fs::remove_dir_all(&index);
    }

    fn vault_dir(name: &str) -> std::path::PathBuf {
        let dir =
            crate::test_temp_dir().join(format!("serat-consumer-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("fixture");
        std::fs::write(dir.join("a.md"), "# a\n").expect("fixture");
        std::fs::write(dir.join("b.md"), "# b\n").expect("fixture");
        dir
    }

    fn hash_of(dir: &std::path::Path, path: &str) -> Option<String> {
        let conn = rusqlite::Connection::open(dir.join(".serat").join("index.db")).ok()?;
        conn.query_row("SELECT hash FROM notes WHERE path = ?1", [path], |row| {
            row.get(0)
        })
        .ok()
    }

    fn slot_with(dir: &std::path::Path) -> IndexHandleSlot {
        let handle = IndexHandle::open(&dir.join(".serat")).expect("index");
        Arc::new(Mutex::new(Some(handle)))
    }

    fn indexer(dir: &std::path::Path, slot: IndexHandleSlot) -> (Indexer, Arc<Mutex<Vec<u64>>>) {
        let events = Arc::new(Events::default());
        let seen: Arc<Mutex<Vec<u64>>> = Arc::default();
        let sink = Arc::clone(&seen);
        events.install_changed(move |c| sink.lock().expect("seen").push(c.generation));
        let notifier = Arc::new(ChangeNotifier::with_interval(
            "v1".to_owned(),
            events,
            Duration::ZERO,
        ));
        let vault = Arc::new(Vault::open(dir).expect("vault"));
        (Indexer::new(vault, slot, notifier), seen)
    }

    /// As [`indexer`], with the writer's commit observer driving the notifier, the way
    /// `open_vault` wires it (ADR-0020 decision 3): the only producer of `changed()`.
    fn observed_indexer(dir: &std::path::Path) -> (Indexer, Arc<Mutex<Vec<u64>>>) {
        let events = Arc::new(Events::default());
        let seen: Arc<Mutex<Vec<u64>>> = Arc::default();
        let sink = Arc::clone(&seen);
        events.install_changed(move |c| sink.lock().expect("seen").push(c.generation));
        let notifier = Arc::new(ChangeNotifier::with_interval(
            "v1".to_owned(),
            events,
            Duration::ZERO,
        ));
        let handle =
            IndexHandle::open_observed(&dir.join(".serat"), Some(notifier.commit_observer()))
                .expect("index");
        let vault = Arc::new(Vault::open(dir).expect("vault"));
        let slot: IndexHandleSlot = Arc::new(Mutex::new(Some(handle)));
        (Indexer::new(vault, slot, notifier), seen)
    }

    fn walk(indexer: &Indexer) -> Vec<SourceEntry> {
        indexer.vault.walk().expect("walk")
    }

    fn p(path: &str) -> VaultPath {
        VaultPath::new(path).expect("path")
    }

    #[test]
    fn the_notifier_emits_the_leading_edge_collapses_a_burst_and_never_loses_the_last() {
        let events = Arc::new(Events::default());
        let seen: Arc<Mutex<Vec<u64>>> = Arc::default();
        let sink = Arc::clone(&seen);
        events.install_changed(move |c| sink.lock().expect("seen").push(c.generation));
        let interval = Duration::from_secs(3600);
        let notifier = ChangeNotifier::with_interval("v1".to_owned(), events, interval);

        notifier.changed();
        notifier.changed();
        notifier.changed();
        assert_eq!(
            *seen.lock().expect("seen"),
            [1],
            "leading edge, then collapsed"
        );
        let due = notifier
            .poll(Instant::now())
            .expect("a trailing edge is owed");
        assert_eq!(*seen.lock().expect("seen"), [1], "not before the interval");
        assert!(notifier.poll(due).is_none());
        assert_eq!(
            *seen.lock().expect("seen"),
            [1, 3],
            "the final change is not lost"
        );
        assert_eq!(notifier.generation(), 3);

        notifier.close();
        notifier.changed();
        assert_eq!(
            *seen.lock().expect("seen"),
            [1, 3],
            "a closed vault emits nothing"
        );
    }

    #[test]
    fn a_batch_is_indexed_once_and_announced_only_when_it_changed_the_index() {
        let dir = vault_dir("batch");
        let (indexer, seen) = observed_indexer(&dir);
        indexer.catch_up(&walk(&indexer));
        assert!(hash_of(&dir, "a.md").is_some());
        let announced = seen.lock().expect("seen").len();

        // Nothing changed: the hash gate discards it and nothing is announced.
        indexer.index_paths(&[p("a.md"), p("b.md")]);
        assert_eq!(seen.lock().expect("seen").len(), announced);

        std::fs::write(dir.join("a.md"), "# a, edited\n").expect("edit");
        std::fs::remove_file(dir.join("b.md")).expect("delete");
        indexer.index_paths(&[p("a.md"), p("b.md"), p("never-existed.md")]);
        assert!(hash_of(&dir, "b.md").is_none(), "the delete was applied");
        assert!(seen.lock().expect("seen").len() > announced);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn our_own_echo_is_not_parsed_or_announced_again() {
        let dir = vault_dir("echo");
        let (indexer, seen) = observed_indexer(&dir);
        indexer.catch_up(&walk(&indexer));
        let announced = seen.lock().expect("seen").len();

        // The save is made after the round has read its rows: committed before it, the
        // hash gate alone would skip the file.
        let (slot, saved) = (Arc::clone(&indexer.slot), dir.join("a.md"));
        *indexer.before_load.lock().expect("hook") = Some(Box::new(move |vault: &Vault| {
            std::fs::write(&saved, "# a, saved by us\n").expect("edit");
            let slot = slot.lock().expect("slot");
            let handle = slot.as_ref().expect("handle");
            handle
                .apply(vault, &CommonMarkParser::new(), vault, &p("a.md"))
                .expect("apply");
            // A second index of the file would then be a commit of its own.
            handle.writer().flush().expect("flush");
        }));
        indexer.index_paths(&[p("a.md")]);
        assert_eq!(
            seen.lock().expect("seen").len(),
            announced + 1,
            "the save's commit is the only one"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn work_that_arrives_before_the_index_has_a_handle_is_kept_not_dropped() {
        let dir = vault_dir("deferred");
        let slot: IndexHandleSlot = Arc::new(Mutex::new(None));
        let (indexer, _) = indexer(&dir, Arc::clone(&slot));
        indexer.index_paths(&[p("a.md")]);
        indexer.dir_changed(&p("sub"));
        indexer.retry_deferred(); // still no handle: a no-op
        assert!(!dir.join(".serat").exists() || hash_of(&dir, "a.md").is_none());

        *slot.lock().expect("slot") = Some(IndexHandle::open(&dir.join(".serat")).expect("index"));
        indexer.tick(Instant::now());
        assert!(
            hash_of(&dir, "a.md").is_some(),
            "the owed work ran on the next tick"
        );
        assert!(
            hash_of(&dir, "b.md").is_some(),
            "a directory event owes a catch-up"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_rescan_walks_and_compares_mtimes() {
        let dir = vault_dir("rescan");
        let (indexer, _) = indexer(&dir, slot_with(&dir));
        indexer.catch_up(&walk(&indexer));
        let before = hash_of(&dir, "a.md").expect("indexed");
        std::fs::write(dir.join("a.md"), "# a, changed while events were dropped\n").expect("edit");
        std::fs::write(dir.join("c.md"), "# c\n").expect("new");
        indexer.rescan();
        assert_ne!(hash_of(&dir, "a.md").expect("indexed"), before);
        assert!(hash_of(&dir, "c.md").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Session one stores `stored_window`; session two edits `a.md` (same size, mtime
    /// reset to `T`) and catches up. Returns whether the edit was picked up.
    fn edit_at_equal_mtime_is_picked_up(name: &str, stored_offset_ms: i64) -> bool {
        let dir = vault_dir(name);
        let path = dir.join("a.md");
        let set_mtime = |t: std::time::SystemTime| {
            std::fs::File::options()
                .write(true)
                .open(&path)
                .expect("open")
                .set_modified(t)
                .expect("set_modified");
        };
        let t = std::time::SystemTime::now() - Duration::from_secs(60);
        let t_ms = i64::try_from(
            t.duration_since(std::time::UNIX_EPOCH)
                .expect("epoch")
                .as_millis(),
        )
        .expect("ms");
        set_mtime(t);
        let (indexer, _) = indexer(&dir, slot_with(&dir));
        indexer.window_opened(t_ms + stored_offset_ms);
        indexer.walk_started();
        indexer.catch_up(&walk(&indexer));
        let before = hash_of(&dir, "a.md").expect("indexed");

        let mut bytes = std::fs::read(&path).expect("read");
        let at = bytes.len() - 2;
        bytes[at] = b'Z';
        std::fs::write(&path, &bytes).expect("rewrite");
        set_mtime(t);
        indexer.window_opened(serat_index::rebuild::now_ms());
        indexer.walk_started();
        indexer.catch_up(&walk(&indexer));
        let changed = hash_of(&dir, "a.md").expect("indexed") != before;
        let _ = std::fs::remove_dir_all(&dir);
        changed
    }

    #[test]
    fn a_same_size_same_mtime_edit_after_the_window_start_is_a_candidate() {
        // Task #78: the stored window decides. A window at the file's mtime keeps the
        // equal-mtime edit a candidate; the negative control, a window 5 s later, does
        // not (so the test fails if the stored value is wrong in either direction).
        assert!(edit_at_equal_mtime_is_picked_up("window-equal-mtime", 0));
        assert!(!edit_at_equal_mtime_is_picked_up(
            "window-equal-mtime-control",
            5_000
        ));
    }

    #[test]
    fn a_file_created_during_the_walk_survives_the_catch_up() {
        // The race the journal closes: the walk predates the file, the watcher's batch
        // indexes it, and the catch-up then sees a row the walk lacks.
        let dir = vault_dir("journal");
        let (indexer, _) = indexer(&dir, slot_with(&dir));
        indexer.walk_started();
        let stale_walk = walk(&indexer);

        std::fs::write(dir.join("created-during.md"), "# created during the walk\n").expect("new");
        indexer.index_paths(&[p("created-during.md")]);
        assert!(hash_of(&dir, "created-during.md").is_some());

        indexer.catch_up(&stale_walk);
        assert!(
            hash_of(&dir, "created-during.md").is_some(),
            "the catch-up removed a file the watcher had just indexed"
        );
        assert!(
            indexer.journal().is_none(),
            "the journal ends with the catch-up"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Task #69 review. Mutant, run by hand: dropping the `hook_owed` store leaves the hook
    // uncalled after the owed rescan, so an unclean open whose catch-up found no handle skips
    // its check.
    #[test]
    fn an_unclean_open_whose_catch_up_found_no_handle_still_starts_its_check_after_the_rescan() {
        let dir = vault_dir("owed-check");
        let index_dir = dir.join(".serat");
        // A session that ended uncleanly: opened and dropped without close().
        drop(IndexHandle::open(&index_dir).expect("index"));
        let empty: IndexHandleSlot = Arc::new(Mutex::new(None));
        let (indexer, _) = indexer(&dir, Arc::clone(&empty));
        let calls: Arc<Mutex<Vec<bool>>> = Arc::default();
        let seen = Arc::clone(&calls);
        indexer.on_caught_up(move |unclean| seen.lock().expect("calls").push(unclean));

        // `Ready` before the handle reaches the slot: the catch-up cannot run.
        indexer.catch_up(&walk(&indexer));
        assert!(indexer.rescan_owed());
        assert!(
            calls.lock().expect("calls").is_empty(),
            "no handle, no verdict"
        );

        // The handle arrives; the owed rescan runs and the check is started, as unclean.
        *empty.lock().expect("slot") = Some(IndexHandle::open(&index_dir).expect("index"));
        indexer.retry_deferred();
        assert_eq!(*calls.lock().expect("calls"), vec![true]);
        // Once: another tick owes nothing.
        indexer.retry_deferred();
        assert_eq!(calls.lock().expect("calls").len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_open_compares_mtimes_after_a_clean_shutdown_and_after_an_unclean_one() {
        let dir = vault_dir("modes");
        let index_dir = dir.join(".serat");
        {
            let (indexer, _) = indexer(&dir, slot_with(&dir));
            indexer.catch_up(&walk(&indexer));
            let handle = indexer.slot.lock().expect("slot").take().expect("handle");
            handle.close().expect("clean close");
        }
        let before = hash_of(&dir, "a.md").expect("indexed");
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(dir.join("a.md"), "# a, edited while closed\n").expect("edit");

        // Clean: the marker is set, and the content comparison runs all the same.
        let (indexer, _) = indexer(&dir, slot_with(&dir));
        assert!(!indexer.unclean());
        indexer.catch_up(&walk(&indexer));
        let after_clean = hash_of(&dir, "a.md").expect("row");
        assert_ne!(after_clean, before, "a clean shutdown is not trusted");

        // Unclean: the handle was opened and dropped without close().
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(dir.join("a.md"), "# a, edited again\n").expect("edit");
        drop(indexer.slot.lock().expect("slot").take());
        let handle = IndexHandle::open(&index_dir).expect("index");
        drop(handle);
        let (indexer, _) = indexer_for(&dir);
        assert!(indexer.unclean());
        indexer.catch_up(&walk(&indexer));
        assert_ne!(hash_of(&dir, "a.md").expect("row"), after_clean);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_rescan_inside_the_journal_window_is_replayed_after_the_catch_up() {
        let dir = vault_dir("journal-rescan");
        let (indexer, _) = indexer(&dir, slot_with(&dir));
        indexer.walk_started();
        let stale_walk = walk(&indexer);
        std::fs::write(dir.join("c.md"), "# c\n").expect("new");
        indexer.rescan();
        assert!(hash_of(&dir, "c.md").is_none(), "journaled, not run");
        indexer.catch_up(&stale_walk);
        assert!(
            hash_of(&dir, "c.md").is_some(),
            "the replay re-ran the rescan"
        );
        assert!(indexer.journal().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_journal_is_capped_and_a_failed_walk_closes_it_and_owes_a_rescan() {
        let dir = vault_dir("journal-cap");
        let (indexer, _) = indexer(&dir, slot_with(&dir));
        indexer.walk_started();
        let many: Vec<VaultPath> = (0..DEFERRED_CAP + 1)
            .map(|n| p(&format!("n{n}.md")))
            .collect();
        indexer.journal().as_mut().expect("window").add_paths(&many);
        {
            let guard = indexer.journal();
            let journal = guard.as_ref().expect("window");
            assert!(
                journal.rescan && journal.paths.is_empty(),
                "overflow is a rescan"
            );
        }
        indexer.walk_failed();
        assert!(indexer.journal().is_none());
        assert!(indexer.deferred().rescan);
        indexer.tick(Instant::now());
        assert!(hash_of(&dir, "a.md").is_some(), "the owed rescan ran");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_catch_up_with_no_handle_owes_a_rescan_instead_of_vanishing() {
        let dir = vault_dir("no-handle");
        let slot: IndexHandleSlot = Arc::new(Mutex::new(None));
        let (indexer, _) = indexer(&dir, Arc::clone(&slot));
        indexer.walk_started();
        indexer.catch_up(&walk(&indexer));
        assert!(indexer.deferred().rescan);
        *slot.lock().expect("slot") = Some(IndexHandle::open(&dir.join(".serat")).expect("index"));
        indexer.tick(Instant::now());
        assert!(hash_of(&dir, "a.md").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stopped_indexer_does_no_further_work() {
        let dir = vault_dir("stopped");
        let (indexer, _) = indexer(&dir, slot_with(&dir));
        indexer.stop();
        indexer.catch_up(&walk(&indexer));
        indexer.index_paths(&[p("a.md")]);
        assert!(hash_of(&dir, "a.md").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stopped_reconciliation_keeps_every_row_it_could_not_read() {
        // `Stoppable::load` itself, which the Indexer's early returns never reach:
        // a catch-up over paths that have rows, run with the stop flag set.
        let dir = vault_dir("stoppable");
        let (indexer, _) = indexer(&dir, slot_with(&dir));
        indexer.catch_up(&walk(&indexer));
        let (a, b) = (hash_of(&dir, "a.md"), hash_of(&dir, "b.md"));
        assert!(a.is_some() && b.is_some());
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(dir.join("a.md"), "# a, edited\n").expect("edit");
        // A file with no row yet: stopping is not the disk refusing it (#404).
        std::fs::write(dir.join("c.md"), "# c\n").expect("new");

        indexer.stop();
        let reconciler = indexer.reconciler().expect("handle");
        let parser = CommonMarkParser::new();
        let entries = walk(&indexer);
        let oldest = entries.iter().map(|e| e.mtime_ms).min().expect("files");
        let outcome = reconciler
            .catch_up(
                &indexer.source(),
                &parser,
                &entries,
                CatchUp::PathsAndMtime,
                Some(serat_index::rebuild::now_ms()),
            )
            .expect("catch-up");
        // Every load failed, so the window may not move past any file's mtime: a file
        // the catch-up never read must stay a candidate for the next one (task #66).
        let window = indexer
            .slot
            .lock()
            .expect("slot")
            .as_ref()
            .expect("handle")
            .caught_up_from_ms()
            .expect("window");
        assert!(
            window <= oldest,
            "window {window} passed an unread file at {oldest}"
        );
        assert_eq!(outcome.removed, 0, "nothing removed");
        assert_eq!(outcome.upserted, 0, "nothing read, so nothing submitted");
        let by_path = reconciler
            .index_paths(&indexer.source(), &parser, &|_, _| false, &[p("a.md")])
            .expect("index_paths");
        assert_eq!(by_path.unreadable, 1, "unreadable is counted: {by_path:?}");
        assert_eq!(by_path.removed, 0);
        assert_eq!(hash_of(&dir, "a.md"), a, "rows survive");
        assert_eq!(hash_of(&dir, "b.md"), b);
        indexer
            .slot
            .lock()
            .expect("slot")
            .as_ref()
            .expect("handle")
            .writer()
            .flush()
            .expect("flush");
        assert_eq!(hash_of(&dir, "c.md"), None, "no row for a file never tried");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_panic_in_the_catch_up_closes_the_journal_and_owes_a_rescan() {
        let dir = vault_dir("unwind");
        let (indexer, _) = indexer(&dir, slot_with(&dir));
        indexer.walk_started();
        let guarded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _unwind = UnwindGuard(&indexer);
            panic!("catch-up failed (test)");
        }));
        assert!(guarded.is_err());
        assert!(indexer.journal().is_none());
        assert!(indexer.deferred().rescan);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_claim_is_granted_once_only_when_ready_and_never_after_a_rebuild() {
        let ready = IndexState::Ready { note_count: 1 };
        let rebuilding = IndexState::Rebuilding {
            reason: crate::ipc::RebuildReason::NoIndex,
            done: 0,
            total: 0,
            walk_complete: false,
        };
        let c = OpenCatchUp::new(Duration::from_secs(5), Duration::ZERO);
        c.index_published(&IndexState::Opening { reason: None });
        c.index_published(&ready);
        assert!(c.claim(false));
        assert!(!c.claim(true), "once per open vault");

        let c = OpenCatchUp::new(Duration::from_secs(5), Duration::ZERO);
        c.index_published(&rebuilding);
        c.index_published(&ready);
        assert!(!c.claim(true), "a rebuild is the reconciliation");

        let c = OpenCatchUp::new(Duration::from_secs(5), Duration::ZERO);
        c.attach_tree();
        c.index_published(&ready);
        assert!(!c.claim(false), "the trigger stands aside for a tree");
        assert!(c.claim(true));

        // The trigger waits its grace for a tree, and walks if none comes.
        let c = OpenCatchUp::new(Duration::from_secs(5), Duration::from_millis(40));
        c.index_published(&ready);
        assert!(c.claim_standalone(true, false));

        // No first paint, no grace: a headless run must not pay it.
        let c = OpenCatchUp::new(Duration::from_secs(5), Duration::from_secs(30));
        c.index_published(&ready);
        let started = Instant::now();
        assert!(c.claim_standalone(false, false));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "waited the grace"
        );

        // ...and stands aside for one that arrives within it.
        let c = Arc::new(OpenCatchUp::new(
            Duration::from_secs(5),
            Duration::from_secs(10),
        ));
        c.index_published(&ready);
        let attaching = Arc::clone(&c);
        let late = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(40));
            attaching.attach_tree();
        });
        assert!(!c.claim_standalone(true, false));
        late.join().expect("attach");

        let c = OpenCatchUp::new(Duration::from_millis(30), Duration::ZERO);
        assert!(
            !c.claim(true),
            "a bounded wait for an index that never settles"
        );
    }

    fn indexer_for(dir: &std::path::Path) -> (Indexer, Arc<Mutex<Vec<u64>>>) {
        indexer(dir, slot_with(dir))
    }

    /// #423 (architecture 3.1.2, rules 3, 4 and 6).
    mod health {
        use super::*;
        use serat_core::IndexOp;
        use serat_index::FaultInjector;

        const SECOND: Duration = Duration::from_secs(1);

        /// An indexer over a vault whose open-time catch-up has run.
        fn caught_up(name: &str) -> (std::path::PathBuf, Indexer, FaultInjector) {
            let dir = vault_dir(name);
            let (indexer, _) = observed_indexer(&dir);
            indexer.walk_started();
            indexer.catch_up(&walk(&indexer));
            let faults = with_handle(&indexer, IndexHandle::fault_injector);
            (dir, indexer, faults)
        }

        fn with_handle<T>(indexer: &Indexer, f: impl FnOnce(&IndexHandle) -> T) -> T {
            f(indexer
                .slot
                .lock()
                .expect("slot")
                .as_ref()
                .expect("a handle"))
        }

        fn status(indexer: &Indexer) -> Arc<WriterStatus> {
            indexer.writer_status().expect("a handle")
        }

        fn walks(indexer: &Indexer) -> usize {
            indexer.walks.load(Ordering::SeqCst)
        }

        fn tick(indexer: &Indexer) {
            indexer.tick(Instant::now());
        }

        fn wait_stored(status: &WriterStatus) {
            let deadline = Instant::now() + Duration::from_secs(30);
            while status.holding() {
                assert!(Instant::now() < deadline, "still held");
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        /// With the disk full: a change the writer cannot store, so that it holds it.
        fn hold(dir: &std::path::Path, indexer: &Indexer, faults: &FaultInjector) {
            faults.fail_every_commit_with(13);
            std::fs::write(dir.join("a.md"), "# a, held\n").expect("write");
            indexer.index_paths(&[p("a.md")]);
            assert!(status(indexer).holding(), "not held");
        }

        fn locked() -> IndexError {
            IndexError::Sqlite {
                message: "database is locked".to_owned(),
                code: Some(5),
            }
        }

        fn failing(indexer: &Indexer) -> Option<(Duration, IndexCause)> {
            indexer.health().failing.map(|f| (f.wait, f.cause))
        }

        /// TC-216: nothing new is taken in and no walk starts while a batch is held, and
        /// one comparison finds everything afterwards.
        #[test]
        fn a_held_batch_leaves_one_comparison_owed_and_starts_no_walk() {
            let (dir, indexer, faults) = caught_up("held");
            let old = hash_of(&dir, "b.md");
            hold(&dir, &indexer, &faults);

            std::fs::write(dir.join("b.md"), "# b, while held\n").expect("write");
            let many: Vec<VaultPath> = (0..5000).map(|i| p(&format!("n{i}.md"))).collect();
            indexer.index_paths(&many);
            indexer.index_paths(&[p("b.md")]);
            indexer.rescan();
            for _ in 0..3 {
                tick(&indexer);
            }
            assert!(indexer.rescan_owed());
            assert!(indexer.deferred().paths.is_empty());
            assert_eq!(walks(&indexer), 0);
            assert!(failing(&indexer).is_none(), "a held batch is not `failing`");

            faults.stop_failing();
            wait_stored(&status(&indexer));
            tick(&indexer);
            tick(&indexer);
            assert_eq!(walks(&indexer), 1);
            assert!(!indexer.rescan_owed());
            assert_ne!(hash_of(&dir, "b.md"), old);
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// TC-216: a save the writer refused is found, with nothing else to say of it.
        #[test]
        fn a_refused_submit_owes_a_comparison_once_the_batch_is_stored() {
            let (dir, indexer, faults) = caught_up("refused");
            hold(&dir, &indexer, &faults);
            let writer = with_handle(&indexer, IndexHandle::writer);
            assert!(matches!(
                writer.submit(IndexOp::Remove { path: p("b.md") }),
                Err(IndexError::Holding)
            ));
            // As if nothing else had owed one.
            indexer.deferred().rescan = false;
            tick(&indexer);
            assert!(!indexer.rescan_owed(), "not while held");

            faults.stop_failing();
            wait_stored(&status(&indexer));
            tick(&indexer);
            assert_eq!(walks(&indexer), 1);
            tick(&indexer);
            assert_eq!(walks(&indexer), 1, "once per refusal");
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// TC-240, the serat-app part: a round that is sending when the batch is held
        /// ends, no other starts, and one comparison stores the rest afterwards. What the
        /// writer may hold meanwhile is serat-index's to bound.
        #[test]
        fn a_round_that_meets_a_held_batch_is_not_started_again_until_it_is_stored() {
            let (dir, indexer, faults) = caught_up("sending");
            for i in 0..700 {
                std::fs::write(dir.join(format!("n{i}.md")), "# n\n").expect("write");
            }
            faults.fail_every_commit_with(13);
            indexer.rescan();
            assert!(status(&indexer).holding(), "not held");
            assert!(failing(&indexer).is_none());
            for _ in 0..20 {
                tick(&indexer);
            }
            assert_eq!(walks(&indexer), 1);

            faults.stop_failing();
            wait_stored(&status(&indexer));
            tick(&indexer);
            assert_eq!(walks(&indexer), 2);
            assert!(hash_of(&dir, "n699.md").is_some());
            assert!(!indexer.rescan_owed());
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// TC-217: only a failing rescan lengthens the wait, and only one that succeeds
        /// ends it.
        #[test]
        fn failing_rescans_wait_longer_each_time_up_to_a_minute() {
            let (dir, indexer, _) = caught_up("backoff");
            indexer.stop_clock();
            indexer.walk_fails.store(true, Ordering::SeqCst);
            indexer.rescan();
            assert_eq!(failing(&indexer), Some((SECOND, IndexCause::Other)));
            tick(&indexer);
            assert_eq!(walks(&indexer), 1, "not before it is due");

            let mut wait = SECOND;
            for expected in [2, 4, 8, 16, 32, 60, 60] {
                let before = walks(&indexer);
                indexer.advance(wait);
                tick(&indexer);
                assert_eq!(walks(&indexer), before + 1);
                wait = Duration::from_secs(expected);
                assert_eq!(failing(&indexer), Some((wait, IndexCause::Other)));
            }

            // The watcher's rescan runs at once.
            let before = walks(&indexer);
            indexer.rescan();
            assert_eq!(walks(&indexer), before + 1);

            indexer.walk_fails.store(false, Ordering::SeqCst);
            indexer.advance(Duration::from_secs(60));
            tick(&indexer);
            assert!(failing(&indexer).is_none());
            indexer.walk_fails.store(true, Ordering::SeqCst);
            indexer.rescan();
            assert_eq!(failing(&indexer), Some((SECOND, IndexCause::Other)));
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// TC-217, TC-230: a round over paths sets the mark, and then neither doubles
        /// nor removes it.
        #[test]
        fn a_round_over_paths_neither_lengthens_nor_ends_the_wait() {
            let (dir, indexer, _) = caught_up("paths");
            indexer.stop_clock();
            std::fs::write(dir.join("a.md"), "# a, once\n").expect("write");
            indexer.fail_next_round(locked());
            indexer.index_paths(&[p("a.md")]);
            assert_eq!(failing(&indexer), Some((SECOND, IndexCause::Locked)));

            indexer.fail_next_round(locked());
            indexer.index_paths(&[p("a.md")]);
            assert_eq!(failing(&indexer), Some((SECOND, IndexCause::Locked)));
            std::fs::write(dir.join("b.md"), "# b, once\n").expect("write");
            let old = hash_of(&dir, "b.md");
            indexer.index_paths(&[p("b.md")]);
            assert_ne!(hash_of(&dir, "b.md"), old, "rounds over paths go on");
            assert_eq!(failing(&indexer), Some((SECOND, IndexCause::Locked)));
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// TC-230: a rescan owed for a held batch does not wait for an older mark, and a
        /// stopped writer sets none.
        #[test]
        fn a_held_batch_and_a_stopped_writer_are_not_failing() {
            let (dir, indexer, faults) = caught_up("not-failing");
            indexer.fail_next_round(IndexError::WriterStopped);
            indexer.rescan();
            assert!(failing(&indexer).is_none());
            assert!(indexer.rescan_owed());
            tick(&indexer);
            assert!(!indexer.rescan_owed());

            indexer.walk_fails.store(true, Ordering::SeqCst);
            indexer.rescan();
            indexer.walk_fails.store(false, Ordering::SeqCst);
            indexer.health().failing.as_mut().expect("failing").due =
                Instant::now() + Duration::from_secs(3600);
            hold(&dir, &indexer, &faults);
            assert_eq!(failing(&indexer), Some((SECOND, IndexCause::Other)));
            let before = walks(&indexer);
            faults.stop_failing();
            wait_stored(&status(&indexer));
            tick(&indexer);
            assert_eq!(walks(&indexer), before + 1);
            assert!(failing(&indexer).is_none());
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// TC-230: `Holding` is a held batch, also when it has been stored by the time the
        /// round's end is looked at.
        #[test]
        fn a_round_that_ends_with_holding_is_not_failing() {
            let (dir, indexer, _) = caught_up("holding");
            indexer.fail_next_round(IndexError::Holding);
            indexer.index_paths(&[p("a.md")]);
            assert!(!status(&indexer).holding());
            assert!(failing(&indexer).is_none());
            assert!(indexer.rescan_owed());
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// TC-217: the first failure and the recovery are logged once each.
        #[test]
        fn the_first_failure_and_the_recovery_are_logged_once() {
            let (dir, indexer, _) = caught_up("logged");
            indexer.stop_clock();
            let said = |i: &Indexer| i.said.lock().expect("said").clone();
            indexer.fail_walks(true);
            for _ in 0..3 {
                indexer.rescan();
            }
            indexer.fail_next_round(locked());
            indexer.index_paths(&[p("a.md")]);
            assert_eq!(said(&indexer), [FAILED_LINE]);

            indexer.fail_walks(false);
            indexer.rescan();
            indexer.rescan();
            assert_eq!(said(&indexer), [FAILED_LINE, RECOVERED_LINE]);

            indexer.fail_walks(true);
            indexer.rescan();
            assert_eq!(said(&indexer), [FAILED_LINE, RECOVERED_LINE, FAILED_LINE]);
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// TC-220: two troubles past ten seconds, for each pair of neighbours in the order,
        /// and one that has not stood that long does not count.
        #[test]
        fn the_first_in_the_order_of_what_has_stood_wins() {
            use serat_index::{Trouble, Troubles};
            let since = Instant::now();
            let now = since + BEHIND_AFTER;
            let trouble = |cause| Some(Trouble { since, cause });
            let failing = |cause| Some((since, cause));
            let (locked, full, read_only, other) = (
                IndexCause::Locked,
                IndexCause::DiskFull,
                IndexCause::ReadOnly,
                IndexCause::Other,
            );
            let of = |batch, recoercion, extraction| Troubles {
                batch,
                recoercion,
                extraction,
            };
            let first = |troubles, failing| first_standing(troubles, failing, now);
            assert_eq!(
                first(of(trouble(locked), None, None), failing(full)),
                Some(locked)
            );
            assert_eq!(
                first(of(None, trouble(read_only), None), failing(full)),
                Some(full)
            );
            assert_eq!(
                first(of(None, trouble(read_only), trouble(other)), None),
                Some(read_only)
            );
            assert_eq!(first(of(None, None, trouble(other)), None), Some(other));
            assert_eq!(first(of(None, None, None), None), None);

            let young = Some(Trouble {
                since: since + Duration::from_millis(1),
                cause: locked,
            });
            assert_eq!(
                first(of(young, None, trouble(other)), None),
                Some(other),
                "a batch not yet 10 s old"
            );
        }

        /// Rule 6: a held batch is stored and the comparison after it fails. `behind`
        /// never goes away in between, and goes once a comparison succeeds.
        #[test]
        fn behind_stays_until_a_comparison_has_caught_up() {
            let (dir, indexer, faults) = caught_up("stays");
            indexer.stop_clock();
            let told: Arc<Mutex<Vec<Option<IndexCause>>>> = Arc::default();
            let log = Arc::clone(&told);
            indexer.on_behind(move |cause| log.lock().expect("told").push(cause));
            hold(&dir, &indexer, &faults);
            indexer.advance(Duration::from_secs(3600));
            tick(&indexer);

            faults.stop_failing();
            wait_stored(&status(&indexer));
            // Stored, and the next tick has not run: the comparison is owed.
            assert_eq!(indexer.behind(), Some(IndexCause::DiskFull));
            indexer.fail_walks(true);
            tick(&indexer);
            tick(&indexer);
            assert!(failing(&indexer).is_some());
            assert!(
                told.lock()
                    .expect("told")
                    .iter()
                    .all(|cause| *cause == Some(IndexCause::DiskFull)),
                "{:?}",
                told.lock().expect("told")
            );

            // Ten seconds on, the mark itself has stood: its cause is the one told.
            indexer.advance(BEHIND_AFTER);
            assert_eq!(indexer.behind(), Some(IndexCause::Other));

            indexer.fail_walks(false);
            indexer.advance(Duration::from_secs(3600));
            tick(&indexer);
            assert_eq!(told.lock().expect("told").last(), Some(&None));
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// Rule 6: `behind` stays while damage met afterwards waits for its rebuild.
        #[test]
        fn behind_stays_while_damage_waits_for_its_rebuild() {
            let (dir, indexer, _) = caught_up("damage-waits");
            indexer.stop_clock();
            indexer.on_damage(|_| true);
            indexer.fail_next_round(locked());
            indexer.index_paths(&[p("a.md")]);
            indexer.advance(BEHIND_AFTER);
            assert_eq!(indexer.behind(), Some(IndexCause::Locked));

            indexer.fail_next_round(IndexError::Corrupt {
                message: "injected".to_owned(),
            });
            indexer.index_paths(&[p("a.md")]);
            assert!(failing(&indexer).is_none());
            assert!(!indexer.damage_stands());
            tick(&indexer);
            assert_eq!(indexer.behind(), Some(IndexCause::Locked));
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// Rule 6: each thing still owed keeps a `behind` already said, on its own.
        #[test]
        fn what_is_still_owed_keeps_behind() {
            let (dir, indexer, faults) = caught_up("owed");
            let said = Some(IndexCause::DiskFull);
            let after_saying = || {
                indexer.health().said_behind = said;
                indexer.behind()
            };
            assert_eq!(after_saying(), None);

            indexer.walk_started();
            assert_eq!(after_saying(), said, "the open journal");
            *indexer.journal() = None;
            assert_eq!(after_saying(), None);

            indexer.deferred().paths.insert(p("a.md"));
            assert_eq!(after_saying(), said, "a deferred path");
            indexer.deferred().paths.clear();
            assert_eq!(after_saying(), None);

            hold(&dir, &indexer, &faults);
            let writer = with_handle(&indexer, IndexHandle::writer);
            assert!(writer.submit(IndexOp::Remove { path: p("b.md") }).is_err());
            faults.stop_failing();
            let status = status(&indexer);
            wait_stored(&status);
            // As if the held batch had owed no comparison of its own.
            indexer.deferred().rescan = false;
            assert_eq!(after_saying(), said, "a refused save not yet counted");
            let counted = status.refused_saves();
            indexer.health().refused = Some((status, counted));
            assert_eq!(after_saying(), None);
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// Damage met while `failing` stands, the index kept, the first time and again:
        /// no walk follows from the old mark.
        #[test]
        fn damage_met_while_failing_leaves_no_walk_owed() {
            let (dir, indexer, _) = caught_up("damage-failing");
            indexer.stop_clock();
            for round in ["first", "second"] {
                indexer.fail_walks(true);
                indexer.rescan();
                assert!(failing(&indexer).is_some(), "{round}");
                indexer.fail_walks(false);
                indexer.advance(Duration::from_secs(3600));
                indexer.fail_next_round(IndexError::Corrupt {
                    message: "injected".to_owned(),
                });
                tick(&indexer);
                let after = walks(&indexer);
                for _ in 0..5 {
                    indexer.advance(Duration::from_secs(3600));
                    tick(&indexer);
                }
                assert_eq!(walks(&indexer), after, "{round}");
            }
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// A rebuild that read everything leaves nothing to make up for.
        #[test]
        fn a_rebuilt_index_is_neither_failing_nor_stuck() {
            let (dir, indexer, _) = caught_up("rebuilt");
            indexer.fail_walks(true);
            indexer.rescan();
            indexer.damage_kept();
            indexer.index_rebuilt();
            assert!(failing(&indexer).is_none());
            assert!(!indexer.damage_stands());
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// A rebuild that could not be started is as good as one that kept the index.
        #[test]
        fn damage_whose_rebuild_cannot_start_stands() {
            let (dir, indexer, _) = caught_up("cannot-start");
            indexer.on_damage(|_| false);
            indexer.fail_next_round(IndexError::Corrupt {
                message: "injected".to_owned(),
            });
            indexer.rescan();
            assert!(indexer.damage_stands());
            assert_eq!(indexer.behind(), Some(IndexCause::Other));
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// TC-227: the opening's catch-up does not run over a held batch, and the window
        /// stays where it was.
        #[test]
        fn the_opening_catch_up_waits_for_a_held_batch_and_leaves_the_window() {
            let (dir, indexer, faults) = caught_up("catch-up-held");
            let window = |i: &Indexer| with_handle(i, |h| h.caught_up_from_ms().expect("window"));
            let before = window(&indexer);
            hold(&dir, &indexer, &faults);
            indexer.window_opened(i64::MAX / 2);
            indexer.walk_started();
            std::fs::write(dir.join("c.md"), "# c\n").expect("write");
            indexer.catch_up(&walk(&indexer));
            tick(&indexer);
            assert_eq!(walks(&indexer), 0);
            assert!(indexer.journal().is_none());

            faults.stop_failing();
            wait_stored(&status(&indexer));
            tick(&indexer);
            assert_eq!(walks(&indexer), 1);
            assert!(hash_of(&dir, "c.md").is_some());
            assert_eq!(window(&indexer), before);
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// TC-220: ten seconds before anything is said, then the first of what stands.
        #[test]
        fn behind_is_said_after_ten_seconds_and_in_order() {
            let (dir, indexer, faults) = caught_up("behind");
            indexer.stop_clock();
            assert_eq!(indexer.behind(), None);
            indexer.fail_next_round(locked());
            indexer.index_paths(&[p("a.md")]);
            indexer.advance(Duration::from_secs(9));
            assert_eq!(indexer.behind(), None);
            indexer.advance(SECOND);
            assert_eq!(indexer.behind(), Some(IndexCause::Locked));

            // A held batch is first in the order, once it has stood as long.
            hold(&dir, &indexer, &faults);
            // The writer stamps with its own clock, a moment after this one stopped.
            indexer.advance(Duration::from_secs(3600));
            assert_eq!(indexer.behind(), Some(IndexCause::DiskFull));
            faults.stop_failing();
            wait_stored(&status(&indexer));
            tick(&indexer);
            assert_eq!(indexer.behind(), None);
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// The writer comes to hold a batch as the next file is about to be read, after
        /// `first`: what follows the read meets the hold.
        fn hold_at_next_read(
            indexer: &Indexer,
            faults: &FaultInjector,
            first: impl FnOnce() + Send + 'static,
        ) {
            let (writer, faults) = (with_handle(indexer, IndexHandle::writer), faults.clone());
            *indexer.before_load.lock().expect("hook") = Some(Box::new(move |_: &Vault| {
                first();
                faults.fail_every_commit_with(13);
                let path = p("nothing.md");
                writer.submit(IndexOp::Remove { path }).expect("taken");
                assert!(writer.flush().is_err());
                assert!(writer.holding());
            }));
        }

        /// The cause ends; the batch is stored and what is owed is done.
        fn released(indexer: &Indexer, faults: &FaultInjector) {
            assert!(status(indexer).holding());
            for _ in 0..3 {
                tick(indexer);
            }
            faults.stop_failing();
            wait_stored(&status(indexer));
            tick(indexer);
            tick(indexer);
        }

        /// A refused read whose second try is due (#404).
        fn refused_read_due(indexer: &Indexer, path: &str) {
            let then = Instant::now().checked_sub(LEASE_RETRY).expect("clock");
            indexer
                .refused_reads
                .lock()
                .expect("reads")
                .insert(p(path), then);
        }

        #[test]
        fn a_refused_reads_retry_waits_while_a_batch_is_held() {
            let (dir, indexer, faults) = caught_up("retry-waits");
            let old = hash_of(&dir, "b.md");
            hold(&dir, &indexer, &faults);
            indexer.deferred().rescan = false;
            std::fs::write(dir.join("b.md"), "# b, changed\n").expect("write");
            refused_read_due(&indexer, "b.md");
            tick(&indexer);
            assert_eq!(indexer.refused_reads.lock().expect("reads").len(), 1);
            assert!(indexer.deferred().paths.is_empty());
            released(&indexer, &faults);
            assert_ne!(hash_of(&dir, "b.md"), old);
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn a_refused_reads_retry_that_meets_a_held_batch_owes_a_comparison() {
            let (dir, indexer, faults) = caught_up("retry-meets");
            let old = hash_of(&dir, "b.md");
            std::fs::write(dir.join("b.md"), "# b, changed\n").expect("write");
            refused_read_due(&indexer, "b.md");
            hold_at_next_read(&indexer, &faults, || {});
            tick(&indexer);
            assert!(indexer.refused_reads.lock().expect("reads").is_empty());
            assert!(indexer.rescan_owed());
            released(&indexer, &faults);
            assert_ne!(hash_of(&dir, "b.md"), old);
            assert_eq!(walks(&indexer), 1);
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn a_later_try_waits_while_a_batch_is_held() {
            let (dir, indexer, faults) = caught_up("later-waits");
            std::fs::write(dir.join("new.md"), "# new\n").expect("write");
            indexer.refused_notes_from(|| vec!["new.md".to_owned()]);
            indexer.later.arm();
            hold(&dir, &indexer, &faults);
            indexer.deferred().rescan = false;
            let due = Instant::now() + LATER_TRY * 2;
            indexer.tick(due);
            assert!(indexer.later_try_owed());
            assert!(indexer.deferred().paths.is_empty());
            faults.stop_failing();
            wait_stored(&status(&indexer));
            indexer.tick(due);
            assert!(hash_of(&dir, "new.md").is_some());
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn a_later_try_that_meets_a_held_batch_owes_a_comparison() {
            let (dir, indexer, faults) = caught_up("later-meets");
            let names = || (0..LATER_BATCH + 5).map(|i| format!("m{i}.md"));
            for name in names() {
                std::fs::write(dir.join(name), "# m\n").expect("write");
            }
            indexer.refused_notes_from(move || names().collect());
            indexer.later.arm();
            hold_at_next_read(&indexer, &faults, || {});
            let due = Instant::now() + LATER_TRY * 2;
            indexer.tick(due);
            assert!(indexer.rescan_owed());
            for _ in 0..3 {
                indexer.tick(due);
            }
            // The rest stays listed while the batch is held.
            assert_eq!(indexer.later.lock().pending.len(), 5);
            released(&indexer, &faults);
            for name in names() {
                assert!(hash_of(&dir, &name).is_some(), "{name}");
            }
            assert_eq!(walks(&indexer), 1);
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn a_watchers_removal_that_meets_a_held_batch_is_not_lost() {
            let (dir, indexer, faults) = caught_up("removal-meets");
            assert!(hash_of(&dir, "b.md").is_some());
            std::fs::remove_file(dir.join("b.md")).expect("remove");
            hold_at_next_read(&indexer, &faults, || {});
            indexer.index_paths(&[p("b.md")]);
            assert!(indexer.rescan_owed());
            released(&indexer, &faults);
            assert_eq!(hash_of(&dir, "b.md"), None);
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// The files go between a comparison's walk and its reads.
        #[test]
        fn a_comparisons_removal_that_meets_a_held_batch_is_not_lost() {
            let (dir, indexer, faults) = caught_up("comparison-removal");
            std::fs::write(dir.join("a.md"), "# a, changed\n").expect("write");
            std::fs::write(dir.join("b.md"), "# b, changed\n").expect("write");
            let gone = dir.clone();
            hold_at_next_read(&indexer, &faults, move || {
                for name in ["a.md", "b.md"] {
                    std::fs::remove_file(gone.join(name)).expect("remove");
                }
            });
            indexer.rescan();
            assert!(indexer.rescan_owed());
            released(&indexer, &faults);
            assert_eq!(hash_of(&dir, "a.md"), None);
            assert_eq!(hash_of(&dir, "b.md"), None);
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// Skipped where rights do not stop a read.
        #[test]
        fn an_unreadable_notes_row_that_meets_a_held_batch_is_not_lost() {
            let (dir, indexer, faults) = caught_up("unreadable-meets");
            std::fs::write(dir.join("zz.md"), "# zz\n").expect("write");
            let Some(_refused) = Refused::hold(&dir.join("zz.md")) else {
                return;
            };
            hold_at_next_read(&indexer, &faults, || {});
            indexer.rescan();
            assert!(indexer.rescan_owed());
            assert_eq!(hash_of(&dir, "zz.md"), None);
            released(&indexer, &faults);
            // By name only.
            assert_eq!(hash_of(&dir, "zz.md"), Some(String::new()));
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
