//! Wiring of `serat_index::ExtractionQueue` to one open vault (task #294).
//!
//! Serves: FR-BIN-07, FR-BIN-08, FR-BIN-09, FR-BIN-10, NFR-PRF-09, NFR-REL-03,
//! NFR-USE-03. Honours: ADR-0024 decisions 2 and 4, Amendment 3.
//!
//! No domain logic: the queue is serat-index's and the extractor serat-extract's. This
//! says when a queue runs, publishes its state in `IndexStatus`, and asks for the
//! cache clean-up.
//!
//! **When it runs.** From the end of the open's catch-up, or from the `Ready` that ends a
//! rebuild (the rebuild is the reconciliation), so never during a bulk first pass. It
//! is stopped before the index is rebuilt or closed, and a new one, with a new
//! extractor, follows a rebuild.
//!
//! **Where the workers are: the directory of the running executable**, and nowhere
//! else. No environment variable, setting or `PATH` lookup names it, because what is
//! there gets run on the user's files. A bundle ships them beside the application's
//! binary (Tauri's `externalBin` puts them there; task #262), and `cargo` puts the
//! binaries of one profile in one directory, so `cargo build -p serat-extract-worker`
//! is all a development build needs. A directory with no worker is `unavailable`, and
//! the queue still runs: cached text needs none.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak, mpsc};
use std::time::{Duration, Instant};

use serat_core::ContentHash;
use serat_extract::Extractor;
use serat_extract::contract::Limits;
use serat_index::{ExtractionQueue, IdleGate, OffReason, QueueOptions};
use serat_vault::Vault;

use crate::index::{IndexHandleSlot, index_dir_for};
use crate::ipc::{ExtractionReason, ExtractionStatus, IndexState};
use crate::state::Publisher;

/// The clean-up at open runs at most this often.
const CLEAN_UP_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// How often the clean-up at open asks whether the queue is idle.
const IDLE_POLL: Duration = Duration::from_millis(500);

/// The directory of the running executable. Empty, which the extractor refuses, if the
/// operating system cannot say.
pub(crate) fn installed_worker_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf))
        .unwrap_or_default()
}

struct Running {
    extractor: Arc<Extractor>,
    queue: ExtractionQueue,
}

#[derive(Default)]
struct Inner {
    running: Option<Running>,
    /// Counts the stops. A start that meets another count is thrown away.
    stops: u64,
    /// The count each start under way began at.
    starting: Vec<u64>,
    /// [`Extraction::pause_aside`] waits for no start that began before this count, and
    /// nor does a later stop.
    left_behind: u64,
    /// A rebuild has the index.
    paused: bool,
    closed: bool,
}

impl Inner {
    /// Whether a start that a stop waits for has not ended.
    fn start_under_way(&self) -> bool {
        self.starting.iter().any(|&at| at >= self.left_behind)
    }
}

/// The clean-up a close owes, to run once the index is closed.
pub(crate) struct CleanUp {
    extractor: Arc<Extractor>,
    live: HashSet<ContentHash>,
}

impl CleanUp {
    pub(crate) fn run(self) {
        clean_up(&self.extractor, &self.live, &|| false);
    }
}

/// One open vault's extraction.
pub(crate) struct Extraction {
    vault: Arc<Vault>,
    workers: PathBuf,
    publisher: Weak<Publisher>,
    slot: IndexHandleSlot,
    /// `Rebuilding` was published and no `Ready` since.
    rebuilding: AtomicBool,
    /// Never held while waiting for a thread or while the drive is touched: the folder
    /// watch takes it (#399).
    inner: Mutex<Inner>,
    /// A start has ended.
    started: Condvar,
    /// Runs in a start, before it touches the drive.
    #[cfg(test)]
    pub(crate) starting: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    /// How many clean-ups at open were started.
    #[cfg(test)]
    pub(crate) cleaners: std::sync::atomic::AtomicU32,
}

impl Extraction {
    pub(crate) fn new(
        vault: Arc<Vault>,
        workers: PathBuf,
        publisher: &Arc<Publisher>,
        slot: IndexHandleSlot,
    ) -> Arc<Self> {
        Arc::new(Self {
            vault,
            workers,
            publisher: Arc::downgrade(publisher),
            slot,
            rebuilding: AtomicBool::new(false),
            inner: Mutex::default(),
            started: Condvar::new(),
            #[cfg(test)]
            starting: Mutex::default(),
            #[cfg(test)]
            cleaners: std::sync::atomic::AtomicU32::new(0),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every state the publisher publishes: the `Ready` that ends a rebuild starts the
    /// queue, on a thread of its own because this runs inside the publisher.
    pub(crate) fn index_published(self: &Arc<Self>, state: &IndexState) {
        match state {
            IndexState::Rebuilding { .. } => self.rebuilding.store(true, Ordering::SeqCst),
            IndexState::Ready { .. } if self.rebuilding.swap(false, Ordering::SeqCst) => {
                let this = Arc::clone(self);
                if let Err(err) = std::thread::Builder::new()
                    .name("serat-extract-start".to_owned())
                    .spawn(move || this.start_once_published())
                {
                    eprintln!("serat: extraction could not start: {err}");
                }
            }
            _ => {}
        }
    }

    /// The observer runs before the publisher stores the state. Starting at once would
    /// report extraction beside `Rebuilding`.
    fn start_once_published(self: &Arc<Self>) {
        while let Some(publisher) = self.publisher.upgrade()
            && !publisher.is_retired()
            && matches!(publisher.status().state, IndexState::Rebuilding { .. })
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.start();
    }

    fn extractor(&self) -> std::io::Result<Extractor> {
        let vault = Arc::clone(&self.vault);
        let extractor = Extractor::new(
            self.workers.clone(),
            index_dir_for(self.vault.root()),
            Arc::clone(&self.vault) as Arc<dyn serat_core::AssetLocator>,
            Limits::default(),
        )?;
        // Task #399: the cache makes no `.serat/` in an empty mount point.
        Ok(extractor.confirm_folders_with(move || vault.check_folder_and_witness("")))
    }

    /// Start the queue, unless one runs or is being started, a rebuild has the index,
    /// the vault is closing or there is no index.
    pub(crate) fn start(self: &Arc<Self>) {
        loop {
            let at = {
                let mut inner = self.lock();
                if inner.closed
                    || inner.paused
                    || inner.running.is_some()
                    || inner.starting.contains(&inner.stops)
                {
                    return;
                }
                let at = inner.stops;
                inner.starting.push(at);
                at
            };
            // Without the lock: this touches the drive, which may not answer.
            let built = self.build(at);
            let mut inner = self.lock();
            let stale = inner.stops != at;
            let thrown = match built {
                Some(running) if !stale => {
                    inner.running = Some(running);
                    None
                }
                other => other,
            };
            drop(inner);
            // Before a stop that waits for this start goes on.
            if let Some(running) = thrown {
                running.queue.shutdown();
            }
            let mut inner = self.lock();
            if let Some(i) = inner.starting.iter().position(|&s| s == at) {
                inner.starting.swap_remove(i);
            }
            drop(inner);
            self.started.notify_all();
            if !stale {
                return;
            }
        }
    }

    /// The queue for the index that is there now, unless a stop came since `at`.
    fn build(&self, at: u64) -> Option<Running> {
        let writer = {
            let slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
            slot.as_ref().map(serat_index::IndexHandle::writer)
        };
        let (Some(writer), Some(publisher)) = (writer, self.publisher.upgrade()) else {
            return None;
        };
        let index_dir = index_dir_for(self.vault.root());
        let failed = |why: &dyn std::fmt::Display| {
            eprintln!("serat: extraction could not start: {why}");
            let inner = self.lock();
            if inner.stops == at {
                publisher.set_extraction(ExtractionStatus::Unavailable {
                    reason: ExtractionReason::StartFailed,
                });
            }
            None
        };
        #[cfg(test)]
        {
            let hook = self.starting.lock().expect("hook").clone();
            if let Some(hook) = hook {
                hook();
            }
        }
        let extractor = match self.extractor() {
            Ok(extractor) => Arc::new(extractor),
            Err(err) => return failed(&err),
        };
        // Published before the queue runs, so that an `off` it finds is not overwritten.
        let status = if extractor.has_workers() {
            ExtractionStatus::On
        } else {
            ExtractionStatus::Unavailable {
                reason: ExtractionReason::WorkersMissing,
            }
        };
        {
            let inner = self.lock();
            if inner.stops != at {
                return None;
            }
            publisher.set_extraction(status);
        }
        let telling = self.publisher.clone();
        let options = QueueOptions {
            on_off: Some(Box::new(move |reason, detail| {
                let reason = match reason {
                    OffReason::ConfinementUnavailable => ExtractionReason::ConfinementUnavailable,
                };
                if let Some(publisher) = telling.upgrade() {
                    publisher.set_extraction(ExtractionStatus::Off {
                        reason,
                        detail: (!detail.is_empty()).then(|| detail.to_owned()),
                    });
                }
            })),
            ..QueueOptions::default()
        };
        let queue = match ExtractionQueue::start(
            &index_dir,
            writer,
            Arc::clone(&extractor) as Arc<dyn serat_core::AssetExtractor>,
            options,
        ) {
            Ok(queue) => queue,
            Err(err) => return failed(&err),
        };
        if !extractor.cleaned_within(CLEAN_UP_EVERY) {
            let (gate, extractor) = (queue.idle_gate(), Arc::clone(&extractor));
            #[cfg(test)]
            self.cleaners.fetch_add(1, Ordering::SeqCst);
            if let Err(err) = std::thread::Builder::new()
                .name("serat-extract-cleanup".to_owned())
                .spawn(move || clean_up_when_idle(&gate, &extractor))
            {
                eprintln!("serat: the cache clean-up could not start: {err}");
            }
        }
        Some(Running { extractor, queue })
    }

    #[cfg(test)]
    pub(crate) fn idle_gate(&self) -> Option<IdleGate> {
        self.lock().running.as_ref().map(|r| r.queue.idle_gate())
    }

    #[cfg(test)]
    pub(crate) fn is_running(&self) -> bool {
        self.lock().running.is_some()
    }

    /// Stop the queue and start none until [`Extraction::resume`]: for a rebuild.
    pub(crate) fn pause(&self) {
        let running = {
            let mut inner = self.lock();
            inner.paused = true;
            inner.stops += 1;
            let mut inner = self
                .started
                .wait_while(inner, |inner| inner.start_under_way())
                .unwrap_or_else(PoisonError::into_inner);
            inner.running.take()
        };
        if let Some(running) = running {
            running.queue.shutdown();
        }
    }

    /// [`Extraction::pause`] that waits for nothing: for a lost vault folder (#399),
    /// where a worker thread may be stuck on a drive that does not answer.
    pub(crate) fn pause_aside(&self) {
        let running = {
            let mut inner = self.lock();
            inner.paused = true;
            inner.stops += 1;
            inner.left_behind = inner.stops;
            inner.running.take()
        };
        if let Some(running) = running {
            let spawned = std::thread::Builder::new()
                .name("serat-extract-stop".to_owned())
                .spawn(move || running.queue.shutdown());
            if let Err(err) = spawned {
                // The closure, and the queue in it, was dropped, which stops the queue.
                eprintln!("serat: extraction was stopped without a thread of its own: {err}");
            }
        }
    }

    pub(crate) fn resume(&self) {
        self.lock().paused = false;
    }

    /// Stop for good, before the writer stops. The workers are killed, and what they
    /// had stays `pending`. Waits at most `deadline`. If nothing was left to do once
    /// the queue had stopped, returns the cache clean-up, which the caller runs after
    /// closing the index, so that it takes no time from that. Otherwise the clean-up
    /// is left to a later open.
    pub(crate) fn close(&self, deadline: Duration) -> Option<CleanUp> {
        let until = Instant::now() + deadline;
        let running = {
            let mut inner = self.lock();
            inner.closed = true;
            inner.stops += 1;
            let (mut inner, _) = self
                .started
                .wait_timeout_while(inner, deadline, |inner| inner.start_under_way())
                .unwrap_or_else(PoisonError::into_inner);
            inner.running.take()
        };
        let Running { extractor, queue } = running?;
        // A clean-up at open may hold the gate the next step waits at.
        queue.interrupt_idle_work();
        let (done, stopped) = mpsc::channel::<Option<CleanUp>>();
        let spawned = std::thread::Builder::new()
            .name("serat-extract-stop".to_owned())
            .spawn(move || {
                let owed = queue
                    .shutdown_for_close()
                    .map(|live| CleanUp { extractor, live });
                let _ = done.send(owed);
            });
        if let Err(err) = spawned {
            // The closure, and the queue in it, was dropped, which stops the queue.
            eprintln!("serat: extraction was stopped without a thread of its own: {err}");
            return None;
        }
        match stopped.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(owed) => owed,
            Err(_) => {
                eprintln!("serat: extraction did not stop within {deadline:?}; detached");
                None
            }
        }
    }
}

fn clean_up(extractor: &Extractor, live: &HashSet<ContentHash>, end: &dyn Fn() -> bool) {
    if let Err(err) = extractor.clean_up_until(&|hash| live.contains(&hash), end) {
        eprintln!("serat: the extraction cache was not cleaned: {err}");
    }
}

/// The clean-up at open: once the queue has nothing left (ADR-0024 decision 2). The
/// queue claims nothing while it runs, because it deletes every temporary file and an
/// entry being written is one. Ends without cleaning if the queue is stopped first.
fn clean_up_when_idle(gate: &IdleGate, extractor: &Extractor) {
    while gate.run_if_idle(|live, end| clean_up(extractor, live, end)) == Some(false) {
        std::thread::sleep(IDLE_POLL);
    }
}

// Windows refuses the rename this module's test makes.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serat_core::{AssetExtractor, VaultPath};

    /// Task #399, rule 1: the cache makes no folder in an empty one that stands where a
    /// vault with one proof was. The plain check would say yes there.
    #[test]
    fn the_cache_makes_nothing_in_an_empty_folder_in_the_vaults_place() {
        let base = crate::test_temp_dir().join(format!("serat-cache-asks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, workers) = (base.join("vault"), base.join("workers"));
        std::fs::create_dir_all(root.join(".serat")).expect("fixture");
        std::fs::create_dir_all(&workers).expect("fixture");
        // Enough to be installed: the entry's folders are made before it is started.
        let worker = format!("serat-extract-pdf{}", std::env::consts::EXE_SUFFIX);
        std::fs::write(workers.join(worker), "").expect("worker");
        let _base = crate::TestDir::new(base.clone());

        let vault = Arc::new(Vault::open(&root).expect("vault").without_identity());
        let publisher = Arc::new(Publisher::new(
            "v1".to_owned(),
            Arc::new(crate::startup::Startup::begin()),
            Arc::new(crate::state::Events::default()),
        ));
        let extraction = Extraction::new(vault, workers, &publisher, IndexHandleSlot::default());
        let extractor = extraction.extractor().expect("extractor");

        std::fs::rename(&root, base.join("away")).expect("move away");
        std::fs::create_dir(&root).expect("the mount point");
        let _ = extractor.extract(
            &VaultPath::new("a.pdf").expect("path"),
            ContentHash::from_hex(&"0".repeat(64)).expect("hash"),
        );
        assert!(std::fs::read_dir(&root).expect("dir").next().is_none());
    }
}
