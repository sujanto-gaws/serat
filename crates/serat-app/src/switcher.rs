//! `switcher_query`: the quick switcher, wired (architecture 9.2; FR-NAV-01, FR-EDT-03,
//! NFR-PRF-06, US-04).
//!
//! No matching logic here: the corpus, the matcher, the ranking and the frecency record
//! are `serat_index::switcher` and `serat_index::history`. This module owns what
//! 9.2 assigns to `serat-app`:
//!
//! * **Which corpus answers.** The index's (`Corpus::from_index`) once it is `Ready` and
//!   a snapshot has been built; otherwise the tree's paths ([`TreePaths`], fed by the
//!   tree stream), so the switcher works from the first listing and gains titles,
//!   aliases and headings when the index arrives (goal 5). A query never waits for a
//!   build, and a failed build keeps the last snapshot.
//! * **Freshness.** A snapshot is built when the index publishes `Ready`, and again
//!   [`REFRESH_DELAY`] after the last `index://changed`-worthy change, on the worker
//!   thread below, never on a query's.
//! * **Failed and late snapshots** (task #402, architecture §3.1.2). A failed one is
//!   tried again after [`RETRY_FIRST`], then after twice as long each time, at most
//!   [`RETRY_MAX`], while the index is `Ready`; a success or a new `Ready` starts again.
//!   One that began before the index left `Ready` is thrown away.
//! * **Stale queries.** Queries are serialised. One that is still waiting for the line
//!   when a later arrival with a higher `seq` comes in is discarded (empty answer
//!   carrying its own `seq`, which the front end drops anyway). Neither arrival order
//!   alone (the commands run on a thread pool, so the newest keystroke can arrive
//!   first) nor `seq` alone (it restarts on a webview reload) would be safe. The
//!   answer says `discarded: true`, so the front end ignores it instead of painting
//!   "no matches". One edge remains across a reload: a straggler from before it, still
//!   in flight with a higher `seq`, supersedes a new low-`seq` query, which is then
//!   answered `discarded` and repainted by the user's next keystroke.
//! * **The frecency record** (`.serat/history.json`): read once per open, on the worker
//!   thread before anything else it does, so that an open never waits for the vault's
//!   folder here (task #468). Until then the switcher answers without it, and what is
//!   opened meanwhile is counted again on top of it, once. Updated in
//!   memory at once when a note is reported opened, and written [`HISTORY_DELAY`] after
//!   the last open (and when the vault closes) through `Vault::update_history`. Losing
//!   it is safe (C-02): ranking falls back to the lexical rules.
//!
//! # Locks
//!
//! Leaf locks, none held across another: the history, the tree-corpus cache, the query
//! gate (held while a query runs, and nothing else is taken inside it but the history).
//! The exception is the marks lock, under which a snapshot is delivered or refused: the
//! work state and the corpus slot are taken inside it, and it is never taken inside
//! them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use serat_core::{IndexError, TreeEntry, TreeKind, TreeOp};
use serat_index::history::History;
use serat_index::read::PathResolver;
use serat_index::switcher::{Corpus, CorpusSource, Hit, Matched};
use serat_vault::{TreeOut, Vault};

use crate::ipc::{
    HeadingRef, Span, SwitcherCorpus, SwitcherItem, SwitcherMatch, SwitcherQueryArgs,
    SwitcherResults,
};

/// How long after the last change the index snapshot is rebuilt (architecture 9.2).
pub const REFRESH_DELAY: Duration = Duration::from_millis(500);
/// How long after the last open the frecency record is written (architecture 9.2).
pub const HISTORY_DELAY: Duration = Duration::from_secs(2);
/// How long after a failed snapshot it is first tried again.
pub const RETRY_FIRST: Duration = Duration::from_secs(1);
/// The longest wait between two tries.
pub const RETRY_MAX: Duration = Duration::from_secs(60);

/// What reads the frecency record's bytes: [`Vault::read_history`], but for the tests.
pub(crate) type Loader = Box<dyn Fn(&Vault) -> Option<Vec<u8>> + Send + Sync>;

/// The record is a ranking signal: unreadable or absent reads as empty.
pub(crate) fn read_record(vault: &Vault) -> Option<Vec<u8>> {
    vault.read_history().ok().flatten()
}

/// The frecency record in memory.
struct Record {
    history: History,
    /// The opens counted before the file's record arrived; `None` once it has.
    early: Option<Vec<(String, i64)>>,
}

impl Record {
    fn record_open(&mut self, path: &str, at: i64) {
        self.history.record_open(path, at);
        if let Some(early) = &mut self.early {
            early.push((path.to_owned(), at));
        }
    }

    fn loaded(&mut self, bytes: Option<&[u8]>) {
        self.history = History::from_bytes(bytes);
        for (path, at) in self.early.take().into_iter().flatten() {
            self.history.record_open(&path, at);
        }
    }
}

/// What reads a snapshot from the index: [`Corpus::from_index`], but for the tests.
type Source = Box<dyn Fn(&Path) -> Result<Corpus, IndexError> + Send + Sync>;

/// The note paths the tree stream has delivered, for the corpus used before the index
/// is `Ready`. Fed from the stream itself (listings, upserts, removes), so it is the
/// paths the vault thread has already enumerated and costs no second walk.
#[derive(Debug, Default)]
pub struct TreePaths {
    dirs: Mutex<BTreeMap<String, BTreeSet<String>>>,
    generation: AtomicU64,
    /// The `resolve_links` tree fallback's resolver and the generation it was built at
    /// (task #185). Same lifetime as the switcher's tree corpus, so it shares
    /// `generation` rather than keeping a second counter.
    resolver: Mutex<Option<(u64, Arc<PathResolver>)>>,
    resolver_builds: AtomicU64,
}

impl TreePaths {
    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, BTreeSet<String>>> {
        self.dirs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Fold one stream message in. Called under the tree session's lock; takes only its
    /// own.
    pub fn apply(&self, out: &TreeOut) {
        let TreeOut::Op(op) = out else {
            return;
        };
        let mut dirs = self.lock();
        match op {
            TreeOp::Listing { dir, entries } => {
                let names: BTreeSet<String> = entries
                    .iter()
                    .filter(|e| e.kind == TreeKind::Note)
                    .map(|e| e.name.clone())
                    .collect();
                if names.is_empty() {
                    dirs.remove(dir);
                } else {
                    dirs.insert(dir.clone(), names);
                }
            }
            TreeOp::Upsert { dir, entry, .. } => Self::upsert(&mut dirs, dir, entry),
            TreeOp::Remove { dir, name } => {
                if let Some(names) = dirs.get_mut(dir) {
                    names.remove(name);
                }
                // A removed directory takes everything beneath it.
                let below = if dir.is_empty() {
                    name.clone()
                } else {
                    format!("{dir}/{name}")
                };
                let prefix = format!("{below}/");
                dirs.retain(|d, _| *d != below && !d.starts_with(&prefix));
            }
        }
        drop(dirs);
        // Load-bearing order: the bump comes after the `dirs` change and after its lock
        // is released. `resolver()` and `tree_snapshot()` read the generation, then the
        // paths; a bump before the change would let a pre-change path set be cached under
        // the new generation and served as fresh.
        self.generation.fetch_add(1, Ordering::SeqCst);
    }

    fn upsert(dirs: &mut BTreeMap<String, BTreeSet<String>>, dir: &str, entry: &TreeEntry) {
        if entry.kind == TreeKind::Note {
            dirs.entry(dir.to_owned())
                .or_default()
                .insert(entry.name.clone());
        }
    }

    /// Changes so far; a cached corpus is stale when this moved.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// The link resolver over every note path delivered so far, folded once per tree
    /// generation (task #185). The cache lock is held only to compare and to store,
    /// never across the fold: a caller that finds the cache stale reads the paths and
    /// folds on its own thread, so the keystroke path is never queued behind a build.
    /// Two racing callers may both fold; the newer generation wins the store and both
    /// answers are correct for the paths each saw.
    #[must_use]
    pub fn resolver(&self) -> Arc<PathResolver> {
        let generation = self.generation();
        if let Some((have, resolver)) = self
            .resolver
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            && *have == generation
        {
            return Arc::clone(resolver);
        }
        // Generation read before the paths: a change in between only makes the entry
        // look older than it is, so the next call rebuilds; it can never look newer.
        let paths = self.note_paths();
        let built = Arc::new(PathResolver::new(paths.iter().map(String::as_str)));
        self.resolver_builds.fetch_add(1, Ordering::SeqCst);
        let mut cache = self.resolver.lock().unwrap_or_else(PoisonError::into_inner);
        if cache.as_ref().is_none_or(|(have, _)| *have < generation) {
            *cache = Some((generation, Arc::clone(&built)));
        }
        built
    }

    /// Times [`Self::resolver`] folded the paths. Tests.
    #[must_use]
    pub fn resolver_builds(&self) -> u64 {
        self.resolver_builds.load(Ordering::SeqCst)
    }

    /// Every note path delivered so far.
    #[must_use]
    pub fn note_paths(&self) -> Vec<String> {
        let dirs = self.lock();
        dirs.iter()
            .flat_map(|(dir, names)| {
                names.iter().map(move |name| {
                    if dir.is_empty() {
                        name.clone()
                    } else {
                        format!("{dir}/{name}")
                    }
                })
            })
            .collect()
    }
}

/// What the last snapshot leaves out and who wants it, and what decides whether
/// the next snapshot is still wanted.
#[derive(Default)]
struct Marks {
    latest: Option<LeftOut>,
    observer: Option<SnapshotObserver>,
    /// Whether the index has published `Ready` and not since left it. Set by
    /// [`Switcher::index_state_changed`] (the state the publisher announced), not read
    /// back from the status, which an observer may be called ahead of.
    ready: bool,
    /// How often the state has left `Ready`.
    left: u64,
}

type SnapshotObserver = Box<dyn Fn(&LeftOut) + Send + Sync>;

/// What an index snapshot says it leaves out.
#[derive(Debug, Default, Clone)]
pub struct LeftOut {
    /// The online-only files.
    pub not_local: Vec<String>,
    /// How many notes Serat could not read (#402).
    pub unread_notes: u32,
    /// Those the disk refused, in path order: to be tried again (#404).
    pub not_readable: Vec<String>,
}

impl std::fmt::Debug for Marks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Marks")
    }
}

#[derive(Default)]
struct Work {
    rebuild_at: Option<Instant>,
    /// When a failed snapshot is tried again. Apart from `rebuild_at`, so that a run of
    /// changes, which keeps putting that off, does not put off the retry.
    retry_at: Option<Instant>,
    /// The wait after the next failure; [`RETRY_FIRST`] when `None`.
    retry_after: Option<Duration>,
    history_at: Option<Instant>,
    opens: Vec<(String, i64)>,
    stop: bool,
}

impl Work {
    /// Take what is due at `now`: whether to build a snapshot, and the opens to write.
    fn take_due(&mut self, now: Instant) -> Option<(bool, Vec<(String, i64)>)> {
        let due = |at: Option<Instant>| at.is_some_and(|at| at <= now);
        let rebuild = due(self.rebuild_at) || due(self.retry_at);
        let history = due(self.history_at);
        if !rebuild && !history {
            return None;
        }
        // Any snapshot is the retry. A change still settling keeps its own.
        if rebuild {
            self.retry_at = None;
        }
        if due(self.rebuild_at) {
            self.rebuild_at = None;
        }
        let opens = if history {
            self.history_at = None;
            std::mem::take(&mut self.opens)
        } else {
            Vec::new()
        };
        Some((rebuild, opens))
    }

    fn next_due(&self) -> Option<Instant> {
        [self.rebuild_at, self.retry_at, self.history_at]
            .into_iter()
            .flatten()
            .min()
    }

    fn forget_retry(&mut self) {
        self.retry_at = None;
        self.retry_after = None;
    }

    fn retry(&mut self, now: Instant) {
        let wait = self.retry_after.unwrap_or(RETRY_FIRST);
        self.retry_at = Some(now + wait);
        self.retry_after = Some((wait * 2).min(RETRY_MAX));
    }
}

struct Shared {
    vault: Arc<Vault>,
    db: PathBuf,
    source: Source,
    tree: Arc<TreePaths>,
    work: Mutex<Work>,
    wake: Condvar,
    index_corpus: RwLock<Option<Arc<Corpus>>>,
    tree_corpus: Mutex<Option<(u64, Arc<Corpus>)>>,
    history: Mutex<Record>,
    load: Loader,
    gate: Mutex<()>,
    /// Identity for in-flight queries.
    arrivals: AtomicU64,
    /// Queries that have arrived and not yet answered. A query is superseded only when a
    /// *later arrival* carries a *higher* `seq`: queries reach `query()` in scheduler
    /// order, so arrival order alone would discard the newest keystroke if it got
    /// the earlier ticket, and `seq` alone breaks after a reload (it restarts at 1). A
    /// lower `seq` arriving after a higher one supersedes nothing and is not superseded.
    inflight: Mutex<Vec<Inflight>>,
    builds: AtomicU64,
    marks: Mutex<Marks>,
}

struct Inflight {
    ticket: u64,
    seq: u32,
    superseded: bool,
}

/// Removes a query's in-flight entry on every way out of `query`.
struct Leave<'a> {
    shared: &'a Shared,
    ticket: u64,
}

impl Drop for Leave<'_> {
    fn drop(&mut self) {
        self.shared
            .inflight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|q| q.ticket != self.ticket);
    }
}

/// The switcher for one open vault.
pub struct Switcher {
    shared: Arc<Shared>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// The longest [`Switcher::shut_down`] waits for the worker.
    close_deadline: Duration,
}

impl std::fmt::Debug for Switcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Switcher").finish_non_exhaustive()
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl Switcher {
    /// A switcher over the index at `db`, with the tree's paths from `tree` for the
    /// time before the index is `Ready`. Touches no file: the worker thread loads the
    /// frecency record.
    ///
    /// # Errors
    ///
    /// Only if the operating system refuses a thread.
    pub fn new(vault: Arc<Vault>, db: PathBuf, tree: Arc<TreePaths>) -> std::io::Result<Arc<Self>> {
        Self::with_parts(
            vault,
            db,
            tree,
            Box::new(Corpus::from_index),
            (Box::new(read_record), crate::state::CLOSE_DEADLINE),
        )
    }

    #[cfg(test)]
    fn with_source(
        vault: Arc<Vault>,
        db: PathBuf,
        tree: Arc<TreePaths>,
        source: Source,
    ) -> std::io::Result<Arc<Self>> {
        let record = (
            Box::new(read_record) as Loader,
            crate::state::CLOSE_DEADLINE,
        );
        Self::with_parts(vault, db, tree, source, record)
    }

    /// [`Switcher::new`] with the snapshot, the record's load and the close's limit
    /// supplied.
    pub(crate) fn with_parts(
        vault: Arc<Vault>,
        db: PathBuf,
        tree: Arc<TreePaths>,
        source: Source,
        (load, close_deadline): (Loader, Duration),
    ) -> std::io::Result<Arc<Self>> {
        let shared = Arc::new(Shared {
            vault,
            db,
            source,
            tree,
            work: Mutex::new(Work::default()),
            wake: Condvar::new(),
            index_corpus: RwLock::new(None),
            tree_corpus: Mutex::new(None),
            history: Mutex::new(Record {
                history: History::from_bytes(None),
                early: Some(Vec::new()),
            }),
            load,
            gate: Mutex::new(()),
            arrivals: AtomicU64::new(0),
            inflight: Mutex::new(Vec::new()),
            builds: AtomicU64::new(0),
            marks: Mutex::new(Marks::default()),
        });
        let thread = Arc::clone(&shared);
        let worker = std::thread::Builder::new()
            .name("serat-switcher".to_owned())
            .spawn(move || thread.run())?;
        Ok(Arc::new(Self {
            shared,
            worker: Mutex::new(Some(worker)),
            close_deadline,
        }))
    }

    /// The index published a state. `Ready` schedules a snapshot at once; anything else
    /// drops the index snapshot, so the tree's answers until `Ready` returns (a rebuild
    /// replaces what the old snapshot described).
    pub fn index_state_changed(&self, ready: bool) {
        // Held to the end: a snapshot that is being delivered finishes first, and one
        // that ends later sees that the number has moved.
        let mut marks = self.shared.marks();
        let was_ready = std::mem::replace(&mut marks.ready, ready);
        if ready {
            self.shared.schedule_rebuild(Duration::ZERO);
        } else {
            if was_ready {
                marks.left += 1;
            }
            self.shared.work().forget_retry();
            *self
                .shared
                .index_corpus
                .write()
                .unwrap_or_else(PoisonError::into_inner) = None;
        }
    }

    /// The index changed: rebuild [`REFRESH_DELAY`] after the last change.
    pub fn index_changed(&self) {
        self.shared.schedule_rebuild(REFRESH_DELAY);
    }

    /// A note was opened in an editor pane (never an embed, preview or search snippet):
    /// counted in memory now, written [`HISTORY_DELAY`] after the last open.
    pub fn note_opened(&self, path: &str) {
        let now = now_ms();
        self.shared
            .history
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .record_open(path, now);
        let mut work = self.shared.work();
        work.opens.push((path.to_owned(), now));
        work.history_at = Some(Instant::now() + HISTORY_DELAY);
        drop(work);
        self.shared.wake.notify_all();
    }

    /// Which corpus a query would be answered from now.
    #[must_use]
    pub fn corpus_source(&self) -> CorpusSource {
        match self.shared.index_snapshot() {
            Some(_) => CorpusSource::Index,
            None => CorpusSource::Tree,
        }
    }

    /// The tree fallback's link resolver, cached per tree generation.
    #[must_use]
    pub fn tree_resolver(&self) -> Arc<PathResolver> {
        self.shared.tree.resolver()
    }

    /// Call `f` with what every index snapshot leaves out, and at once with the latest if
    /// there is one. One observer.
    pub fn on_snapshot(&self, f: impl Fn(&LeftOut) + Send + Sync + 'static) {
        let mut marks = self.shared.marks();
        if let Some(latest) = marks.latest.as_ref() {
            f(latest);
        }
        marks.observer = Some(Box::new(f));
    }

    /// The notes the last snapshot has as `not_readable` (#404).
    #[must_use]
    pub fn not_readable(&self) -> Vec<String> {
        let marks = self.shared.marks();
        marks
            .latest
            .as_ref()
            .map(|latest| latest.not_readable.clone())
            .unwrap_or_default()
    }

    /// Whether the last snapshot has `path` as `not_readable`.
    #[must_use]
    pub fn is_not_readable(&self, path: &str) -> bool {
        self.shared.marks().latest.as_ref().is_some_and(|latest| {
            latest
                .not_readable
                .binary_search_by(|p| p.as_str().cmp(path))
                .is_ok()
        })
    }

    /// Snapshots built from the index so far. Tests.
    #[must_use]
    pub fn builds(&self) -> u64 {
        self.shared.builds.load(Ordering::SeqCst)
    }

    /// Answer one keystroke. Never fails and never waits for a build.
    #[must_use]
    pub fn query(&self, args: &SwitcherQueryArgs) -> SwitcherResults {
        let shared = &self.shared;
        let ticket = shared.arrivals.fetch_add(1, Ordering::SeqCst);
        {
            let mut inflight = shared
                .inflight
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            for earlier in inflight.iter_mut().filter(|q| q.seq < args.seq) {
                earlier.superseded = true;
            }
            inflight.push(Inflight {
                ticket,
                seq: args.seq,
                superseded: false,
            });
        }
        let _leave = Leave { shared, ticket };
        // Serialised: a query superseded while it waited for the line is discarded
        // instead of computed.
        let _turn = shared.gate.lock().unwrap_or_else(PoisonError::into_inner);
        let (corpus, source) = match shared.index_snapshot() {
            Some(corpus) => (corpus, SwitcherCorpus::Index),
            None => (shared.tree_snapshot(), SwitcherCorpus::Tree),
        };
        let superseded = shared
            .inflight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|q| q.ticket == ticket && q.superseded);
        if superseded {
            return SwitcherResults {
                seq: args.seq,
                corpus: source,
                items: Vec::new(),
                discarded: true,
            };
        }
        let history = shared
            .history
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let hits = corpus.query(
            &args.query,
            usize::from(args.limit),
            &history.history,
            now_ms(),
        );
        drop(history);
        SwitcherResults {
            seq: args.seq,
            corpus: source,
            items: hits.into_iter().map(item).collect(),
            discarded: false,
        }
    }

    /// Stop the worker, writing any frecency not yet written. Idempotent.
    ///
    /// Waits for it for at most the close's limit (`CLOSE_DEADLINE`) and then lets it go,
    /// as the vault thread's stop does: it may be waiting for a folder that does not
    /// answer (task #468). What it has not written by then it writes if the folder does.
    pub fn shut_down(&self) {
        self.shared.work().stop = true;
        self.shared.wake.notify_all();
        if let Some(worker) = self
            .worker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let limit = Instant::now() + self.close_deadline;
            while !worker.is_finished() {
                if Instant::now() >= limit {
                    eprintln!("serat: the switcher thread did not stop; detached");
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let _ = worker.join();
        }
    }
}

impl Drop for Switcher {
    fn drop(&mut self) {
        self.shut_down();
    }
}

impl Shared {
    fn work(&self) -> std::sync::MutexGuard<'_, Work> {
        self.work.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn marks(&self) -> std::sync::MutexGuard<'_, Marks> {
        self.marks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn schedule_rebuild(&self, delay: Duration) {
        self.work().rebuild_at = Some(Instant::now() + delay);
        self.wake.notify_all();
    }

    fn index_snapshot(&self) -> Option<Arc<Corpus>> {
        self.index_corpus
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The tree's snapshot, rebuilt on the querying thread only when the tree moved:
    /// paths and file names, no I/O.
    fn tree_snapshot(&self) -> Arc<Corpus> {
        let generation = self.tree.generation();
        let mut cache = self
            .tree_corpus
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((have, corpus)) = cache.as_ref()
            && *have == generation
        {
            return Arc::clone(corpus);
        }
        let corpus = Arc::new(Corpus::from_paths(self.tree.note_paths()));
        *cache = Some((generation, Arc::clone(&corpus)));
        corpus
    }

    fn rebuild(&self) {
        let left = {
            let marks = self.marks();
            if !marks.ready {
                return;
            }
            marks.left
        };
        let built = (self.source)(&self.db);
        if built.is_ok() {
            self.builds.fetch_add(1, Ordering::SeqCst);
        }
        let mut marks = self.marks();
        // The state left `Ready` while this ran: what it read, or failed to, is of an
        // index that is gone. The next `Ready` asks again.
        if marks.left != left {
            return;
        }
        // A failed build keeps the last snapshot (goal 5) and is tried again.
        let Ok(corpus) = built else {
            self.work().retry(Instant::now());
            return;
        };
        self.work().forget_retry();
        let left_out = LeftOut {
            not_local: corpus.not_local().to_vec(),
            unread_notes: corpus.unread_notes(),
            not_readable: corpus.not_readable().to_vec(),
        };
        if let Some(observer) = marks.observer.as_ref() {
            observer(&left_out);
        }
        marks.latest = Some(left_out);
        *self
            .index_corpus
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(corpus));
    }

    fn write_history(&self, opens: &[(String, i64)]) {
        if opens.is_empty() {
            return;
        }
        // Pure over the bytes it is given, as `update_history` requires (it may run twice).
        let _ = self.vault.update_history(|old| {
            let mut bytes = old.map(<[u8]>::to_vec);
            for (path, at) in opens {
                bytes = Some(History::bytes_after_open(bytes.as_deref(), path, *at));
            }
            bytes
        });
    }

    fn run(&self) {
        let bytes = (self.load)(&self.vault);
        self.history
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .loaded(bytes.as_deref());
        loop {
            let (rebuild, opens) = {
                let mut work = self.work();
                loop {
                    if work.stop {
                        let opens = std::mem::take(&mut work.opens);
                        drop(work);
                        self.write_history(&opens);
                        return;
                    }
                    let now = Instant::now();
                    if let Some(due) = work.take_due(now) {
                        break due;
                    }
                    work = match work.next_due() {
                        Some(at) => {
                            self.wake
                                .wait_timeout(work, at.saturating_duration_since(now))
                                .unwrap_or_else(PoisonError::into_inner)
                                .0
                        }
                        None => self.wake.wait(work).unwrap_or_else(PoisonError::into_inner),
                    };
                }
            };
            if rebuild {
                self.rebuild();
            }
            self.write_history(&opens);
        }
    }
}

fn item(hit: Hit) -> SwitcherItem {
    SwitcherItem {
        path: hit.path,
        title: hit.title,
        matched: match hit.matched {
            Matched::Title => SwitcherMatch::Title,
            Matched::Alias => SwitcherMatch::Alias,
            Matched::Path => SwitcherMatch::Path,
            Matched::Heading => SwitcherMatch::Heading,
        },
        candidate: hit.candidate,
        highlight: hit
            .highlight
            .into_iter()
            .map(|(start, end)| Span { start, end })
            .collect(),
        heading: hit
            .heading
            .map(|(text, byte_start)| HeadingRef { text, byte_start }),
        link_text: hit.link_text,
        local: hit.local,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serat_core::TreeOp;

    fn entry(name: &str, kind: TreeKind) -> TreeEntry {
        TreeEntry {
            name: name.to_owned(),
            kind,
            sidecar: false,
            local: None,
        }
    }

    /// A switcher whose record's load waits until the returned sender is used.
    fn held_record(root: &Path) -> (Arc<Switcher>, std::sync::mpsc::Sender<()>) {
        let (release, held) = std::sync::mpsc::channel::<()>();
        let held = Mutex::new(held);
        let load = move |vault: &Vault| {
            let _ = held.lock().expect("held").recv();
            read_record(vault)
        };
        let switcher = Switcher::with_parts(
            Arc::new(Vault::open(root).expect("open")),
            root.join(".serat/index.db"),
            Arc::new(TreePaths::default()),
            Box::new(Corpus::from_index),
            (Box::new(load), Duration::from_millis(20)),
        )
        .expect("switcher");
        (switcher, release)
    }

    fn opens_of(record: &[u8], path: &str) -> usize {
        let record: serde_json::Value = serde_json::from_slice(record).expect("json");
        record["opens"][path].as_array().map_or(0, Vec::len)
    }

    // Task #468 (architecture §3.4, point 4; test 9).
    #[test]
    fn a_pick_made_before_the_record_arrives_is_counted_once_on_top_of_it() {
        let dir = crate::test_temp_dir().join(format!("serat-app-record-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".serat")).expect("fixture");
        let file = dir.join(".serat/history.json");
        std::fs::write(&file, br#"{"version":1,"opens":{"a.md":[1]}}"#).expect("fixture");
        let (switcher, release) = held_record(&dir);
        switcher.note_opened("a.md");
        let count = |switcher: &Switcher| {
            let record = switcher.shared.history.lock().expect("record");
            opens_of(&record.history.to_bytes(), "a.md")
        };
        assert_eq!(count(&switcher), 1, "without the file's record");
        release.send(()).expect("release");
        while switcher
            .shared
            .history
            .lock()
            .expect("record")
            .early
            .is_some()
        {
            std::thread::yield_now();
        }
        assert_eq!(count(&switcher), 2);
        switcher.shut_down();
        // The shut down has a limit; the write is the worker's and may come after it.
        while opens_of(&std::fs::read(&file).expect("record"), "a.md") != 2 {
            std::thread::yield_now();
        }
        assert_eq!(count(&switcher), 2);
    }

    // Task #468 (test 9, the close; test 10).
    #[test]
    fn a_held_record_holds_neither_a_query_nor_the_shut_down_and_nothing_is_made() {
        let dir = crate::test_temp_dir().join(format!("serat-app-held-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("fixture");
        let (switcher, release) = held_record(&dir);
        let answer = switcher.query(&SwitcherQueryArgs {
            query: String::new(),
            limit: 5,
            seq: 1,
        });
        assert!(!answer.discarded);
        let (done, shut) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            switcher.shut_down();
            done.send(())
        });
        // No passing run comes near the bound: without a limit this fails, not hangs.
        shut.recv_timeout(Duration::from_secs(30))
            .expect("the shut down waits for the held load");
        assert!(!dir.join(".serat").exists());
        release.send(()).expect("release");
    }

    fn listing(dir: &str, entries: Vec<TreeEntry>) -> TreeOut {
        TreeOut::Op(TreeOp::Listing {
            dir: dir.to_owned(),
            entries,
        })
    }

    #[test]
    fn the_tree_paths_follow_listings_upserts_and_removes() {
        let paths = TreePaths::default();
        paths.apply(&listing(
            "",
            vec![
                entry("a.md", TreeKind::Note),
                entry("img.png", TreeKind::Asset),
            ],
        ));
        paths.apply(&listing("sub", vec![entry("b.md", TreeKind::Note)]));
        assert_eq!(paths.note_paths(), ["a.md", "sub/b.md"]);

        paths.apply(&TreeOut::Op(TreeOp::Upsert {
            dir: "sub".to_owned(),
            entry: entry("c.md", TreeKind::Note),
            after: None,
        }));
        paths.apply(&TreeOut::Op(TreeOp::Remove {
            dir: "".to_owned(),
            name: "a.md".to_owned(),
        }));
        assert_eq!(paths.note_paths(), ["sub/b.md", "sub/c.md"]);

        // A removed directory takes everything beneath it.
        paths.apply(&TreeOut::Op(TreeOp::Remove {
            dir: "".to_owned(),
            name: "sub".to_owned(),
        }));
        assert!(paths.note_paths().is_empty());
        assert!(paths.generation() >= 5);
    }

    #[test]
    fn apply_bumps_generation_only_after_dirs_change() {
        let paths = Arc::new(TreePaths::default());
        let before = paths.generation();
        let held = paths.lock();
        let worker = Arc::clone(&paths);
        let apply = std::thread::spawn(move || {
            worker.apply(&listing("", vec![entry("a.md", TreeKind::Note)]));
        });
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            paths.generation(),
            before,
            "no bump while the change is pending"
        );
        drop(held);
        apply.join().expect("apply");
        assert!(paths.generation() > before);
        assert_eq!(paths.note_paths(), ["a.md"]);
    }

    // Task #185: the tree fallback's resolver is folded once per tree generation.
    #[test]
    fn the_link_resolver_is_built_once_per_tree_generation() {
        let paths = TreePaths::default();
        paths.apply(&listing("", vec![entry("a.md", TreeKind::Note)]));
        let first = paths.resolver();
        let second = paths.resolver();
        assert_eq!(
            paths.resolver_builds(),
            1,
            "an unchanged tree is not re-folded"
        );
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(first.resolve("a"), Some("a.md"));
        assert_eq!(first.resolve("b"), None);

        // Every mutation path invalidates: upsert, remove, listing.
        paths.apply(&TreeOut::Op(TreeOp::Upsert {
            dir: "sub".to_owned(),
            entry: entry("b.md", TreeKind::Note),
            after: None,
        }));
        assert_eq!(paths.resolver().resolve("b"), Some("sub/b.md"));
        assert_eq!(paths.resolver_builds(), 2);
        let _ = paths.resolver();
        assert_eq!(paths.resolver_builds(), 2);

        paths.apply(&TreeOut::Op(TreeOp::Remove {
            dir: "".to_owned(),
            name: "a.md".to_owned(),
        }));
        assert_eq!(paths.resolver().resolve("a"), None);
        assert_eq!(paths.resolver_builds(), 3);

        paths.apply(&listing("", vec![entry("z.md", TreeKind::Note)]));
        assert_eq!(paths.resolver().resolve("z"), Some("z.md"));
        assert_eq!(paths.resolver_builds(), 4);

        // The caller's earlier answer is still valid for what it saw.
        assert_eq!(first.resolve("a"), Some("a.md"));
    }

    /// Hold the line, let queries with the given seqs arrive in order, release, and
    /// return whether each was answered with items.
    fn arrive_in_order(seqs: &[u32]) -> Vec<bool> {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(dir.path().join("a.md"), "# a\n").expect("note");
        let paths = Arc::new(TreePaths::default());
        paths.apply(&listing("", vec![entry("a.md", TreeKind::Note)]));
        let vault = Arc::new(Vault::open(dir.path()).expect("vault"));
        let switcher = Switcher::new(vault, dir.path().join("none.db"), paths).expect("switcher");
        let turn = switcher
            .shared
            .gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut threads = Vec::new();
        for (n, seq) in seqs.iter().copied().enumerate() {
            let worker = Arc::clone(&switcher);
            threads.push(std::thread::spawn(move || {
                worker.query(&SwitcherQueryArgs {
                    seq,
                    query: "a".to_owned(),
                    limit: 5,
                })
            }));
            while switcher.shared.arrivals.load(Ordering::SeqCst) <= n as u64 {
                std::thread::sleep(Duration::from_millis(2));
            }
            // The entry is registered just after the ticket is taken.
            while switcher.shared.inflight.lock().expect("inflight").len() <= n {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        drop(turn);
        threads
            .into_iter()
            .map(|t| {
                let answer = t.join().expect("query");
                assert_eq!(answer.discarded, answer.items.is_empty());
                !answer.discarded
            })
            .collect()
    }

    #[test]
    fn a_query_is_superseded_only_by_a_later_arrival_with_a_higher_seq() {
        assert_eq!(arrive_in_order(&[1, 2]), [false, true], "the ordinary case");
        // Scheduler order put keystroke 2 first: both are answered, and the newest is
        // never the one discarded.
        assert_eq!(arrive_in_order(&[2, 1]), [true, true]);
        // After a reload the counter restarts: the low seq is not stale.
        assert_eq!(arrive_in_order(&[50, 1]), [true, true]);
    }

    // -- task #402: failed and late snapshots ------------------------------------------

    /// A switcher whose snapshots come from `source`, with the count of deliveries.
    fn scripted(
        source: impl Fn() -> Result<Corpus, IndexError> + Send + Sync + 'static,
    ) -> (Arc<Switcher>, Arc<AtomicU64>, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("dir");
        let vault = Arc::new(Vault::open(dir.path()).expect("vault"));
        let switcher = Switcher::with_source(
            vault,
            dir.path().join("none.db"),
            Arc::default(),
            Box::new(move |_| source()),
        )
        .expect("switcher");
        let delivered = Arc::new(AtomicU64::new(0));
        let count = Arc::clone(&delivered);
        switcher.on_snapshot(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
        });
        (switcher, delivered, dir)
    }

    fn corpus() -> Corpus {
        Corpus::from_paths(vec!["a.md".to_owned()])
    }

    fn failure() -> IndexError {
        IndexError::Corrupt {
            message: "scripted".to_owned(),
        }
    }

    /// What the worker does when it wakes at `now`. The test has stopped the worker.
    fn turn(switcher: &Switcher, now: Instant) -> bool {
        let due = switcher.shared.work().take_due(now);
        let rebuild = due.is_some_and(|(rebuild, _)| rebuild);
        if rebuild {
            switcher.shared.rebuild();
        }
        rebuild
    }

    /// Run the pending retry and check that it was set `wait` after the failure before.
    fn fails_then_waits(switcher: &Switcher, at: Instant, wait: Duration) -> Instant {
        let before = Instant::now();
        assert!(turn(switcher, at), "nothing was due");
        let after = Instant::now();
        let work = switcher.shared.work();
        let retry = work.retry_at.expect("a retry");
        assert_eq!(work.next_due(), Some(retry), "the worker wakes for it");
        assert!(
            before + wait <= retry && retry <= after + wait,
            "not {wait:?} after the failure"
        );
        retry
    }

    #[test]
    fn a_failed_snapshot_is_tried_again_at_doubling_intervals_until_one_succeeds() {
        let failures = Arc::new(AtomicU64::new(9));
        let left = Arc::clone(&failures);
        let (switcher, delivered, _dir) = scripted(move || {
            if left.load(Ordering::SeqCst) == 0 {
                return Ok(corpus());
            }
            left.fetch_sub(1, Ordering::SeqCst);
            Err(failure())
        });
        switcher.shut_down();
        switcher.index_state_changed(true);

        let mut due = Instant::now();
        for seconds in [1, 2, 4, 8, 16, 32, 60, 60, 60] {
            let retry = fails_then_waits(&switcher, due, Duration::from_secs(seconds));
            assert!(!turn(&switcher, retry - Duration::from_nanos(1)), "early");
            due = retry;
        }
        assert_eq!(delivered.load(Ordering::SeqCst), 0);
        assert_eq!(switcher.corpus_source(), CorpusSource::Tree);

        assert!(turn(&switcher, due));
        assert_eq!(delivered.load(Ordering::SeqCst), 1);
        assert_eq!(switcher.corpus_source(), CorpusSource::Index);
        assert_eq!(switcher.shared.work().next_due(), None);

        // A success starts again at the first wait.
        failures.store(1, Ordering::SeqCst);
        switcher.index_changed();
        let changed = switcher.shared.work().rebuild_at.expect("scheduled");
        fails_then_waits(&switcher, changed, RETRY_FIRST);
        assert_eq!(
            switcher.corpus_source(),
            CorpusSource::Index,
            "the last good snapshot stays"
        );
    }

    #[test]
    fn a_change_that_asks_sooner_wins_and_a_new_ready_starts_again() {
        let (switcher, _delivered, _dir) = scripted(|| Err(failure()));
        switcher.shut_down();
        switcher.index_state_changed(true);
        let first = fails_then_waits(&switcher, Instant::now(), RETRY_FIRST);
        let second = fails_then_waits(&switcher, first, RETRY_FIRST * 2);

        switcher.index_changed();
        let changed = switcher.shared.work().rebuild_at.expect("scheduled");
        assert!(changed < second);
        fails_then_waits(&switcher, changed, RETRY_FIRST * 4);

        // A retry that comes due first leaves a change that is still settling.
        let retry = switcher.shared.work().retry_at.expect("a retry");
        let settling = retry + REFRESH_DELAY;
        switcher.shared.work().rebuild_at = Some(settling);
        assert!(turn(&switcher, retry));
        assert_eq!(switcher.shared.work().rebuild_at, Some(settling));

        // Leaving `Ready` drops the retry.
        switcher.index_state_changed(false);
        assert_eq!(switcher.shared.work().retry_at, None);
        switcher.index_state_changed(true);
        let asked = switcher.shared.work().rebuild_at.expect("scheduled");
        fails_then_waits(&switcher, asked, RETRY_FIRST);
    }

    #[test]
    fn a_snapshot_that_began_before_the_state_left_ready_is_thrown_away() {
        // The state leaves while the snapshot is read, and has or has not come back.
        for (back, succeeds) in [(false, true), (true, true), (false, false), (true, false)] {
            let during: Arc<std::sync::OnceLock<std::sync::Weak<Switcher>>> = Arc::default();
            let seen = Arc::clone(&during);
            let (switcher, delivered, _dir) = scripted(move || {
                let switcher = seen.get().and_then(std::sync::Weak::upgrade).expect("set");
                switcher.index_state_changed(false);
                if back {
                    switcher.index_state_changed(true);
                }
                if succeeds {
                    Ok(corpus())
                } else {
                    Err(failure())
                }
            });
            switcher.shut_down();
            during.set(Arc::downgrade(&switcher)).expect("once");
            switcher.index_state_changed(true);
            assert!(turn(&switcher, Instant::now()));

            let case = format!("back: {back}, succeeds: {succeeds}");
            assert_eq!(delivered.load(Ordering::SeqCst), 0, "{case}");
            assert_eq!(switcher.corpus_source(), CorpusSource::Tree, "{case}");
            assert!(switcher.shared.marks().latest.is_none(), "{case}");
            let work = switcher.shared.work();
            assert_eq!(work.retry_at, None, "{case}");
            assert_eq!(work.rebuild_at.is_some(), back, "{case}");
        }
    }

    #[test]
    fn closing_while_a_retry_is_due_runs_no_retry() {
        let attempts = Arc::new(AtomicU64::new(0));
        let (tried, first) = std::sync::mpsc::channel();
        let (count, tried) = (Arc::clone(&attempts), Mutex::new(tried));
        let (switcher, _delivered, _dir) = scripted(move || {
            count.fetch_add(1, Ordering::SeqCst);
            let _ = tried.lock().expect("tx").send(());
            Err(failure())
        });
        switcher.index_state_changed(true);
        first
            .recv_timeout(Duration::from_secs(30))
            .expect("the first try");
        {
            // Due and stopping in one step: the worker may still be storing the retry of
            // the first try, or be waiting for it.
            let mut work = switcher.shared.work();
            work.retry_at = Some(Instant::now());
            work.stop = true;
        }
        // Joins the worker, from another thread: one that did not stop fails the test
        // here instead of hanging it.
        let (closed, done) = std::sync::mpsc::channel();
        let closing = Arc::clone(&switcher);
        std::thread::spawn(move || {
            closing.shut_down();
            drop(closing);
            let _ = closed.send(());
        });
        done.recv_timeout(Duration::from_secs(30))
            .expect("the worker stops");
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert_eq!(
            Arc::strong_count(&switcher.shared),
            1,
            "nothing outlives it"
        );
    }

    #[test]
    fn messages_that_are_not_ops_change_nothing() {
        let paths = TreePaths::default();
        paths.apply(&TreeOut::WalkSettled { empty_folders: 0 });
        assert_eq!(paths.generation(), 0);
    }
}
