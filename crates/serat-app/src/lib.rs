//! The Tauri shell: commands, events, wiring. No domain logic.
//!
//! `serat-app` depends on every other crate and nothing depends on it (architecture
//! §2.1). It owns the boundary — the commands and events of `contracts/ipc.rs`, the
//! settings file, the startup trace — and owns no capability: reading, writing,
//! watching and walking are `serat-vault`'s, and the index is `serat-index`'s. Where a
//! rule is enforced here (only `.md` is writable; a path may not escape the vault) it
//! is a *boundary* rule, stated in the contract, and it is enforced here because this
//! is where an agent, an MCP client or a future feature would otherwise reach past it.
//!
//! # Task S1 — what this is and is not
//!
//! P0's shell: open a vault, read one file, write one file, and publish what the index
//! is doing. No product features. In particular the index open check itself is task I6
//! and is not written; [`index::SeratIndexOpen`] publishes an honest
//! `IndexState::Unavailable` naming the task rather than a fabricated `Ready`.
//!
//! # The generated TypeScript (ADR-0007, NFR-MNT-01)
//!
//! This crate takes `contracts/ipc.rs` as its [`ipc`] module by path, so there is
//! exactly one copy of the contract in the repository and no possibility of the two
//! drifting. The *generator of record* is the `serat-contracts` crate, not this one —
//! it exists so the contract is compiled and exported by the ordinary test run even
//! before `serat-app` does:
//!
//! ```sh
//! TS_RS_EXPORT_DIR=../app/src/ipc/generated cargo test -p serat-contracts
//! ```
//!
//! The path is relative to the **crate** directory, not the workspace root. The output
//! is committed in `app/src/ipc/generated`; CI regenerates and fails on a diff.
//!
//! Because this crate includes the same file, its own test run exports the same ten
//! types a second time, into `crates/serat-app/bindings/`. That directory is ignored
//! and is not the committed copy.

// Test code reads its own fixtures (ADR-0018 C1); production reads stay under clippy.toml.
#![cfg_attr(test, allow(clippy::disallowed_methods))]

// Feature unification must not smuggle serat-index's test hooks into a release build
// (task #52): `cargo build --workspace --release` unifies them in via bench/budget.
//
// The one exception is `bench-bridge` (task #172): the IPC-bridge example needs a release
// build, and its dev-dependencies enable the hooks on every example build. The feature is
// off in every shipped artifact because `src/main.rs` refuses to compile with it, so the
// `serat` binary keeps this guard in full; CI proves both halves (budgets.yml,
// `serat-app-release-guard`).
const _: () = assert!(
    !serat_index::TEST_HOOKS || cfg!(debug_assertions) || cfg!(feature = "bench-bridge"),
    "test-hooks must not reach a release build"
);
// The same for serat-vault's (task #35): `Vault::with_platform` can switch off the
// containment rules (T-07, T-10, NFR-SEC-06), so it must never be reachable in a release.
const _: () = assert!(
    !serat_vault::TEST_HOOKS || cfg!(debug_assertions) || cfg!(feature = "bench-bridge"),
    "serat-vault test-hooks must not reach a release build"
);
// And serat-sq's (task #297): `compile_general` is for the differential tests only.
const _: () = assert!(
    !serat_sq::TEST_HOOKS || cfg!(debug_assertions) || cfg!(feature = "bench-bridge"),
    "serat-sq test-hooks must not reach a release build"
);

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};

use serde::Serialize;
use tauri::{Emitter, WebviewUrl, WebviewWindowBuilder};

mod acl_manifest;
mod asset;
pub mod cli;
pub mod commands;
pub mod consumer;
pub mod editor;
pub mod error;
mod extraction;
pub mod folder;
pub mod gitignore;
mod hydrate;
pub mod index;
mod nav_guard;
pub mod offload;
pub mod query;
mod query_command;
pub mod quick_check;
pub mod reads;
mod security_config;
pub mod settings;
pub mod startup;
pub mod state;
pub mod switcher;
pub mod tree_stream;
pub mod vault;

/// The IPC contract, taken by path from `contracts/`.
///
/// The architect owns the file; this crate compiles it. Taking it by path rather than
/// copying it into `src/` is the difference between a contract and a snapshot of one:
/// there is nothing to keep in sync, because there is only one file.
#[path = "../../../contracts/ipc.rs"]
pub mod ipc;

/// Where this crate's tests put their fixture directories (NFR-REL-01, NFR-MNT-01).
///
/// Every fixture that opens an index leaves a WAL `index.db-shm`, which SQLite maps into the
/// process. On a thin-provisioned disk under a concurrent build, a page fault on that mapping
/// failed and killed the test binary with SIGBUS (`docs/05-testing/sigbus-105.md`). `/dev/shm`
/// is tmpfs, so the mapping is memory-backed and cannot fail for want of a disk block; it is
/// used when it exists and is writable, otherwise the ordinary temp dir. Test code only: the
/// shipped app keeps WAL on the user's disk (ADR-0015).
#[cfg(test)]
pub(crate) fn test_temp_dir() -> std::path::PathBuf {
    use std::sync::OnceLock;
    static ROOT: OnceLock<std::path::PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let shm = std::path::Path::new("/dev/shm");
        let probe = shm.join(format!("serat-app-probe-{}", std::process::id()));
        if shm.is_dir() && std::fs::write(&probe, b"x").is_ok() {
            let _ = std::fs::remove_file(&probe);
            shm.to_path_buf()
        } else {
            std::env::temp_dir()
        }
    })
    .clone()
}

/// A fixture directory that removes itself when dropped, so a panicking test cleans up too.
/// `/dev/shm` is RAM: a fixture left behind there is memory held until the next reboot.
#[cfg(test)]
pub(crate) struct TestDir(std::path::PathBuf, std::path::PathBuf);

#[cfg(test)]
impl TestDir {
    pub(crate) fn new(path: std::path::PathBuf) -> Self {
        Self(path.clone(), path)
    }

    /// Derefs to `path` (a file inside the fixture, say) but removes `root` on drop.
    pub(crate) fn within(path: std::path::PathBuf, root: std::path::PathBuf) -> Self {
        Self(path, root)
    }
}

#[cfg(test)]
impl std::ops::Deref for TestDir {
    type Target = std::path::PathBuf;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[cfg(test)]
impl AsRef<std::path::Path> for TestDir {
    fn as_ref(&self) -> &std::path::Path {
        &self.0
    }
}

#[cfg(test)]
impl Drop for TestDir {
    fn drop(&mut self) {
        // An index opened in the fixture is closed by an actor thread that can outlive the
        // test's `AppState` (a close is asynchronous, and a test may remove the directory
        // itself before the state drops). That thread writes `.serat/index.db`, its WAL and the
        // clean-close marker after the first removal and so recreates the directory: task #153
        // found such leftovers in `/dev/shm`, which is RAM. The test may already have removed the
        // directory, so there is nothing to look at to know an index was there: always keep removing
        // until the path has stayed absent for 100 ms (at most 2 s).
        let remove = |path: &std::path::Path| {
            // A test may have replaced the directory with a file to force a write error.
            if std::fs::remove_dir_all(path).is_err() {
                let _ = std::fs::remove_file(path);
            }
        };
        remove(&self.1);
        let (mut quiet, mut waited) = (0, 0);
        while quiet < 4 && waited < 80 {
            std::thread::sleep(std::time::Duration::from_millis(25));
            waited += 1;
            if self.1.exists() {
                quiet = 0;
                remove(&self.1);
            } else {
                quiet += 1;
            }
        }
        if quiet < 4 {
            eprintln!(
                "serat-app test fixture still being recreated after 2 s, left behind: {}",
                self.1.display()
            );
        }
    }
}

use cli::Boot;
use ipc::{BootInfo, INDEX_STATUS_EVENT, OpenVaultArgs};
use security_config::MAIN_WINDOW_LABEL;
use startup::Startup;
use state::AppState;

/// What `--exit-after-ready` writes to [`crate::startup::TRACE_ENV`] (task #111).
///
/// The startup trace, flattened, plus a snapshot of [`AppState::save_path_outcomes`]
/// taken at the same moment — process-lifetime totals of a counter `bench/budget` has
/// no other way to reach (F-391): it may not link `serat-app` under the dependency
/// rule (architecture §2.1), and there is no IPC command for it either, because that
/// would mean granting a benchmark-only command the ACL surface a shipped webview
/// never calls (ADR-0012's "exactly the five commands boot.js invokes"). The trace
/// file is already the diagnostic channel a harness reads that a user's session never
/// takes, so this rides the same line rather than opening a second one.
///
/// A run over an untouched vault reports every field `0` — not the absence of a
/// measurement, the true count for a process that never called `write_file`. A
/// harness measuring the real save path (task #94) diffs two of these, the way
/// [`AppState::save_path_outcomes`]'s own doc says to.
///
/// The `save_*` fields below are `--bench-save-list`'s (test-engineer's contract for
/// #94, agreed 2026-09-08): outcome-keyed, not a flat timing series, because a
/// refused submit fails fast inside `apply()` and mixing its near-instant elapsed
/// time into the asserted series would deflate the p95 NFR-PRF-03 is judged on
/// (F-19/F-382's failure shape, the reason this whole task exists). Zero on a run
/// that did not pass `--bench-save-list` — the same "true count, not an absence"
/// rule as `save_path_outcomes` above.
#[derive(Debug, Serialize)]
struct BenchmarkExitReport<'a> {
    #[serde(flatten)]
    trace: &'a startup::Trace,
    save_path_outcomes: state::SavePathOutcomes,
    /// How many paths `--bench-save-list` named — the attempted denominator #94's
    /// assertion is against, not just a symptom count.
    save_attempted: usize,
    /// Elapsed milliseconds of every save whose outcome was `submitted`. **This is
    /// the series NFR-PRF-03's p95 is asserted against.**
    save_submitted_ms: Vec<f64>,
    /// How many attempted saves found no index handle. Test-engineer's rule: must be
    /// a hard zero for a valid run. `serat-app` only reports the count; the
    /// assertion that a non-zero value invalidates the run is `bench/budget`'s.
    save_handle_missing: u64,
    /// How many attempted saves were refused by the writer — ordinary backpressure
    /// (ADR-0011), not necessarily zero, and not asserted against the p95.
    save_writer_refused: u64,
    /// Elapsed milliseconds of every refused save, reported for diagnosing the
    /// queue and excluded from `save_submitted_ms` for the reason stated there.
    save_writer_refused_ms: Vec<f64>,
    /// Per submitted save, parallel to `save_submitted_ms` (task #196): a WAL checkpoint
    /// was running at, or started or ended inside, the save's write. Empty when the
    /// index had no `WalHealth`.
    save_checkpoint_overlap: Vec<bool>,
    /// Per submitted save, parallel to `save_checkpoint_overlap` (task #199): which kind
    /// of run overlapped, `idle`, `size-bound` or `no` (`yes` when one overlapped but the
    /// kind was gone by the time it was read). Empty when the index had no `WalHealth`.
    save_checkpoint_kind: Vec<&'static str>,
    /// Per submitted save: the FTS5 segment count fell between the write's start and
    /// its end, i.e. a merge commit landed in the window (`FtsProbe`).
    save_fts_merge: Vec<bool>,
    /// Per submitted save: a writer turn of at least `SLOW_TURN` overlapped the window.
    /// The interval ends at the submit, not the commit, so this is how a long commit
    /// can reach a sample at all.
    save_slow_commit: Vec<bool>,
    /// Saves whose segment probe failed (counted as no merge, and said so).
    save_flag_probe_failures: u64,
    /// Per submitted save, parallel to `save_submitted_ms` (task #207): how long each phase
    /// of the save path took inside the asserted interval, report-only (ADR-0019). Every
    /// array is empty when no phase was collected.
    #[serde(flatten)]
    save_phases: SavePhaseSeries,
    /// `CheckpointStats::deferred_busy` at the end of the run.
    save_checkpointer_deferred_busy: u64,
    /// PASSIVE plus RESTART checkpoint runs over the run.
    save_checkpointer_runs: u64,
    /// `CheckpointStats::floor_skips` at the end of the run (task #199).
    save_checkpointer_floor_skips: u64,
}

/// One array per save phase (task #207), each parallel to `save_submitted_ms`. `other` is the
/// interval's own elapsed time less every marked phase (echo recording, the clock reads
/// themselves), plus what was marked `Other` (the write's return and the index-handle slot's
/// lock wait). The open-vault and per-path lock waits are in `hash`.
#[derive(Debug, Default, Serialize)]
struct SavePhaseSeries {
    save_phase_hash_ms: Vec<f64>,
    save_phase_write_ms: Vec<f64>,
    save_phase_sync_ms: Vec<f64>,
    save_phase_rename_ms: Vec<f64>,
    save_phase_load_ms: Vec<f64>,
    save_phase_parse_ms: Vec<f64>,
    save_phase_submit_ms: Vec<f64>,
    save_phase_other_ms: Vec<f64>,
    #[serde(flatten)]
    hash_parts: HashPartSeries,
}

/// What `save_phase_hash_ms` is made of (task #473), one array per
/// [`serat_vault::save_phases::HashPart`], each parallel to `save_submitted_ms` and summing
/// to it. Report-only.
#[derive(Debug, Default, Serialize)]
struct HashPartSeries {
    save_hash_part_wait_ms: Vec<f64>,
    save_hash_part_digest_ms: Vec<f64>,
    save_hash_part_folder_ms: Vec<f64>,
    save_hash_part_resolve_ms: Vec<f64>,
    save_hash_part_lock_ms: Vec<f64>,
    save_hash_part_open_ms: Vec<f64>,
    save_hash_part_read_ms: Vec<f64>,
}

impl HashPartSeries {
    fn push(&mut self, parts: &[std::time::Duration; serat_vault::save_phases::HASH_PARTS]) {
        let series = [
            &mut self.save_hash_part_wait_ms,
            &mut self.save_hash_part_digest_ms,
            &mut self.save_hash_part_folder_ms,
            &mut self.save_hash_part_resolve_ms,
            &mut self.save_hash_part_lock_ms,
            &mut self.save_hash_part_open_ms,
            &mut self.save_hash_part_read_ms,
        ];
        for (series, part) in series.into_iter().zip(parts) {
            series.push(part.as_secs_f64() * 1000.0);
        }
    }
}

impl SavePhaseSeries {
    fn push(
        &mut self,
        spent: &[std::time::Duration; serat_vault::save_phases::COUNT],
        total_ms: f64,
    ) {
        let ms = |d: &std::time::Duration| d.as_secs_f64() * 1000.0;
        let sum: f64 = spent.iter().map(ms).sum();
        let other = ms(&spent[7]);
        self.save_phase_hash_ms.push(ms(&spent[0]));
        self.save_phase_write_ms.push(ms(&spent[1]));
        self.save_phase_sync_ms.push(ms(&spent[2]));
        self.save_phase_rename_ms.push(ms(&spent[3]));
        self.save_phase_load_ms.push(ms(&spent[4]));
        self.save_phase_parse_ms.push(ms(&spent[5]));
        self.save_phase_submit_ms.push(ms(&spent[6]));
        self.save_phase_other_ms
            .push((total_ms - sum).max(0.0) + other);
    }
}

/// What [`run_save_benchmark`] measured, before it is folded into
/// [`BenchmarkExitReport`] beside the startup trace.
#[derive(Debug, Default)]
struct SaveBenchmarkResult {
    attempted: usize,
    submitted_ms: Vec<f64>,
    handle_missing: u64,
    writer_refused: u64,
    writer_refused_ms: Vec<f64>,
    checkpoint_overlap: Vec<bool>,
    checkpoint_kind: Vec<&'static str>,
    fts_merge: Vec<bool>,
    slow_commit: Vec<bool>,
    phases: SavePhaseSeries,
    flag_probe_failures: u64,
    checkpointer_deferred_busy: u64,
    checkpointer_runs: u64,
    checkpointer_floor_skips: u64,
}

/// Whether a checkpoint overlapped a window (task #183's criterion, #165's origin): one
/// was running when it opened or closed, or the run counters moved between.
fn checkpoint_overlapped(
    running_at_start: bool,
    running_at_end: bool,
    runs_at_start: u64,
    runs_at_end: u64,
) -> bool {
    running_at_start || running_at_end || runs_at_start != runs_at_end
}

/// The tag text for a window's checkpoint (task #199): the kind of run that overlapped,
/// `no` when none did, `yes` when the criterion says one did but no kind was seen (a
/// run that ended between the two reads).
fn checkpoint_kind_label(overlapped: bool, kind: Option<serat_index::RunKind>) -> &'static str {
    match (overlapped, kind) {
        // A kind with no overlap is a run seen mid-counter-update: not an overlap.
        (false, _) => "no",
        (true, Some(kind)) => kind.label(),
        (true, None) => "yes",
    }
}

/// A FTS5 merge landed in a window: the segment count read after is below the one read
/// before. `None` (a probe failed) is "not seen", counted by the caller.
fn merge_landed(before: Option<u32>, after: Option<u32>) -> bool {
    matches!((before, after), (Some(b), Some(a)) if a < b)
}

/// What one save's window is tagged from, read around the timed write (task #196).
struct Tagger {
    health: Option<Arc<serat_index::WalHealth>>,
    fts: Option<serat_index::FtsProbe>,
}

/// The state read just before a timed write.
struct Before {
    /// One load of the running run, and one stats snapshot: both flags derive from them.
    running_kind: Option<serat_index::RunKind>,
    stats: serat_index::CheckpointStats,
    segments: Option<u32>,
}

impl Tagger {
    fn new(state: &AppState) -> Self {
        let fts = state
            .vault_root()
            .and_then(|root| serat_index::FtsProbe::open(&index::index_dir_for(&root)).ok());
        Self {
            health: state.wal_health(),
            fts,
        }
    }

    fn running_kind(&self) -> Option<serat_index::RunKind> {
        self.health
            .as_ref()
            .and_then(|h| h.checkpoint_kind_running())
    }

    fn stats(&self) -> serat_index::CheckpointStats {
        self.health.as_ref().map(|h| h.stats()).unwrap_or_default()
    }

    fn segments(&self) -> Option<u32> {
        self.fts.as_ref().and_then(|p| p.segments().ok())
    }

    fn before(&self) -> Before {
        Before {
            running_kind: self.running_kind(),
            stats: self.stats(),
            segments: self.segments(),
        }
    }

    /// `(checkpoint overlap, its kind, merge landed, probe failed)`.
    fn after(&self, before: &Before) -> (bool, &'static str, bool, bool) {
        let segments = self.segments();
        let (running_after, stats_after) = (self.running_kind(), self.stats());
        let runs = |s: &serat_index::CheckpointStats| s.passive_runs + s.restart_runs;
        let overlapped = checkpoint_overlapped(
            before.running_kind.is_some(),
            running_after.is_some(),
            runs(&before.stats),
            runs(&stats_after),
        );
        let kind = serat_index::overlap_kind(
            before.running_kind,
            running_after,
            &before.stats,
            &stats_after,
        );
        (
            overlapped,
            checkpoint_kind_label(overlapped, kind),
            merge_landed(before.segments, segments),
            before.segments.is_none() || segments.is_none(),
        )
    }
}

/// Save every vault-relative path in `list_path`, in order, through the real save
/// path (`AppState::write_file` — no watcher, no debounce, §3.1.1), timing each one
/// and bucketing it by which of [`state::SavePathOutcomes`]'s three counters moved.
///
/// Each path is read first and written back with its own current text and hash: a
/// real `write_file` call, submitted to the index unconditionally regardless of
/// whether the bytes changed (`AppState::write_file`'s own body confirms this), so
/// the save path is genuinely exercised without the benchmark vault growing a byte
/// on every run — a vault the next run cannot reproduce is worse than a synthetic
/// edit (test-engineer confirmed this reading: NFR-PRF-03 is "a single note save
/// reflected in the index", not a content diff).
///
/// # Errors
///
/// The list could not be read, or a single save in it returned an `Err` rather than
/// a degraded-but-successful outcome — a stale hash, a missing note, a non-Markdown
/// path. Those are harness bugs (a list built against a different vault snapshot, or
/// naming a file `--bench-save-list` was never meant to touch), not backpressure, and
/// the whole run aborts rather than silently reporting a shorter series than
/// `--bench-save-list` asked for.
fn run_save_benchmark(
    state: &AppState,
    list_path: &std::path::Path,
) -> Result<SaveBenchmarkResult, String> {
    // The benchmark's list of paths, a file of the harness, not of the vault.
    #[allow(clippy::disallowed_methods)]
    let list = std::fs::read_to_string(list_path)
        .map_err(|err| format!("--bench-save-list {}: {err}", list_path.display()))?;
    let paths: Vec<&str> = list
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();

    let before_all = state.save_path_outcomes();
    let mut submitted_ms = Vec::with_capacity(paths.len());
    let mut writer_refused_ms = Vec::new();
    let tagger = Tagger::new(state);
    let (mut checkpoint_overlap, mut checkpoint_kind, mut fts_merge, mut windows) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut flag_probe_failures = 0u64;
    let mut phases = SavePhaseSeries::default();
    // Task #207: the per-phase clock is armed here and nowhere else (report-only).
    serat_vault::save_phases::arm();

    for path in &paths {
        let before = state.save_path_outcomes();
        let read = state
            .read_file(ipc::ReadFileArgs {
                path: (*path).to_owned(),
            })
            .map_err(|err| {
                format!("--bench-save-list: reading {path} before saving it: {err:?}")
            })?;

        // Read outside the timed interval: a connection's worth of work between saves,
        // never inside one.
        let tag_before = tagger.before();
        serat_vault::save_phases::begin();
        let started = std::time::Instant::now();
        let written = state.write_file(ipc::WriteFileArgs {
            path: (*path).to_owned(),
            text: read.text,
            base_hash: Some(read.hash),
        });
        let ended = std::time::Instant::now();
        let elapsed_ms = ended.duration_since(started).as_secs_f64() * 1000.0;
        let parts = serat_vault::save_phases::hash_parts();
        let spent = serat_vault::save_phases::finish();
        written.map_err(|err| format!("--bench-save-list: saving {path}: {err:?}"))?;
        let (overlap, kind, merge, probe_failed) = tagger.after(&tag_before);

        let after = state.save_path_outcomes();
        if after.submitted > before.submitted {
            submitted_ms.push(elapsed_ms);
            checkpoint_overlap.push(overlap);
            checkpoint_kind.push(kind);
            fts_merge.push(merge);
            if let (Some(spent), Some(parts)) = (&spent, &parts) {
                phases.push(spent, elapsed_ms);
                phases.hash_parts.push(parts);
            }
            flag_probe_failures += u64::from(probe_failed);
            windows.push((started, ended));
        } else if after.writer_refused > before.writer_refused {
            writer_refused_ms.push(elapsed_ms);
        }
        // A handle_missing outcome leaves nothing to bucket beyond the write itself
        // -- its count is the delta computed below, on the same clock as the other
        // two, not a per-save timing series.
    }

    // A writer turn is logged when it ends, and the last save's Apply may still be
    // queued (the guard is taken only after the writer receives it), so a barrier first:
    // `flush` is answered after everything ahead of it. Then wait out the barrier's own
    // turn (bounded) before asking which windows a slow one overlapped.
    if tagger.health.is_some() {
        let _ = state.flush_index_for_bench();
    }
    let drain_by = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while tagger.health.as_ref().is_some_and(|h| h.work_in_flight())
        && std::time::Instant::now() < drain_by
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let slow_commit = windows
        .iter()
        .map(|&(from, to)| {
            tagger
                .health
                .as_ref()
                .is_some_and(|h| h.slow_turn_overlapping(from, to))
        })
        .collect();
    let stats = tagger.health.as_ref().map(|h| h.stats());
    let after_all = state.save_path_outcomes();
    Ok(SaveBenchmarkResult {
        checkpoint_overlap: if tagger.health.is_some() {
            checkpoint_overlap
        } else {
            Vec::new()
        },
        checkpoint_kind: if tagger.health.is_some() {
            checkpoint_kind
        } else {
            Vec::new()
        },
        // Kept when only the FTS probe could not open: every save then counts a probe
        // failure and reads as no merge, and the checkpoint and slow-commit tags stand.
        fts_merge: if tagger.health.is_some() {
            fts_merge
        } else {
            Vec::new()
        },
        slow_commit: if tagger.health.is_some() {
            slow_commit
        } else {
            Vec::new()
        },
        phases,
        flag_probe_failures,
        checkpointer_deferred_busy: stats.as_ref().map_or(0, |s| s.deferred_busy),
        checkpointer_runs: stats
            .as_ref()
            .map_or(0, |s| s.passive_runs + s.restart_runs),
        checkpointer_floor_skips: stats.as_ref().map_or(0, |s| s.floor_skips),
        attempted: paths.len(),
        submitted_ms,
        handle_missing: after_all.handle_missing - before_all.handle_missing,
        writer_refused: after_all.writer_refused - before_all.writer_refused,
        writer_refused_ms,
    })
}

/// The Tauri window theme for the stored setting; `None` follows the OS.
fn window_theme(theme: ipc::ThemeSetting) -> Option<tauri::Theme> {
    match theme {
        ipc::ThemeSetting::System => None,
        ipc::ThemeSetting::Light => Some(tauri::Theme::Light),
        ipc::ThemeSetting::Dark => Some(tauri::Theme::Dark),
    }
}

/// Set the native window theme. A failure is logged: the setting is already saved.
///
/// Linux, `system`: tao 0.35.3 turns `set_theme(None)` into "not dark"
/// (`event_loop.rs:959`), which would leave a dark desktop light until restart
/// (US-38). `set_theme(None)` also drops tao's cached theme, so `theme()` then asks
/// the desktop portal, and that answer is set explicitly. Later portal changes still
/// reach GTK. With no portal the answer is light.
///
/// What remains on Linux: the portal listener applies every desktop change to GTK
/// whatever the setting, so a forced theme is overridden when the desktop changes,
/// until the next `set_ui_theme` or restart.
pub(crate) fn apply_window_theme<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
    theme: ipc::ThemeSetting,
) {
    let set = |theme| {
        if let Err(err) = window.set_theme(theme) {
            eprintln!("serat: the window theme could not be set: {err}");
        }
    };
    set(window_theme(theme));
    #[cfg(target_os = "linux")]
    if theme == ipc::ThemeSetting::System {
        match window.theme() {
            Ok(desktop) => set(Some(desktop)),
            Err(err) => eprintln!("serat: the desktop theme could not be read: {err}"),
        }
    }
}

/// Build and run the application. Returns only when the window closes.
///
/// The order here is architecture §3.4's first row, and the order is the point:
///
/// 1. Load settings (main thread, cheap, cannot fail the start).
/// 2. Open the vault — which starts the index actor and the vault thread and returns
///    immediately, so both are running while the webview loads.
/// 3. Create the window and load the bundle.
///
/// Nothing in steps 1 to 3 is proportional to the size of the vault.
///
/// # Errors
///
/// Tauri's, or a start that was asked to be benchmarked and could not be.
pub fn run(startup: Arc<Startup>, boot: Boot) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let (state, settings_problem, settings_problems) = AppState::new(startup, boot);
    if let Some(problem) = settings_problem {
        eprintln!("serat: {problem}");
    }
    let state = Arc::new(state);
    state.startup.mark_state_ready();

    // `AppHandle::exit(code)` asks the event loop to stop; it does not decide what the
    // process returns, because `Builder::run` then returns `Ok(())` and `main` would
    // report success. The first benchmark run of this shell failed to produce a trace
    // and still exited 0, which for a budget job is the worst of both. The code the
    // benchmark thread wants is recorded here and returned below.
    let exit_code = Arc::new(AtomicI32::new(0));
    let setup_exit_code = Arc::clone(&exit_code);
    let window_state = Arc::clone(&state);
    let exit_state = Arc::clone(&state);

    tauri::Builder::default()
        // §9.3: opening an external link goes through the system opener, and
        // only on an explicit click (vue-frontend-dev's side). This crate's
        // job is registering the plugin and narrowing its capability grant
        // (capabilities/default.json) to exactly http/https/mailto -- task
        // #37 -- rather than the plugin's own wider `tel:`-including default.
        .plugin(opener_plugin())
        // #151: the native folder dialog, called from `choose_vault` only. No `dialog:*`
        // permission is granted to the webview (capabilities/default.json), so the
        // plugin's own commands are unreachable from it.
        .plugin(tauri_plugin_dialog::init())
        .manage(Arc::clone(&state))
        // The index is closed cleanly before the window is destroyed (architecture
        // 3.1.1 item 6): without it every session reads as unclean. The editor first
        // gets a bounded flush (`app://closing`, NFR-REL-01); the close checkpoints the
        // WAL; both run on a thread of its own and the window is destroyed when it is
        // done, so the webview thread waits for nothing. A second request while that
        // runs, or a vault switch racing it, waits for the same close and the window is
        // destroyed once (`on_close_requested`).
        .on_window_event(move |window, event| {
            if window.label() != MAIN_WINDOW_LABEL {
                return;
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let target = window.clone();
                let prevent = on_close_requested(&window_state, move || {
                    if let Err(err) = target.destroy() {
                        eprintln!("serat: the window could not be destroyed: {err}");
                    }
                });
                if prevent {
                    api.prevent_close();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::open_vault,
            commands::choose_vault,
            commands::read_file,
            commands::write_file,
            commands::index_status,
            commands::mark_first_paint,
            commands::mark_vault_usable,
            commands::refused_names,
            commands::create_folder,
            commands::get_ui_settings,
            commands::set_live_preview,
            commands::set_keybinding,
            commands::set_ui_theme,
            commands::gitignore_offer_status,
            commands::append_gitignore_entry,
            commands::decline_gitignore_offer,
            commands::search,
            commands::switcher_query,
            commands::backlinks,
            commands::query,
            commands::resolve_links,
            commands::note_anchors,
            commands::type_registry,
            commands::note_warnings,
            commands::open_tree,
            commands::mark_tree,
            commands::note_opened,
            commands::note_closed,
            commands::save_patch,
            commands::request_external_diff,
            commands::rebase_buffer,
            commands::flush_ack,
            commands::retry_index,
            commands::asset_info,
            commands::read_asset_range,
            commands::not_local_list,
            commands::unread_notes_list,
            commands::hydrate,
            commands::hydrate_cancel,
        ])
        // ADR-0017: the one read-only path vault bytes take into the webview.
        // Runs on the blocking pool (never the main thread, design goal 2); the
        // handler is asset::serve, which applies steps 1-10 in order.
        .register_asynchronous_uri_scheme_protocol(
            ipc::ASSET_SCHEME,
            |context, request, responder| {
                use tauri::Manager as _;
                let state = Arc::clone(&*context.app_handle().state::<Arc<AppState>>());
                tauri::async_runtime::spawn_blocking(move || {
                    let reply = state.serve_asset(nav_guard::Platform::current(), &request);
                    responder.respond(reply.into_http());
                });
            },
        )
        .setup(move |app| {
            state.startup.mark_runtime_ready();
            // Task #178: marks snapshot, rejected-paint lines and the web view runtime
            // version, only under the trace env (no thread otherwise).
            startup::start_trace_diagnostics(
                &state.startup,
                state.boot.trace.is_some(),
                std::env::var(startup::DEADLINE_ENV).ok().as_deref(),
                |line| eprintln!("{line}"),
                || tauri::webview_version().map_err(|err| err.to_string()),
            );
            let handle = app.handle().clone();

            // 1. Point index://status at the front end. Installed before the vault is
            //    opened, so the first transition the actor publishes is not lost.
            let emitter = handle.clone();
            state.events.install(move |status| {
                if let Err(err) = emitter.emit(INDEX_STATUS_EVENT, status) {
                    // Reported rather than swallowed: the one way this fails is an
                    // event name Tauri will not accept, and a silently undelivered
                    // status is indistinguishable from an index that never changed.
                    eprintln!("serat: {INDEX_STATUS_EVENT} could not be emitted: {err}");
                }
            });

            // 1b. And note://external-change: unthrottled, not ordered against command
            //     responses (ADR-0016 §2), so the front end's rules decide when to apply it.
            let external = handle.clone();
            state.events.install_external(move |change| {
                if let Err(err) = external.emit(ipc::EXTERNAL_CHANGE_EVENT, change) {
                    eprintln!(
                        "serat: {} could not be emitted: {err}",
                        ipc::EXTERNAL_CHANGE_EVENT
                    );
                }
            });

            // 1c. And tree://status: the tree stream gave up (goal 5: say so).
            let tree_status = handle.clone();
            state.events.install_tree_status(move |status| {
                if let Err(err) = tree_status.emit(ipc::TREE_STATUS_EVENT, status) {
                    eprintln!(
                        "serat: {} could not be emitted: {err}",
                        ipc::TREE_STATUS_EVENT
                    );
                }
            });

            // 1d. And index://changed: invalidation only, throttled to ten per second by
            //     the notifier before it reaches this sink.
            let changed = handle.clone();
            state.events.install_changed(move |event| {
                if let Err(err) = changed.emit(ipc::INDEX_CHANGED_EVENT, event) {
                    eprintln!(
                        "serat: {} could not be emitted: {err}",
                        ipc::INDEX_CHANGED_EVENT
                    );
                }
            });

            // 1f. And vault://hydrating: a download the user asked for, already paced.
            let hydrating = handle.clone();
            state.events.install_hydrating(move |progress| {
                if let Err(err) = hydrating.emit(ipc::HYDRATING_EVENT, progress) {
                    eprintln!(
                        "serat: {} could not be emitted: {err}",
                        ipc::HYDRATING_EVENT
                    );
                }
            });

            // 1e. And app://closing: the bounded flush before the vault closes, and its
            // withdrawal when a switch is refused.
            let closing = handle.clone();
            state.events.install_closing(move |event| {
                closing
                    .emit(ipc::APP_CLOSING_EVENT, event)
                    .inspect_err(|err| {
                        eprintln!(
                            "serat: {} could not be emitted: {err}",
                            ipc::APP_CLOSING_EVENT
                        );
                    })
                    .is_ok()
            });
            let cancelled = handle.clone();
            state.events.install_closing_cancelled(move |event| {
                if let Err(err) = cancelled.emit(ipc::APP_CLOSING_CANCELLED_EVENT, event) {
                    eprintln!(
                        "serat: {} could not be emitted: {err}",
                        ipc::APP_CLOSING_CANCELLED_EVENT
                    );
                }
            });

            // 2. Open the vault first. This spawns the index actor and the vault thread
            //    and returns; §3.4's "in parallel" column starts here, before the
            //    expensive part of the main thread's own row.
            let mut vault_root = None;
            let mut vault_id = None;
            // `--vault`, else the remembered vault if it still exists (task #151); neither
            // under a benchmark flag, and no vault is not an error.
            let launch_vault = state
                .boot
                .vault
                .clone()
                .or_else(|| state.launch_last_vault());
            if let Some(root) = launch_vault {
                match state.open_vault(OpenVaultArgs {
                    root: root.display().to_string(),
                }) {
                    Ok(opened) => {
                        vault_root = Some(opened.root);
                        vault_id = Some(opened.vault_id);
                    }
                    Err(err) => eprintln!("serat: {} could not be opened: {err:?}", root.display()),
                }
            }
            // 2b. `vault://opened` only for opens *after* launch: the window does not exist
            //     yet, `BootInfo::vault_id` carries the launch vault's id, so the sink
            //     goes in after the boot open (contract: not emitted for the launch vault).
            let opened = handle.clone();
            state.events.install_opened(move |event| {
                if let Err(err) = opened.emit(ipc::VAULT_OPENED_EVENT, event) {
                    eprintln!(
                        "serat: {} could not be emitted: {err}",
                        ipc::VAULT_OPENED_EVENT
                    );
                }
            });
            let note = state.note_to_open();

            // A benchmark run that cannot produce a number must fail cleanly and say
            // why. Deliberately not `return Err(...)` from `setup`: Tauri turns a setup
            // failure into a panic, and a budget job reading exit code 101 and a
            // backtrace learns nothing it can act on. Exit 2 with a sentence instead.
            //
            // A missing `--open` is not refused here (task #59, F-359): task #52 ruled
            // that cold start does not open a note, so t_usable is taken over an empty
            // buffer and that is exactly what NFR-PRF-01 measures. `note_to_open` still
            // declines the settings-file fallback under `--exit-after-ready` (F-169) —
            // that is what makes an absent `--open` safe to allow rather than something
            // silently answered from per-machine state.
            if state.boot.exit_after_ready && vault_root.is_none() {
                let refusal = format!(
                    "--vault {} could not be opened, so there is no cold start to measure",
                    state
                        .boot
                        .vault
                        .as_ref()
                        .map_or_else(|| "<none>".to_owned(), |v| v.display().to_string())
                );
                setup_exit_code.store(2, Ordering::SeqCst);
                exit_now(2, &refusal);
            }

            let boot_info = serde_json::to_string(&BootInfo {
                vault: vault_root,
                vault_id,
                open: note,
                exit_after_ready: state.boot.exit_after_ready,
                settings_problems,
            })?;

            // Our work on the main thread ends here; everything after it until the
            // window exists belongs to Tauri and the platform webview.
            state.startup.mark_setup_done();

            // 3. Then the window.
            let geometry = settings_geometry();
            // §9.3 / task #37: read once, here, rather than inside the closure
            // below -- `is_app_navigation_target` stays a pure function over
            // its arguments, and `debug_assertions` is a property of this
            // build regardless of what ships in the config (see that
            // function's doc comment).
            let dev_server_origin = app.config().build.dev_url.clone();
            let trace_build = state.boot.trace.is_some();
            let data_folder = trace_build
                .then(|| std::env::var("WEBVIEW2_USER_DATA_FOLDER").ok())
                .flatten();
            if trace_build {
                eprintln!(
                    "{}",
                    startup::window_build_line(
                        "entering",
                        state.startup.elapsed_ms(),
                        data_folder.as_deref()
                    )
                );
            }
            let mut builder = WebviewWindowBuilder::new(
                app,
                MAIN_WINDOW_LABEL,
                WebviewUrl::App("index.html".into()),
            )
            .title("Serat")
            // ADR-0017: pinned, not defaulted. On Windows the app origin is
            // `http://tauri.localhost` and the asset page URL is
            // `http://serat-asset.localhost`; `app_origin()` and the CSP hard-code
            // `http://`, so the `https` form must never be selected.
            .use_https_scheme(false)
            .inner_size(geometry.0, geometry.1)
            // NFR-USE-03: `[ui] theme` from the loaded settings (not
            // `settings_geometry`, which is deliberately the default), so the native
            // frame and the first frame's media query match. `None` follows the OS.
            // WebKitGTK: tao 0.35.3 ignores this builder value on Linux (it sets
            // GTK's prefer-dark from the desktop portal at creation), so a forced
            // theme is applied again just after `build`.
            .theme(window_theme(state.ui_theme()))
            .initialization_script(format!("window.__SERAT_BOOT__ = {boot_info};"))
            // T-09, ADR-0017's correction (task #36): the only control
            // keeping a top-level navigation off the app's own origin --
            // including a `serat-asset://…` document, which Tauri
            // classifies as local and would otherwise reach every
            // command granted to `main` (nav_guard's doc comment).
            .on_navigation(move |url| {
                nav_guard::is_app_navigation_target(
                    url,
                    dev_server_origin.as_ref(),
                    nav_guard::Platform::current(),
                )
            })
            // §9.3: "window.open and new-window requests are refused the
            // same way." One window in P1; nothing opens a second one.
            .on_new_window(|_url, _features| tauri::webview::NewWindowResponse::Deny)
            // A browser-native download writes outside the vault, outside
            // write_atomic, outside every containment check serat-vault
            // owns (design goal 1, T-07). Nothing in P1 wants one.
            .on_download(|_webview, event| {
                !matches!(event, tauri::webview::DownloadEvent::Requested { .. })
            });
            // Task #219: only a traced start watches the files being served, and it
            // only reads which one.
            if trace_build {
                let startup = Arc::clone(&state.startup);
                builder = builder.on_web_resource_request(move |request, _response| {
                    if is_entry_script(request.uri().path()) {
                        startup.mark_entry_served();
                    }
                });
            }
            let window = builder.build()?;
            if trace_build {
                eprintln!(
                    "{}",
                    startup::window_build_line(
                        "returned",
                        state.startup.elapsed_ms(),
                        data_folder.as_deref()
                    )
                );
            }

            // Linux only, see `.theme` above. Best effort: the setting is app-wide
            // GTK `prefer-dark`, whether WebKitGTK's `prefers-color-scheme` follows
            // it is unverified, and a desktop portal change overrides it. Nothing is
            // called for `system`: tao has already taken the portal's theme.
            #[cfg(target_os = "linux")]
            {
                let theme = state.ui_theme();
                if theme != ipc::ThemeSetting::System {
                    apply_window_theme(&window, theme);
                }
            }

            // Task #37, release builds only: the native right-click menu offers
            // "Open Link", "View Frame Source" and similar actions that exist
            // outside every guard above -- a user picking "Open Link in New
            // Window" from it would reach exactly the window on_new_window just
            // refused, by a path this crate never sees. Left enabled in debug
            // builds because it is how a developer reaches "Inspect Element"
            // without a keybinding. Linux/WebKitGTK only today: WebView2's
            // equivalent is `ICoreWebView2Settings::put_AreDefaultContextMenusEnabled`
            // through unsafe COM calls, and WKWebView has no settings-level
            // equivalent at all (it needs an NSView/WKUIDelegate override) --
            // both are real, separate pieces of platform-specific work, named
            // rather than silently left undone (task #37's report to the lead).
            #[cfg(any(
                target_os = "linux",
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "netbsd",
                target_os = "openbsd"
            ))]
            if !cfg!(debug_assertions) {
                nav_guard::disable_default_context_menu(&window);
            }
            // `window` is read on Linux/BSD only, above; elsewhere consume it.
            #[cfg(not(any(
                target_os = "linux",
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "netbsd",
                target_os = "openbsd"
            )))]
            let _ = window;

            // Diagnostic only, and emphatically not "window visible": see
            // crate::startup for why the two are separate values.
            state.startup.mark_window_created();

            if state.boot.exit_after_ready {
                spawn_benchmark_exit(&state, &handle, Arc::clone(&setup_exit_code));
            }

            Ok(())
        })
        .build(tauri::generate_context!())?
        .run(move |_app, event| {
            // Whatever ended the event loop, the index is closed (idempotent).
            if matches!(event, tauri::RunEvent::Exit) {
                close_with_deadline(&exit_state, EXIT_CLOSE_DEADLINE);
            }
        });

    Ok(match exit_code.load(Ordering::SeqCst) {
        0 => ExitCode::SUCCESS,
        code => ExitCode::from(u8::try_from(code).unwrap_or(1)),
    })
}

/// A window close was requested: run the bounded flush and the vault close on a thread
/// of its own, then `destroy` the window, exactly once however many requests (or racing
/// vault switches) there were. Returns whether the caller must `prevent_close` (the
/// thread will close the window itself); `false` (no thread could be had) leaves the
/// close to proceed, with `RunEvent::Exit` closing the index. Whether there is a vault
/// to close is decided on the thread, under `opening`: a request during a switch, or a
/// second one, blocks there and then finds nothing left to do (an immediate close).
pub(crate) fn on_close_requested(
    state: &Arc<AppState>,
    destroy: impl FnOnce() + Send + 'static,
) -> bool {
    let state = Arc::clone(state);
    std::thread::Builder::new()
        .name("serat-close".to_owned())
        .spawn(move || {
            {
                // Whoever holds `opening` runs the whole flush and close; a vault switch
                // in progress finishes first (lock order: `opening`, then the close wait).
                let _opening = state.lock_opening();
                state.close_after_flush(&_opening, state.flush_deadline());
                state.mark_closed_for_exit();
            }
            if state.claim_window_destroy() {
                destroy();
            }
        })
        .is_ok()
}

/// The opener plugin without the script it injects by default (task #440; FR-EDT-02,
/// NFR-SEC-01; T-01, T-02). That script opens an anchor on Ctrl or Shift+click, or with
/// `target=_blank`, past the front end's own checks of the URL.
fn opener_plugin<R: tauri::Runtime>() -> impl tauri::plugin::Plugin<R> {
    tauri_plugin_opener::Builder::new()
        .open_js_links_on_click(false)
        .build()
}

/// The longest `RunEvent::Exit` (on the main thread) waits for the vault to close. Past
/// it the process exits with the vault unclosed: the clean-close marker is then unset
/// and the next open compares mtimes, which it does anyway.
const EXIT_CLOSE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(8);

/// Close the open vault on a thread of its own and wait for it, but not for ever: the
/// close joins the vault thread and drains the index writer, either of which could be
/// slow behind a very large catch-up, and the main thread must not hang at exit.
fn close_with_deadline(state: &Arc<AppState>, deadline: std::time::Duration) {
    let (done, finished) = std::sync::mpsc::channel();
    let closing = Arc::clone(state);
    let spawned = std::thread::Builder::new()
        .name("serat-exit-close".to_owned())
        .spawn(move || {
            // Under `opening`: an exit during a vault switch waits for the switch, so the
            // vault it installs is the one closed (architecture 3.1.1 item 8).
            let _opening = closing.lock_opening();
            closing.close_vault();
            closing.mark_closed_for_exit();
            let _ = done.send(());
        });
    match spawned {
        Ok(_) => {
            if finished.recv_timeout(deadline).is_err() {
                eprintln!("serat: the vault did not close within {deadline:?}; exiting anyway");
            }
        }
        Err(_) => state.close_vault(),
    }
}

/// Window size, from the settings file's defaults.
///
/// Read through `Settings::default()` rather than through the loaded settings because
/// the loaded value is behind a mutex the setup closure does not hold; P0 does not
/// restore geometry, and the field exists so that P1 has somewhere to put it.
fn settings_geometry() -> (f64, f64) {
    let window = settings::WindowSettings::default();
    (window.width, window.height)
}

/// Whether a served file is the front end's entry script, whose delivery is the trace's
/// `entry_served` point (task #219, architecture §3.4).
fn is_entry_script(path: &str) -> bool {
    path == "/boot.js"
}

/// Wait for the vault-usable mark, write the trace, and exit.
///
/// On its own thread: the main thread is running the event loop, and a benchmark run
/// that blocked it would be measuring the harness.
fn spawn_benchmark_exit(
    state: &Arc<AppState>,
    handle: &tauri::AppHandle,
    exit_code: Arc<AtomicI32>,
) {
    // The whole state, not just `startup` (task #111): `save_path_outcomes()` is a
    // method on `AppState`, and this is the one place in the process that reads it on
    // the way out, so a harness driving real `write_file` calls before this thread's
    // wait resolves gets a snapshot of what they did, not the zero every prior benchmark
    // run reported (F-391 -- the counters existed and nothing external could read them).
    let state = Arc::clone(state);
    let startup = Arc::clone(&state.startup);
    let trace_path = state.boot.trace.clone();
    let timeout = state.boot.ready_timeout;
    let wait_for_walk = state.boot.exit_after_walk;
    let save_list = state.boot.bench_save_list.clone();
    let handle = handle.clone();

    std::thread::Builder::new()
        .name("serat-benchmark-exit".to_owned())
        .spawn(move || {
            // Usable AND the buffer mark: `trace()` needs both, and after a frame-gate
            // retry the paint is the last term of usable, so usable alone returns a
            // round trip before `mark_vault_usable` lands (task #192).
            let waited = std::time::Instant::now();
            let arrived = startup.wait_for_trace_terms(timeout);
            if wait_for_walk && arrived {
                // The one walk at open (ADR-0015 section 2) is started by the
                // application itself after the first paint and the watcher, and stands
                // in for the tree's when nobody has opened one; the benchmark no longer
                // opens a stream, so it measures the product's own trigger.
                // FR-VLT-01's quantity, not NFR-PRF-01's: with no index the file tree
                // comes from the walk, so walk completion is when a tree could first
                // render (F-151). Only reached under --exit-after-walk; the ordinary
                // benchmark run exits at "usable" and leaves this mark absent, which is
                // correct for the budget it measures.
                startup.wait_for_walk_complete(timeout);
            }

            // Task #111: driven after the vault is usable, so the index actor and
            // writer are running, and before the trace is written, so the save
            // numbers ride the same line rather than a second report. A run with no
            // --bench-save-list attempted zero saves, reported as that rather than
            // omitted (BenchmarkExitReport's own doc).
            let save_result = if arrived {
                match &save_list {
                    Some(list_path) => run_save_benchmark(&state, list_path),
                    None => Ok(SaveBenchmarkResult::default()),
                }
            } else {
                Ok(SaveBenchmarkResult::default())
            };

            // Task #219: asked here, off the main thread and after every mark.
            startup.set_webview_version(tauri::webview_version().ok());
            let code = match save_result {
                Err(problem) => {
                    eprintln!("serat: {problem}");
                    2
                }
                Ok(save) => match startup.trace() {
                    Ok(trace) => {
                        let report = BenchmarkExitReport {
                            trace: &trace,
                            save_path_outcomes: state.save_path_outcomes(),
                            save_attempted: save.attempted,
                            save_submitted_ms: save.submitted_ms,
                            save_handle_missing: save.handle_missing,
                            save_writer_refused: save.writer_refused,
                            save_writer_refused_ms: save.writer_refused_ms,
                            save_checkpoint_overlap: save.checkpoint_overlap,
                            save_checkpoint_kind: save.checkpoint_kind,
                            save_fts_merge: save.fts_merge,
                            save_slow_commit: save.slow_commit,
                            save_phases: save.phases,
                            save_flag_probe_failures: save.flag_probe_failures,
                            save_checkpointer_deferred_busy: save.checkpointer_deferred_busy,
                            save_checkpointer_runs: save.checkpointer_runs,
                            save_checkpointer_floor_skips: save.checkpointer_floor_skips,
                        };
                        match write_trace(&report, trace_path.as_deref()) {
                            Ok(()) => 0,
                            Err(err) => {
                                eprintln!("serat: the startup trace could not be written: {err}");
                                2
                            }
                        }
                    }
                    Err(incomplete) => {
                        // The guard that makes a blank window a failure rather than a
                        // fast number. There is no fallback mark to fall back to.
                        eprintln!(
                            "serat: no startup trace after {:.0} ms of waiting (limit {timeout:?}; {}): {incomplete}",
                            waited.elapsed().as_secs_f64() * 1000.0,
                            if arrived { "terms present" } else { "timed out" }
                        );
                        2
                    }
                },
            };
            // The index is closed after the last save this run submitted and before the
            // process ends; `exit_now` bypasses `RunEvent::Exit`.
            state.close_vault();
            exit_code.store(code, Ordering::SeqCst);
            if code == 0 {
                handle.exit(0);
            } else {
                exit_now(code, "");
            }
        })
        .expect("spawning the benchmark exit thread");
}

/// End the process with `code`, having said why.
///
/// `AppHandle::exit(code)` asks the runtime to stop, and the code does not survive:
/// measured, a shell that refused a benchmark run with `handle.exit(2)` still exited 0,
/// which for a budget job is the worst of both — it reads as a passing run with no
/// trace file. This path is only reached when the process is ending anyway, and it is
/// only reached under `--exit-after-ready`; a user's session never takes it.
///
/// Both streams are flushed first, because the message is the only thing the job has.
fn exit_now(code: i32, message: &str) -> ! {
    use std::io::Write as _;

    if !message.is_empty() {
        eprintln!("serat: {message}");
    }
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    std::process::exit(code);
}

/// One line of JSON to the trace file, or to stdout if there is none.
///
/// Generic rather than `&startup::Trace` specifically (task #111) so
/// [`BenchmarkExitReport`] — the trace plus [`state::SavePathOutcomes`] — can go
/// through the same one-line-of-JSON, same env-var-named-file channel, rather than a
/// second output mechanism next to it. `Trace::to_line` used to own this; the two are
/// now the same call, `serde_json::to_string`, so there is nothing left for a
/// `Trace`-specific method to do that this function does not already do generically.
fn write_trace<T: Serialize>(value: &T, path: Option<&std::path::Path>) -> std::io::Result<()> {
    let line =
        serde_json::to_string(value).map_err(|err| std::io::Error::other(err.to_string()))?;
    match path {
        Some(path) => {
            if let Some(parent) = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, format!("{line}\n"))
        }
        None => {
            println!("{line}");
            Ok(())
        }
    }
}

/// The webview bundle this build serves, for anyone wondering which front end a
/// measurement was taken against.
///
/// P0's is the placeholder in `crates/serat-app/webview/`, not vue-frontend-dev's
/// application: task S2 replaces it. A cold-start number taken now is the shell's, and
/// S2 will move it.
///
/// Reads `tauri.conf.json`'s `build.frontendDist` rather than repeating `"webview"` as
/// a second literal (F-378): that field and this function used to name the same
/// directory independently, so a build could repoint one, keep serving the bundle the
/// other still points at, and every guard that only reads this function — including
/// [`tests::the_placeholder_bundle_exists_and_carries_the_two_marks`] — would keep
/// passing against a file the application no longer serves. There is now exactly one
/// place `"webview"` is written down.
///
/// # Panics
///
/// If `tauri.conf.json` fails to parse or does not set `build.frontendDist` to a
/// string. Both are checked into the repository and read by `tauri-build` at compile
/// time too, so either failure means the crate cannot build correctly regardless of
/// this function, and panicking here is louder than a wrong path silently substituted.
#[must_use]
pub fn webview_bundle() -> PathBuf {
    /// The config `tauri-build` also reads at compile time (`build.rs`) — one file,
    /// read twice for two different purposes, rather than one fact written twice.
    const CONF: &str = include_str!("../tauri.conf.json");

    let parsed: serde_json::Value =
        serde_json::from_str(CONF).expect("tauri.conf.json must be valid JSON");
    let frontend_dist = parsed["build"]["frontendDist"]
        .as_str()
        .expect("tauri.conf.json must set build.frontendDist to a string path");
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(frontend_dist)
}

#[cfg(test)]
mod tests {
    /// TC-247: only `boot.js` is stamped, and the name is the bundle's own.
    #[test]
    fn only_the_entry_script_is_the_entry_served_point() {
        assert!(is_entry_script("/boot.js"));
        for other in [
            "/",
            "/index.html",
            "/shell.css",
            "/assets/boot.js",
            "/boot.js.map",
        ] {
            assert!(!is_entry_script(other), "{other}");
        }
        assert!(webview_bundle().join("boot.js").is_file());
    }

    use super::*;
    use crate::ipc::PaintPoints;

    /// Task #440: the webview gets no click handler from the opener plugin. Not on Windows:
    /// building a plugin for `Wry` links the window runtime into this test binary, which
    /// then fails to start there (`STATUS_ENTRYPOINT_NOT_FOUND`, F-345, ADR-0012; see
    /// `tests/acl_behaviour.rs`). The next test holds the registration on every system.
    #[cfg(not(windows))]
    #[test]
    fn the_opener_plugin_injects_no_script() {
        use tauri::plugin::Plugin;
        let ours = opener_plugin::<tauri::Wry>();
        assert_eq!(ours.name(), "opener");
        assert!(ours.initialization_script().is_none());
        assert!(ours.initialization_script_2().is_none());
        // The plugin's own default does inject one, so the check above can see it.
        let theirs = tauri_plugin_opener::init::<tauri::Wry>();
        assert!(theirs.initialization_script().is_some());
    }

    /// Task #440: ours, built with its click handler off, is the only opener plugin the
    /// application registers. Reads the source, so it runs on every system.
    #[test]
    fn the_only_opener_plugin_registered_is_the_one_without_its_script() {
        // A precaution only: .gitattributes sets eol=lf, so a checkout has no CRLF.
        let source = include_str!("lib.rs").replace('\r', "");
        let (product, _) = source
            .split_once("\n#[cfg(test)]\nmod tests {")
            .expect("the tests module");
        // Code only: a comment neither registers a plugin nor turns its script off.
        let product: String = product
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .map(|line| format!("{line}\n"))
            .collect();
        assert_eq!(product.matches("tauri_plugin_opener::").count(), 1);
        assert!(product.contains(".plugin(opener_plugin())"));
        assert!(product.contains(".open_js_links_on_click(false)"));
    }

    #[test]
    fn the_event_name_is_the_one_the_contract_declares() {
        // contracts/ipc.rs asks tauri-app-dev to confirm the permitted character set
        // against Tauri v2 and to tell the architect if `://` is not usable. It is:
        // Tauri v2 admits alphanumerics, `-`, `/`, `:` and `_` in an event name, and
        // the running shell emits this name. If a Tauri upgrade ever narrows that,
        // `run`'s emit closure prints the rejection rather than swallowing it.
        assert_eq!(INDEX_STATUS_EVENT, "index://status");
        assert!(
            INDEX_STATUS_EVENT
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '/' | ':' | '_')),
            "{INDEX_STATUS_EVENT} uses a character Tauri v2 does not permit in an event name"
        );
    }

    #[test]
    fn the_placeholder_bundle_exists_and_carries_the_two_marks() {
        // A Tauri application with no frontend assets builds and then serves a blank
        // page, and the paint mark would never arrive. Assert the bundle is there and
        // that it still calls both marks — deleting either from the page is exactly how
        // a green cold-start job would start measuring nothing.
        //
        // F-395: this crate no longer owns verifying *how* the paint mark is taken.
        // `crates/serat-app/webview/` becomes task #98's Vite build output, and #108
        // puts the mechanism guard in `app/src/startup.test.ts`, against the source
        // that actually produces the bundle rather than a copy this crate could only
        // watch go stale the next `npm run build`. An earlier version of this test
        // asserted the mechanism itself (F-377/F-392's fix) directly against
        // `boot.js`; that assertion belongs beside the source now, not beside a
        // generated artefact, so it moved rather than being duplicated. What stays
        // here is the same shallow check this test has always done: the bundle
        // exists and still names both marks. `Startup::mark_first_paint`'s rejection
        // of non-finite/non-positive evidence (`startup::tests::f_377_mutation_a_shape_*`,
        // `f_377_mutation_b_shape_*`) is the load-bearing, Rust-side half of F-377's
        // fix and lives in this crate regardless of which front end calls it.
        //
        // Counted rather than merely present (#125, F-481, F-504). F-392 shipped a
        // call-site *count*; the comment above once said it "moved rather than being
        // duplicated" and named no destination, because there was none -- it was
        // dropped. F-504 then reproduced what the absence costs, against a real
        // WebView2 window rather than in prediction: a second `mark_first_paint` call
        // carrying fabricated but plausible evidence survived, exit 0, with
        // `paint_evidence_ms: 1.0` written verbatim into the audit field while the
        // honest call was silently no-opped by `mark_first_paint`'s first-wins rule.
        // "Is the good call there" and "is only the good call there" are different
        // questions, and a positive-only assertion cannot see what was added beside
        // it (F-392's own words, restored here as an assertion).
        //
        // Two things this does NOT do, stated because the defect is wider than the
        // vector this closes and a comment that implied otherwise would be the more
        // expensive error:
        //
        //   * It does not let the guard tell fabricated evidence from real. One call
        //     carrying plausible-positive values is still accepted on its own say-so
        //     (F-482, F-504), and where the resulting number lands is a property of
        //     where the call site sits, not of this check. That is ADR-0014's table
        //     to settle, not this test's.
        //   * It does not catch a second call routed through the bundle's existing
        //     `markFirstPaint` wrapper instead of a fresh literal -- that leaves the
        //     command name at one occurrence. The complementary source-side check
        //     belongs beside `app/src/` and is vue-frontend-dev's.
        //
        // What it does catch is the shape F-392 named and the shape F-504 used:
        // another literal invocation of the command in the shipped bundle, including
        // one hand-edited into it -- which F-478 records as the place a weakening
        // would hide, since nobody reads a minified bundle in a diff.
        let index = webview_bundle().join("index.html");
        assert!(index.is_file(), "{} is missing", index.display());
        let boot = webview_bundle().join("boot.js");
        let script = std::fs::read_to_string(&boot).expect("boot.js");
        for command in ["mark_first_paint", "mark_vault_usable"] {
            let occurrences = script.matches(command).count();
            assert_eq!(
                occurrences, 1,
                "boot.js names {command} {occurrences} times; exactly one is the \
                 guarantee. Zero means the page stopped taking the mark and a \
                 green cold-start job would measure nothing; more than one \
                 means a second call site can take the mark first and no-op \
                 the honest one (F-392, F-481, F-504). If you added the \
                 second site deliberately -- a retry path, say -- raising \
                 this count is not the fix, and it is not a tie to break \
                 either: with two sites, first-wins makes window_visible \
                 name whichever site executed earlier, which is code \
                 ordering rather than painting. A second site changes what \
                 S_shell measures. ADR-0014's table decides which \
                 interval the term names, and that decision has to precede \
                 the site"
            );
        }
    }

    /// Selectors whose rules may declare `content` or an image function. **None
    /// qualify today**, and that is the point: this is an allowlist like the markup
    /// half, so widening it is a decision for ADR-0014's table.
    const PAINT_ALLOWED_SELECTORS: [&str; 0] = [];

    /// Image-bearing CSS functions. `url(` covers `background`, `@font-face` and
    /// `@import`; the others reach an image without it.
    const IMAGE_FUNCTIONS: [&str; 4] = ["url(", "image-set(", "cross-fade(", "element("];

    /// The first way `css` could paint contentful pixels before `boot.js` runs, or
    /// `None`. **An allowlist, not a bounded reach**: any `content` property and any
    /// image function anywhere in the sheet is refused unless the innermost selector is
    /// in [`PAINT_ALLOWED_SELECTORS`]. The earlier form tried to decide which selectors
    /// reach an element that exists before scripts (`html`, `body`, `#app`) and missed
    /// `:root`, type selectors that match the mount point (`div:before`), rules nested
    /// in `@media`, and `image-set()`; each is a route to a contentful paint, and
    /// enumerating the reaching selectors is the same decay `declares_content_property`
    /// exists to avoid.
    fn stylesheet_paint_violation(css: &str) -> Option<String> {
        for rule in css.split('}') {
            // The innermost selector: `@media(...){body:after{content:"x"` splits at
            // the LAST `{`, so a nested rule is judged by its own selector.
            let Some((before, declarations)) = rule.rsplit_once('{') else {
                // No block: a bare at-rule such as `@import url(x.css);`.
                let lower = rule.to_ascii_lowercase();
                if let Some(f) = IMAGE_FUNCTIONS.iter().find(|f| lower.contains(*f)) {
                    return Some(format!("a bare at-rule uses `{f}`: {}", rule.trim()));
                }
                continue;
            };
            let selector = before.rsplit(['{', ';']).next().unwrap_or(before).trim();
            if PAINT_ALLOWED_SELECTORS.contains(&selector) {
                continue;
            }
            if declares_content_property(&format!("{{{declarations}")) {
                return Some(format!(
                    "`{selector}` declares CSS generated content. Anything in the sheet \
                     applies before `boot.js` runs, so this can paint before Vue mounts and \
                     `first-contentful-paint` would measure it rather than our content \
                     (#128, F-396(b)). `content: none` and `content: normal` are inert and \
                     are refused too: permitting them is a widening decision for \
                     ADR-0014's table."
                ));
            }
            let lower = declarations.to_ascii_lowercase();
            if selector.eq_ignore_ascii_case("@font-face") {
                if let Some(why) = font_face_violation(&lower) {
                    return Some(why);
                }
                continue;
            }
            if let Some(f) = IMAGE_FUNCTIONS.iter().find(|f| lower.contains(*f)) {
                return Some(format!(
                    "`{selector}` uses `{f}`. An image is contentful paint, unlike a \
                     background *colour*, so it would make `first-contentful-paint` measure \
                     the image rather than our content (#128, F-396(b))."
                ));
            }
        }
        None
    }

    /// The `@font-face` exception (#162). A font resource is not contentful paint: the
    /// declaration paints nothing, it only changes the face of text the markup half
    /// already guarantees is absent before boot. Kept narrow: only a `src` descriptor
    /// may carry `url(`, and only with a bundled relative path such as `./assets/x.woff2`
    /// (remote, `data:`, absolute and protocol-relative sources are refused, NFR-SEC-01); any
    /// other image function, or `url(` in any other descriptor, is still refused.
    /// `declarations` is lower-cased by the caller.
    fn font_face_violation(declarations: &str) -> Option<String> {
        for decl in declarations.split(';') {
            let (prop, value) = decl.split_once(':').unwrap_or(("", decl));
            let prop = prop.trim();
            if let Some(f) = IMAGE_FUNCTIONS
                .iter()
                .filter(|f| **f != "url(")
                .find(|f| value.contains(*f))
            {
                return Some(format!("`@font-face` `{prop}` uses `{f}`."));
            }
            for (i, _) in value.match_indices("url(") {
                if prop != "src" {
                    return Some(format!(
                        "`@font-face` descriptor `{prop}` uses `url(`; only `src` may."
                    ));
                }
                let arg = value[i + 4..].split(')').next().unwrap_or("");
                let arg = arg.trim().trim_matches(['"', '\'']);
                let relative = !arg.is_empty()
                    && !arg.contains(':')
                    && !arg.starts_with(['/', '\\'])
                    && !arg.contains("..");
                if !relative {
                    return Some(format!(
                        "`@font-face` `src` loads `{arg}`; only a bundled relative \
                         path (no scheme, no leading slash, no `..`) or `local()` is allowed (NFR-SEC-01)."
                    ));
                }
            }
        }
        None
    }

    /// Does `declarations` declare `content` as a **property**?
    ///
    /// code-reviewer's matcher, and the reason it is theirs: anchoring on start, `;`,
    /// `{` or whitespace excludes `justify-content`, `align-content` and
    /// `place-content` **without enumerating them**, so it does not decay as CSS gains
    /// further `*-content` properties. A naive `content:` substring search returns 1
    /// against the shipped file today and this returns 0 -- the trap has caught three
    /// of us independently, which is why it is a named function and not an inline
    /// pattern.
    fn declares_content_property(declarations: &str) -> bool {
        declarations.match_indices("content").any(|(i, _)| {
            let anchored = declarations[..i]
                .chars()
                .next_back()
                .is_none_or(|c| c == '{' || c == ';' || c.is_whitespace());
            anchored
                && declarations[i + "content".len()..]
                    .trim_start()
                    .starts_with(':')
        })
    }

    #[test]
    fn the_shipped_page_body_is_exactly_the_mount_point() {
        // #128, first half. F-505 is why this family has exactly one workable member:
        // nothing observable at `mark_first_paint` can discriminate a fabricated call
        // from an honest one, because everything there is caller-supplied and the one
        // thing that is not is still caller-*determined* -- the host stamps the arrival
        // and the caller chooses when to arrive (F-507). This check is the exception
        // because it is resolved **without observing the call at all**.
        //
        // SCOPE, in architect's words rather than paraphrased: this check does nothing
        // about F-504 -- a fabricated call never consults the real paint entry, so no
        // property of `index.html` can affect it. What it defends is F-396(b): that
        // `first-contentful-paint`, *when honestly reported*, is measuring our content
        // rather than a skeleton that painted before Vue mounted.
        //
        // NOT THE WHOLE PROPERTY, and this comment must not imply otherwise. "Renders
        // nothing before scripts run" is not statically decidable. What is bounded is
        // the set of ways a *contentful* paint can happen: text nodes, image-bearing
        // elements, background images, and CSS generated content. This half covers the
        // first two; `the_shipped_stylesheet_cannot_paint_before_scripts_run` covers
        // the other two, and neither is the guarantee alone (F-510).
        //
        // THE FORM IS AN ALLOWLIST, deliberately stricter than the property, so that
        // widening it is a decision somebody takes rather than a line somebody adds --
        // ADR-0012's five-command grant is the model (F-509). The body's inner HTML
        // must be *exactly* the mount point. There is no clause for `<script>`:
        // architect had written one and code-reviewer found the body has none, because
        // Vite emits the module script into `<head>`, so permitting it would be looser
        // than the artefact for no benefit. Verified by parsing rather than grepping --
        // one script in `<head>`, zero in `<body>`.
        //
        // The known cost, chosen rather than discovered: a legitimate `<noscript>`, or
        // a Vite change injecting a preload into the body, goes red with nothing wrong.
        // That is the intended behaviour -- red sends someone to the table.
        //
        // THE BUILT COPY, not `app/index.html`. `frontendDist` is `"webview"` with no
        // `beforeBuildCommand`, so this is the file compiled into `serat.exe` and the
        // source is one the binary never opens (F-470). They also differ *legitimately*
        // -- the source carries the module script in its body and this does not -- so a
        // source-side check would have to model Vite's transform to know which
        // differences are real.
        //
        // A source-side twin is a **convenience, not the other half of an F-510 pair**,
        // and the distinction is architect's correction to their own ruling. F-510's
        // two call-site checks caught genuinely *different* attacks, each invisible to
        // the other. This is not that shape: if the source gains a skeleton and nobody
        // rebuilds, the shipped artefact is still contentless and the property still
        // holds, because the binary embeds the built copy. So a source-side check
        // catches the same markup **earlier**, not additionally, and its whole value is
        // the length of the feedback loop. The real second half is
        // `the_shipped_stylesheet_cannot_paint_before_scripts_run`, which closes a
        // route this check structurally cannot see.
        let index = webview_bundle().join("index.html");
        let html = std::fs::read_to_string(&index).expect("index.html");
        let open = html
            .find("<body")
            .and_then(|at| html[at..].find('>').map(|off| at + off + 1))
            .expect("index.html has no <body>");
        let close = html.find("</body>").expect("index.html has no </body>");

        assert_eq!(
            html[open..close].trim(),
            "<div id=\"app\"></div>",
            "the shipped page body is not exactly the mount point. It may contain \
             `<div id=\"app\"></div>` and nothing else -- no text, no elements, not \
             even a comment (#128, ADR-0014). Anything else here can produce a \
             contentful paint before Vue mounts, which would make \
             `first-contentful-paint` measure a skeleton rather than our content and \
             silently degrade the paint guard to F-377's mutation B (F-396(b), \
             F-482). The mount point must also stay *empty*: \
             `<div id=\"app\">Loading...</div>` fails this and is meant to. If the \
             addition is deliberate, widening this allowlist is a decision for \
             ADR-0014's table, not a line to change here."
        );
    }

    #[test]
    fn the_shipped_stylesheet_cannot_paint_before_scripts_run() {
        // #128, second half, and it is the half that would never have been observed
        // failing: `shell.css` has no generated content today, so this lands green.
        // Fifteen guards-that-cannot-fail are on record and four were found in one day,
        // which is why its acceptance criterion is a mutation of its own --
        // `body::after{content:"x"}`, built, run, red required.
        //
        // WHY IT IS NEEDED AT ALL, which is code-reviewer's contribution and neither
        // architect nor I had it: the stylesheet is a `<link>` in `<head>` and the
        // bundle is a **module** script, therefore deferred -- **so the stylesheet
        // applies before `boot.js` executes**. A `body::before{content:"Loading..."}`
        // paints contentful text before Vue mounts with the body still exactly the
        // mount point, so the markup half alone cannot see it. That is the cheapest
        // remaining route and the one a designer takes innocently.
        //
        // AN ALLOWLIST, like the markup half (see `stylesheet_paint_violation`): the
        // stylesheet applies before scripts, so any `content` property or image
        // function anywhere in it is refused. An earlier bounded-reach form ("only
        // html, body, #app") missed four routes and was replaced.
        //
        // ONE EXCEPTION (#162): `url(` in the `src` of an `@font-face` pointing at a
        // bundled relative file such as `./assets/x.woff2`. A font resource is neither generated content nor
        // an image; the rule paints nothing and only changes the face of text that the
        // markup half guarantees is absent before boot. `content` there, remote or
        // `data:` sources, and `url(` in any other descriptor are still refused.
        //
        // A background *colour* is First Paint, not First *Contentful* Paint, so
        // `body{background:var(--paper)}` is correctly ignored: this looks for `url(`,
        // not for `background`. That distinction corrected architect's own
        // justification for the allowlist -- two of the three examples it cited as
        // undecidable were First Paint -- and a check written against *any styling*
        // would have been wrong rather than merely strict.
        let sheet = webview_bundle().join("shell.css");
        let css = std::fs::read_to_string(&sheet).expect("shell.css");

        if let Some(why) = stylesheet_paint_violation(&css) {
            panic!("{why}");
        }
    }

    #[test]
    fn the_stylesheet_check_refuses_every_known_paint_before_scripts_form() {
        // The mutants, as standing cases rather than hand-run ones (code-reviewer's
        // four, each demonstrated green against the earlier bounded-reach form, plus
        // #128's original). Each is appended to a clean sheet; the clean sheet and a
        // background *colour* must stay green, so a check that refuses everything
        // cannot pass this.
        let clean = "body{background:var(--paper);color:var(--ink)}\
                     .row{display:flex;justify-content:space-between;align-content:start}";
        assert_eq!(stylesheet_paint_violation(clean), None);
        for (mutant, name) in [
            (r#"body::after{content:"x"}"#, "body::after (#128's mutant)"),
            (r#":root:after{content:"x"}"#, ":root:after"),
            (
                r#"@media(min-width:1px){body:after{content:"x"}}"#,
                "content nested in @media",
            ),
            (
                r#"div:before{content:"x"}"#,
                "div:before (matches the mount point)",
            ),
            (
                r#"body{background:image-set("a.png" 1x)}"#,
                "image-set() background",
            ),
            (r#"body{background:url(a.png)}"#, "url() background"),
            (r#"@import url(a.css);"#, "bare @import url()"),
            ("body:before{content:none}", "content: none is refused too"),
            (
                r#"@font-face{font-family:x;src:url(a.woff2);content:"x"}"#,
                "content inside @font-face",
            ),
            (
                ".x{background:url(a.png)}",
                "url() background in an ordinary rule",
            ),
            (
                "@font-face{font-family:x;src:url(http://evil/a.woff2)}",
                "remote @font-face source (NFR-SEC-01)",
            ),
            (
                "@font-face{font-family:x;src:url(//evil/a.woff2)}",
                "protocol-relative @font-face source",
            ),
            (
                "@font-face{font-family:x;unicode-range:url(./assets/a.woff2)}",
                "url() in a non-src @font-face descriptor",
            ),
        ] {
            let sheet = format!("{clean}{mutant}");
            assert!(
                stylesheet_paint_violation(&sheet).is_some(),
                "the stylesheet check let `{name}` through: {mutant} (the only url() \
                 allowed is a bundled relative font in an @font-face src; content and \
                 remote or non-src url() are refused there too)"
            );
        }
        // The one exception: a bundled font resource paints nothing by itself.
        let font =
            r#"@font-face{font-family:x;src:local("x"),url(./assets/a.woff2) format("woff2")}"#;
        assert_eq!(stylesheet_paint_violation(&format!("{clean}{font}")), None);
        assert_eq!(
            stylesheet_paint_violation(
                r#"@font-face{font-family:x;src:url(./assets/a.woff2) format("woff2")}"#
            ),
            None
        );
        assert_eq!(
            stylesheet_paint_violation(
                r#"@font-face{font-family:x;src:url(a.woff2) format("woff2")}"#
            ),
            None
        );
        // `@media{@font-face{` is judged by its own innermost selector.
        assert_eq!(
            stylesheet_paint_violation(
                "@media(min-width:1px){@font-face{font-family:x;src:url(./assets/a.woff2)}}"
            ),
            None
        );
        assert!(stylesheet_paint_violation("@import url(x.css);").is_some());
    }

    #[test]
    fn the_boot_info_is_json_the_page_can_read() {
        let json = serde_json::to_string(&BootInfo {
            vault: Some("D:/vault".into()),
            vault_id: Some("v1".into()),
            open: Some("a.md".into()),
            exit_after_ready: true,
            settings_problems: vec![ipc::SettingsProblem {
                key: "ui.theme".into(),
                found: "3".into(),
                replaced_with: "system".into(),
            }],
        })
        .expect("serialise");
        assert!(json.contains("\"vault\":\"D:/vault\""), "{json}");
        assert!(json.contains("\"vault_id\":\"v1\""), "{json}");
        assert!(json.contains("\"open\":\"a.md\""), "{json}");
        assert!(json.contains("\"exit_after_ready\":true"), "{json}");
        assert!(json.contains("\"key\":\"ui.theme\""), "{json}");
    }

    #[test]
    fn a_trace_with_no_path_does_not_fail() {
        let startup = Startup::begin_with(None);
        startup.mark_window_created();
        startup
            .mark_first_paint(42.0, 20.0, PaintPoints::default())
            .expect("valid paint evidence");
        startup.mark_index_settled();
        startup.mark_watcher(startup::WatcherOutcome::Registered);
        startup.mark_buffer_rendered();
        startup.mark_tree_first_screen(startup.elapsed_ms(), None, None);
        let trace = startup.trace().expect("complete");
        write_trace(&trace, None).expect("stdout");

        let path = crate::test_temp_dir()
            .join(format!("serat-trace-{}", std::process::id()))
            .join("prf01.json");
        write_trace(&trace, Some(&path)).expect("file");
        let written = std::fs::read_to_string(&path).expect("read back");
        assert_eq!(
            written.lines().count(),
            1,
            "the trace is one line: {written}"
        );
        assert!(written.contains("t0_to_window_visible_ms"), "{written}");
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn the_benchmark_exit_report_carries_save_path_outcomes_beside_the_trace() {
        // Task #111 / F-391: the trace and the save-path counters ride the same line
        // rather than two separate output mechanisms. `#[serde(flatten)]` on `trace`
        // is what makes this one JSON object, not two nested ones -- assert that
        // shape directly, since a flatten that silently stopped working would still
        // produce valid, plausible-looking JSON.
        let startup = Startup::begin_with(None);
        startup.mark_window_created();
        startup
            .mark_first_paint(42.0, 20.0, PaintPoints::default())
            .expect("valid paint evidence");
        startup.mark_index_settled();
        startup.mark_watcher(startup::WatcherOutcome::Registered);
        startup.mark_buffer_rendered();
        startup.mark_tree_first_screen(startup.elapsed_ms(), None, None);
        let trace = startup.trace().expect("complete");

        let report = BenchmarkExitReport {
            trace: &trace,
            save_path_outcomes: state::SavePathOutcomes {
                handle_missing: 1,
                writer_refused: 2,
                submitted: 997,
            },
            save_attempted: 1000,
            save_submitted_ms: vec![12.5, 8.3],
            save_handle_missing: 1,
            save_writer_refused: 2,
            save_writer_refused_ms: vec![0.4, 0.6],
            save_checkpoint_overlap: vec![false, true],
            save_checkpoint_kind: vec!["no", "idle"],
            save_fts_merge: vec![true, false],
            save_slow_commit: vec![false, false],
            save_phases: SavePhaseSeries::default(),
            save_flag_probe_failures: 0,
            save_checkpointer_deferred_busy: 3,
            save_checkpointer_runs: 4,
            save_checkpointer_floor_skips: 2,
        };
        let line = serde_json::to_string(&report).expect("json");
        assert!(
            line.contains("\"t0_to_window_visible_ms\""),
            "the trace fields must be flattened into the top level: {line}"
        );
        assert!(
            !line.contains("\"trace\":"),
            "flatten must not leave a nested \"trace\" object: {line}"
        );
        assert!(
            line.contains(
                r#""save_path_outcomes":{"handle_missing":1,"writer_refused":2,"submitted":997}"#
            ),
            "the save-path counters must be present verbatim, not summarised: {line}"
        );
        // test-engineer's contract (2026-09-08): outcome-keyed fields at the top
        // level, not nested under save_path_outcomes -- these are #94's own asserted
        // series and must be readable without unpacking a second object.
        assert!(
            line.contains(r#""save_attempted":1000"#),
            "the attempted count must be present: {line}"
        );
        assert!(
            line.contains(r#""save_submitted_ms":[12.5,8.3]"#),
            "the asserted p95 series must be present verbatim: {line}"
        );
        assert!(
            line.contains(r#""save_handle_missing":1"#),
            "the hard-zero-or-invalid counter must be present: {line}"
        );
        assert!(
            line.contains(r#""save_writer_refused":2"#),
            "the backpressure counter must be present: {line}"
        );
        assert!(
            line.contains(r#""save_writer_refused_ms":[0.4,0.6]"#),
            "the backpressure timings must be present, separate from the asserted series: {line}"
        );

        // And through the real write path, not just serde in isolation.
        let path = crate::test_temp_dir()
            .join(format!(
                "serat-benchmark-exit-report-{}",
                std::process::id()
            ))
            .join("prf03.json");
        write_trace(&report, Some(&path)).expect("file");
        let written = std::fs::read_to_string(&path).expect("read back");
        assert_eq!(
            written.trim_end(),
            line,
            "the file carries the same one line"
        );
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn an_untouched_vault_reports_every_save_path_counter_as_a_true_zero() {
        // The doc comment's claim, checked: a process that never called write_file
        // must report 0/0/0, not omit the field or report something that reads as
        // "no measurement". A harness diffing two reports needs a real starting value.
        let outcomes = state::SavePathOutcomes::default();
        let json = serde_json::to_string(&outcomes).expect("json");
        assert_eq!(
            json,
            r#"{"handle_missing":0,"writer_refused":0,"submitted":0}"#
        );
    }

    /// Same fixture and wait-for-`Ready` idiom as
    /// `state::tests::a_save_through_write_file_reaches_the_index_without_the_watcher`
    /// (`crates/serat-app/src/state.rs`), since `run_save_benchmark` drives the same
    /// real save path that test proved reaches the index without the watcher. Not
    /// reused directly: that helper is private to `state.rs`'s own test module.
    fn open_fixture_for_save_benchmark(name: &str) -> (std::path::PathBuf, AppState) {
        let dir =
            crate::test_temp_dir().join(format!("serat-app-lib-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("10-projects")).expect("fixture");
        std::fs::write(dir.join("10-projects/a.md"), "# A\n").expect("fixture");
        std::fs::write(dir.join("10-projects/b.md"), "# B\n").expect("fixture");

        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            cli::Boot::default(),
            settings::Settings::default(),
        );
        state
            .open_vault(OpenVaultArgs {
                root: dir.display().to_string(),
            })
            .expect("open");

        // As state.rs's own comment on this idiom: writing before the vault is
        // `Ready` races the fixture's own rebuild reading the same bytes, and the
        // race can index either version -- indistinguishable from outside.
        // Same 60 s ceiling as `state::tests::wait_ready`: this is a liveness guard for a
        // loaded 2-core hosted runner (a 2 s one failed windows run 480 twice), not a
        // budget (ADR-0019). The wait returns the moment the status reads `Ready`.
        let started = std::time::Instant::now();
        let ready_by = started + std::time::Duration::from_secs(60);
        loop {
            let status = state.index_status();
            if matches!(status.state, ipc::IndexState::Ready { .. }) {
                break;
            }
            assert!(
                std::time::Instant::now() < ready_by,
                "the fixture vault never reached IndexState::Ready after {:?}; last status {status:?}",
                started.elapsed()
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));

        (dir, state)
    }

    #[test]
    fn the_exit_report_carries_the_per_save_flags_as_parallel_arrays() {
        // Task #196, NFR-PRF-03: bench/budget's parser reads these by key.
        let startup = Startup::begin_with(None);
        startup.mark_window_created();
        startup
            .mark_first_paint(42.0, 20.0, PaintPoints::default())
            .expect("valid paint evidence");
        startup.mark_index_settled();
        startup.mark_watcher(startup::WatcherOutcome::Registered);
        startup.mark_buffer_rendered();
        startup.mark_tree_first_screen(startup.elapsed_ms(), None, None);
        let trace = startup.trace().expect("complete");
        let report = BenchmarkExitReport {
            trace: &trace,
            save_path_outcomes: state::SavePathOutcomes::default(),
            save_attempted: 2,
            save_submitted_ms: vec![1.0, 2.0],
            save_handle_missing: 0,
            save_writer_refused: 0,
            save_writer_refused_ms: vec![],
            save_checkpoint_overlap: vec![false, true],
            save_checkpoint_kind: vec!["no", "idle"],
            save_fts_merge: vec![true, false],
            save_slow_commit: vec![false, true],
            save_phases: SavePhaseSeries {
                save_phase_sync_ms: vec![1.0, 2.5],
                ..SavePhaseSeries::default()
            },
            save_flag_probe_failures: 1,
            save_checkpointer_deferred_busy: 3,
            save_checkpointer_runs: 4,
            save_checkpointer_floor_skips: 2,
        };
        let line = serde_json::to_string(&report).expect("json");
        for expected in [
            "\"save_checkpoint_overlap\":[false,true]",
            "\"save_fts_merge\":[true,false]",
            "\"save_slow_commit\":[false,true]",
            "\"save_flag_probe_failures\":1",
            "\"save_checkpointer_deferred_busy\":3",
            "\"save_checkpointer_runs\":4",
            "\"save_checkpoint_kind\":[\"no\",\"idle\"]",
            "\"save_checkpointer_floor_skips\":2",
            // Task #207: flattened beside the other arrays, compact, as the harness parses.
            "\"save_phase_sync_ms\":[1.0,2.5]",
            "\"save_phase_write_ms\":[]",
        ] {
            assert!(line.contains(expected), "{expected} missing from {line}");
        }
    }

    #[test]
    fn the_overlap_and_merge_flags_follow_their_definitions() {
        // Task #196: the pure half of the tagging, with no clocks.
        assert!(!checkpoint_overlapped(false, false, 5, 5));
        assert!(
            checkpoint_overlapped(true, false, 5, 5),
            "running at the start"
        );
        assert!(
            checkpoint_overlapped(false, true, 5, 5),
            "running at the end"
        );
        assert!(
            checkpoint_overlapped(false, false, 5, 6),
            "one ran in between"
        );
        // Task #199: the tag names the kind; `yes` only when the kind was lost.
        let idle = Some(serat_index::RunKind::Idle);
        let size = Some(serat_index::RunKind::SizeBound);
        assert_eq!(checkpoint_kind_label(true, idle), "idle");
        assert_eq!(checkpoint_kind_label(true, size), "size-bound");
        assert_eq!(checkpoint_kind_label(true, None), "yes");
        assert_eq!(checkpoint_kind_label(false, None), "no");
        assert_eq!(
            checkpoint_kind_label(false, idle),
            "no",
            "a kind with no overlap is not an overlap"
        );
        assert!(merge_landed(Some(9), Some(4)));
        assert!(!merge_landed(Some(4), Some(4)), "no change");
        assert!(
            !merge_landed(Some(4), Some(5)),
            "a plain commit adds a segment"
        );
        assert!(
            !merge_landed(None, Some(1)),
            "an unreadable probe is not a merge"
        );
        assert!(!merge_landed(Some(9), None));
    }

    #[test]
    fn the_bench_flush_waits_for_a_queued_save_and_is_false_without_a_vault() {
        // Task #196: the barrier the slow-commit tagging drains behind, so the last
        // save's Apply cannot still be queued when the log is read.
        let idle = AppState::with_settings(
            Arc::new(Startup::begin()),
            cli::Boot::default(),
            settings::Settings::default(),
        );
        assert!(!idle.flush_index_for_bench(), "no vault, no barrier");
        let (dir, state) = open_fixture_for_save_benchmark("save-bench-flush");
        let list_path = dir.join("save-list.txt");
        std::fs::write(&list_path, "10-projects/a.md\n").expect("list");
        let _ = run_save_benchmark(&state, &list_path).expect("benchmark");
        assert!(
            state.flush_index_for_bench(),
            "an open vault answers the barrier"
        );
        let health = state.wal_health().expect("health");
        assert!(!health.work_in_flight() || state.flush_index_for_bench());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn run_save_benchmark_tags_every_submitted_save_with_all_three_flags() {
        let (dir, state) = open_fixture_for_save_benchmark("save-bench-flags");
        let list_path = dir.join("save-list.txt");
        std::fs::write(&list_path, "10-projects/a.md\n10-projects/b.md\n").expect("list");
        let result = run_save_benchmark(&state, &list_path).expect("benchmark");
        let n = result.submitted_ms.len();
        assert_eq!(n, 2);
        // Parallel to the timings, one entry per submitted save, and a live probe.
        assert_eq!(result.checkpoint_overlap.len(), n);
        assert_eq!(result.checkpoint_kind.len(), n);
        assert_eq!(result.fts_merge.len(), n);
        assert_eq!(result.slow_commit.len(), n);
        assert_eq!(result.flag_probe_failures, 0, "{result:?}");
        // The values are not asserted: whether a debug-build commit crosses SLOW_TURN or
        // an automerge lands is the machine's, and the definitions are tested above.
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The non-test text of every `.rs` file under the workspace's `crates/` and `bench/`
    /// (a file's test module and everything after it is dropped), as `(path, text)`.
    fn product_sources() -> Vec<(String, String)> {
        fn walk(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
            for entry in std::fs::read_dir(dir).expect("readable dir").flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if path.is_dir() {
                    if !matches!(name.as_str(), "target" | "node_modules" | "vaults" | "out") {
                        walk(&path, out);
                    }
                } else if name.ends_with(".rs") {
                    let text = std::fs::read_to_string(&path).expect("utf-8 source");
                    // Product code after a file's first `#[cfg(test)] mod` goes unscanned;
                    // that is acceptable today (no file keeps product items below its tests).
                    let cut = text.find("\n#[cfg(test)]\nmod ").unwrap_or(text.len());
                    // Forward slashes always: Windows `display()` yields backslashes.
                    let path = path.display().to_string().replace('\\', "/");
                    out.push((path, text[..cut].to_owned()));
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut out = Vec::new();
        for sub in ["crates", "bench"] {
            walk(&root.join(sub), &mut out);
        }
        out
    }

    #[test]
    fn the_save_phase_recorder_is_armed_only_by_run_save_benchmark_and_that_only_from_argv() {
        // Task #207, architecture 3.1.1 invariant, ADR-0017, T-02: no Tauri command, IPC
        // message or webview action reaches `arm()`. Needles are assembled so this test's
        // own text is not a hit.
        // A call, a plain import or a name in a braced import; `armed` is a different name.
        let arm = concat!("save_phases", "::arm(");
        let names_arm = |text: &str| {
            text.contains(arm)
                || text.contains(concat!("save_phases", "::arm;"))
                || text.contains(concat!("save_phases", "::arm,"))
                || text.contains(concat!("save_phases", "::arm}"))
                || text.contains(concat!("save_phases", "::arm as"))
                || text.contains(concat!("save_phases", "::*"))
                || text.contains(concat!("save_phases", " as "))
                || text
                    .match_indices(concat!("save_phases", "::{"))
                    .any(|(at, _)| {
                        let rest = &text[at..];
                        let braced = &rest[..rest.find('}').unwrap_or(rest.len())];
                        braced
                            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                            .any(|word| word == "arm")
                    })
        };
        let sources = product_sources();
        let hits: Vec<&(String, String)> = sources
            .iter()
            .filter(|(path, text)| {
                !path.ends_with("serat-vault/src/save_phases.rs") && names_arm(text)
            })
            .collect();
        assert_eq!(
            hits.len(),
            1,
            "arm() is referenced from exactly one file: {:?}",
            hits.iter().map(|(p, _)| p).collect::<Vec<_>>()
        );
        let (path, text) = hits[0];
        assert!(path.ends_with("serat-app/src/lib.rs"), "{path}");
        assert_eq!(text.matches(arm).count(), 1, "exactly one call site");
        // ... and it sits inside run_save_benchmark's body.
        let start = text.find("fn run_save_benchmark(").expect("the driver");
        let end = start
            + text[start..]
                .find("\n}\n")
                .expect("the driver's closing brace");
        assert!(
            text[start..end].contains(arm),
            "the one call is in run_save_benchmark"
        );
        // run_save_benchmark is called from one non-test place, fed by the boot argument.
        let call = "run_save_benchmark(";
        let calls: usize = sources.iter().map(|(_, t)| t.matches(call).count()).sum();
        assert_eq!(calls, 2, "the definition and one call in run()");
        assert!(
            text.contains("Some(list_path) => run_save_benchmark(&state, list_path)")
                && text.contains("state.boot.bench_save_list"),
            "the call is the --bench-save-list branch of run()"
        );
        // `bench_save_list` is set from argv in cli.rs and nowhere else.
        for (path, text) in &sources {
            let sets =
                text.contains("bench_save_list = Some") || text.contains("bench_save_list: Some");
            assert_eq!(
                sets,
                path.ends_with("serat-app/src/cli.rs"),
                "only cli.rs's argv parser sets bench_save_list: {path}"
            );
        }
        let cli = sources
            .iter()
            .find(|(p, _)| p.ends_with("serat-app/src/cli.rs"))
            .expect("cli.rs");
        assert!(
            cli.1.contains(
                "boot.bench_save_list = Some(PathBuf::from(value(\"--bench-save-list\")?))"
            ),
            "set from the --bench-save-list argument"
        );
        // Nothing the webview can call mentions it: commands.rs and ipc.rs never name the driver.
        for (path, text) in &sources {
            if path.ends_with("serat-app/src/commands.rs") || path.contains("/ipc") {
                assert!(
                    !text.contains("run_save_benchmark") && !text.contains("save_phases"),
                    "a command or IPC file reaches the recorder: {path}"
                );
            }
        }
    }

    #[test]
    fn run_save_benchmark_reports_every_phase_parallel_to_the_samples_and_inside_each_one() {
        // Task #207, NFR-PRF-03 (report-only, ADR-0019): eight arrays, one entry per
        // submitted save, the seven measured phases never summing past the sample.
        let (dir, state) = open_fixture_for_save_benchmark("save-bench-phases");
        let list_path = dir.join("save-list.txt");
        std::fs::write(&list_path, "10-projects/a.md\n10-projects/b.md\n").expect("list");
        let result = run_save_benchmark(&state, &list_path).expect("benchmark");
        let n = result.submitted_ms.len();
        assert_eq!(n, 2);
        let p = &result.phases;
        let all = [
            &p.save_phase_hash_ms,
            &p.save_phase_write_ms,
            &p.save_phase_sync_ms,
            &p.save_phase_rename_ms,
            &p.save_phase_load_ms,
            &p.save_phase_parse_ms,
            &p.save_phase_submit_ms,
            &p.save_phase_other_ms,
        ];
        for series in all {
            assert_eq!(series.len(), n, "{p:?}");
            assert!(series.iter().all(|ms| *ms >= 0.0), "{p:?}");
        }
        for i in 0..n {
            let sum: f64 = all.iter().map(|s| s[i]).sum();
            assert!(
                (sum - result.submitted_ms[i]).abs() < 0.01,
                "phases plus other cover the sample: {sum} vs {}",
                result.submitted_ms[i]
            );
            assert!(p.save_phase_write_ms[i] > 0.0, "a real write took time");
            assert!(p.save_phase_parse_ms[i] > 0.0, "a real parse took time");
        }
        // They ride the exit line under the names the harness parses.
        let line = serde_json::to_string(&result.phases).expect("serialises");
        // Task #473: the parts of `hash`, under their own names, sum to it.
        let parsed: serde_json::Value = serde_json::from_str(&line).expect("parses");
        let at = |key: &str, i: usize| parsed[key][i].as_f64().expect("a number");
        for i in 0..n {
            let sum: f64 = serat_vault::save_phases::HashPart::ALL
                .iter()
                .map(|part| at(&format!("save_hash_part_{}_ms", part.name()), i))
                .sum();
            assert!((sum - p.save_phase_hash_ms[i]).abs() < 0.001, "{p:?}");
            assert!(
                at("save_hash_part_read_ms", i) > 0.0,
                "a real read took time"
            );
        }
        for key in [
            "hash", "write", "sync", "rename", "load", "parse", "submit", "other",
        ] {
            assert!(
                line.contains(&format!("\"save_phase_{key}_ms\":[")),
                "{line}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Task #473: each part is reported under its own name.
    #[test]
    fn each_part_of_hash_is_reported_under_its_own_name() {
        use serat_vault::save_phases::HashPart;
        let mut series = HashPartSeries::default();
        series.push(&std::array::from_fn(|i| {
            std::time::Duration::from_millis(i as u64 + 1)
        }));
        let line = serde_json::to_value(&series).expect("serialises");
        for (i, part) in HashPart::ALL.iter().enumerate() {
            let key = format!("save_hash_part_{}_ms", part.name());
            let ms = line[&key][0].as_f64().expect("a number");
            assert!((ms - (i as f64 + 1.0)).abs() < 1e-9, "{key}: {ms}");
        }
    }

    #[test]
    fn run_save_benchmark_attempts_every_listed_path_and_buckets_it_submitted() {
        let (dir, state) = open_fixture_for_save_benchmark("save-bench-happy");

        let list_path = dir.join("save-list.txt");
        // A blank line and surrounding whitespace, deliberately: the parser must
        // skip the former and trim the latter rather than trying to save `""` or
        // `" 10-projects/a.md"` (which read_file would refuse as NotFound).
        std::fs::write(&list_path, "10-projects/a.md\n\n  10-projects/b.md  \n").expect("list");

        let result = run_save_benchmark(&state, &list_path).expect("benchmark");
        assert_eq!(result.attempted, 2, "blank lines must not be attempts");
        assert_eq!(
            result.submitted_ms.len(),
            2,
            "a warm index with its own writer running must submit every save, not \
             fall back to handle_missing or writer_refused: {result:?}"
        );
        assert_eq!(result.handle_missing, 0);
        assert_eq!(result.writer_refused, 0);
        assert!(
            result.writer_refused_ms.is_empty(),
            "no refused save means nothing to time in that bucket"
        );
        for ms in &result.submitted_ms {
            assert!(*ms >= 0.0 && ms.is_finite(), "{result:?}");
        }

        // The content on disk must be exactly what it was -- run_save_benchmark
        // writes each note back with its own bytes, precisely so a benchmark vault
        // does not grow a byte on every run.
        assert_eq!(
            std::fs::read_to_string(dir.join("10-projects/a.md")).expect("read back"),
            "# A\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("10-projects/b.md")).expect("read back"),
            "# B\n"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn run_save_benchmark_aborts_on_a_path_that_does_not_exist() {
        // A harness bug (a list built against a different vault snapshot), not
        // backpressure -- the whole run must abort with a clear reason rather than
        // silently reporting a shorter series than the list asked for.
        let (dir, state) = open_fixture_for_save_benchmark("save-bench-bad-path");

        let list_path = dir.join("save-list.txt");
        std::fs::write(
            &list_path,
            "10-projects/a.md\n10-projects/does-not-exist.md\n",
        )
        .expect("list");

        let err = run_save_benchmark(&state, &list_path)
            .expect_err("a note that does not exist must abort the run");
        assert!(
            err.contains("does-not-exist.md"),
            "the error must name the offending path: {err}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn run_save_benchmark_refuses_a_list_file_that_is_not_there() {
        let missing = crate::test_temp_dir().join(format!(
            "serat-app-lib-save-bench-missing-list-{}.txt",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&missing);
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            cli::Boot::default(),
            settings::Settings::default(),
        );
        let err = run_save_benchmark(&state, &missing).expect_err("the list file is not there");
        assert!(err.contains("--bench-save-list"), "{err}");
    }

    /// An opener whose handle keeps a one-deep write queue
    /// (`serat_index::IndexHandle::with_queue_depth`), the same device F-115's
    /// `a_save_does_not_wait_for_the_writer` (`crates/serat-index/tests/incremental.rs`)
    /// uses to make a refusal reachable at all: the default depth (4,096,
    /// `writer::DEFAULT_QUEUE_DEPTH`) makes `IndexError::QueueFull` practically
    /// unreachable from a test that submits far fewer ops than that.
    ///
    /// Also hands out a [`serat_index::WriterHandle`] clone the moment the handle
    /// opens, over `writer_tx` -- see the test below for why a second submitter needs
    /// one of these rather than going through `AppState::write_file` a second time.
    #[derive(Default)]
    struct ShallowQueue {
        handle: Option<serat_index::IndexHandle>,
        writer_tx: Option<std::sync::mpsc::Sender<serat_index::WriterHandle>>,
    }

    impl index::IndexOpen for ShallowQueue {
        fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
            let _ = observer;
        }

        fn expect_folder(&mut self, folder: Option<serat_vault::FileIdentity>) {
            let _ = folder;
        }

        fn open(
            &mut self,
            _root: &std::path::Path,
            dir: &std::path::Path,
            publish: &dyn Fn(ipc::IndexState),
        ) {
            match serat_index::IndexHandle::with_queue_depth(dir, 1) {
                Ok(handle) => {
                    if let Some(tx) = &self.writer_tx {
                        let _ = tx.send(handle.writer());
                    }
                    publish(ipc::IndexState::Ready { note_count: 0 });
                    self.handle = Some(handle);
                }
                Err(err) => publish(ipc::IndexState::Unavailable {
                    message: format!("could not open a one-deep index for the test: {err}"),
                    path: dir.display().to_string(),
                }),
            }
        }

        fn into_handle(self) -> Option<serat_index::IndexHandle> {
            self.handle
        }
    }

    #[test]
    fn run_save_benchmark_excludes_a_writer_refusal_from_submitted_ms() {
        // F-402, code-reviewer's mutation: an unconditional push into `submitted_ms`
        // regardless of outcome left every existing test green (94 passed, 0 failed --
        // identical to control), because nothing here ever drove a real refusal. A run
        // where every save was refused would then post a fast, clean p95 for saves that
        // never reached the writer -- F-19/F-382's exact failure shape, on the one
        // series NFR-PRF-03's p95 is asserted against.
        //
        // A one-shot race against a one-deep queue is unreliable here the way F-115's
        // own bare `apply()` loop is reliable: that loop pays for a repeated *read* of
        // an already-cached file and nothing else, so it can far outrun the writer.
        // `run_save_benchmark`'s loop pays for a real `read_file` and a real
        // `write_atomic` per path -- disk I/O on the calling thread, which gives the
        // writer time to drain a one-deep queue between iterations far more often than
        // not (measured: no refusal in 40 real saves against a lone contender). So a
        // second thread hammers the *same* queue directly through a cloned
        // `WriterHandle::submit`, bypassing the vault entirely -- no read, no write,
        // nothing but the submit itself -- which is what makes it fast enough to
        // contend continuously for the single slot for the run's whole duration.
        let dir = crate::test_temp_dir().join(format!(
            "serat-app-lib-save-bench-refusal-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("10-projects")).expect("fixture");

        const LISTED: usize = 40;
        let mut list = String::new();
        for i in 0..LISTED {
            let rel = format!("10-projects/note-{i}.md");
            std::fs::write(dir.join(&rel), format!("# note {i}\n")).expect("fixture");
            list.push_str(&rel);
            list.push('\n');
        }
        let list_path = dir.join("save-list.txt");
        std::fs::write(&list_path, &list).expect("list");

        let (writer_tx, writer_rx) = std::sync::mpsc::channel();
        let state = Arc::new(AppState::with_settings(
            Arc::new(Startup::begin()),
            cli::Boot::default(),
            settings::Settings::default(),
        ));
        state
            .open_vault_with(
                OpenVaultArgs {
                    root: dir.display().to_string(),
                },
                ShallowQueue {
                    handle: None,
                    writer_tx: Some(writer_tx),
                },
            )
            .expect("open");
        let hammer_writer = writer_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("ShallowQueue::open must hand out a writer for the one-deep queue");

        // Same 60 s ceiling as `state::tests::wait_ready`: this is a liveness guard for a
        // loaded 2-core hosted runner (a 2 s one failed windows run 480 twice), not a
        // budget (ADR-0019). The wait returns the moment the status reads `Ready`.
        let started = std::time::Instant::now();
        let ready_by = started + std::time::Duration::from_secs(60);
        loop {
            let status = state.index_status();
            if matches!(status.state, ipc::IndexState::Ready { .. }) {
                break;
            }
            assert!(
                std::time::Instant::now() < ready_by,
                "the fixture vault never reached IndexState::Ready after {:?}; last status {status:?}",
                started.elapsed()
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // As `a_save_through_write_file_reaches_the_index_without_the_watcher`
        // (state.rs): `Ready` publishes slightly before the `IndexHandleSlot` is
        // filled. Setup slack, not measurement.
        std::thread::sleep(std::time::Duration::from_millis(50));

        // Hammer the same one-deep queue from another thread for the run's duration,
        // submitting the same synthetic asset repeatedly (F-115's own idiom: identity
        // does not matter, only that the queue's single slot stays contended).
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let hammer_stop = Arc::clone(&stop);
        let hammer = std::thread::spawn(move || {
            use serat_core::{IndexOp, IndexWriter as _, NoteKind, NoteMeta, VaultPath};
            let op = IndexOp::UpsertAsset {
                meta: NoteMeta {
                    path: VaultPath::new("bulk/hammer.md").expect("path"),
                    hash: serat_core::ContentHash::from_bytes([7u8; 32]),
                    kind: NoteKind::Asset,
                    size: 0,
                    mtime_ms: 0,
                },
            };
            while !hammer_stop.load(std::sync::atomic::Ordering::Relaxed) {
                // Refused submissions are exactly the point; nothing to do with the
                // result either way.
                let _ = hammer_writer.submit(op.clone());
            }
        });

        let result = run_save_benchmark(&state, &list_path).expect("benchmark");

        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        hammer.join().expect("hammer thread");

        assert_eq!(result.attempted, LISTED);
        assert_eq!(
            result.handle_missing, 0,
            "the handle was installed and waited for before the run started: {result:?}"
        );
        assert!(
            result.writer_refused >= 1,
            "a one-deep queue contended by a second thread throughout the run produced \
             no refusal at all -- the contention this test relies on did not happen: \
             {result:?}"
        );
        assert_eq!(
            result.writer_refused as usize,
            result.writer_refused_ms.len(),
            "the refused count and its timing series must agree: {result:?}"
        );
        assert_eq!(
            result.submitted_ms.len() + result.writer_refused_ms.len(),
            LISTED,
            "every attempted, non-handle-missing save must land in exactly one bucket: \
             {result:?}"
        );
        for ms in &result.writer_refused_ms {
            assert!(*ms >= 0.0 && ms.is_finite(), "{result:?}");
        }
        // The load-bearing assertion: a refused save's near-instant timing must not be
        // among the samples NFR-PRF-03's p95 is judged on. Mutation-verified against
        // `else if after.writer_refused > before.writer_refused` replaced with an
        // unconditional push into `submitted_ms` -- that mutation makes this fail by
        // widening `submitted_ms.len()` past `LISTED - writer_refused_ms.len()`.
        assert_eq!(
            result.submitted_ms.len(),
            LISTED - result.writer_refused as usize,
            "a refused save's timing leaked into submitted_ms, the series NFR-PRF-03's \
             p95 is asserted against: {result:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod opening_reason_tests;
#[cfg(test)]
mod refusal_wiring_tests;

#[cfg(test)]
mod held_lock_tests;

#[cfg(test)]
mod type_check_tests;

#[cfg(all(test, unix))]
mod root_lost_tests;
#[cfg(test)]
mod spawn_guard_tests;
