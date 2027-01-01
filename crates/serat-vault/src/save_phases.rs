//! Per-phase wall-clock timing of one save, for `--bench-save-list` (task #207; NFR-PRF-03
//! evidence, NFR-PRF-08, ADR-0019 point 5: report-only).
//!
//! Unlike [`crate::phases`] (compile-time gated, so a hosted CI binary built without the
//! feature carries nothing), this is **armed at run time**, because the binary the budget
//! jobs spawn is the shipped build and must stay so (ADR-0017). Nothing arms it but the
//! `--bench-save-list` driver. What the product path pays while it is not armed is one
//! relaxed load of a `static AtomicBool` per mark, per part mark and per `begin`: twelve per
//! `write_file` (four marks, seven [`HashPart`] marks, and the arm test in `serat-app`'s
//! `submit_to_index`) against a write that fsyncs; no clock is read, no thread-local
//! touched, nothing allocated.
//!
//! **Inside `hash` (task #473).** [`SavePhase::Hash`] is everything up to the end of the
//! pre-write check, not only hashing, so it is also split into [`HashPart`]s. The parts sum
//! to the phase exactly. They are reported only: no limit, excusal or verdict reads them.
//! An armed mark reads the monotonic clock and does nothing else.
//!
//! **Who marks what.** serat-vault owns the clock and the four write-side marks
//! ([`SavePhase::Hash`], [`SavePhase::Write`], [`SavePhase::Sync`], [`SavePhase::Rename`]).
//! `Load`, `Parse` and `Submit` are marked by serat-app, from `TimedParser` and
//! `TimedWriter` around the index apply in `AppState::submit_to_index`, and by its two
//! `Other` marks (armed runs only); serat-vault does not see the index.
//!
//! This observes; it never alters the write path. A mark sits between two statements that
//! already existed, and no byte is read, hashed or written differently (C-04, ADR-0008).
//!
//! A phase is named at its *end*: `mark(p)` adds the time since the previous mark (or since
//! [`begin`]) to `p`, so the phases partition the call and their sum is the call up to the
//! last mark.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The phases of the save path ADR-0020 names, in the order they end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavePhase {
    /// From `begin` to the end of the vault's pre-write check: the open-vault lock, the
    /// per-path lock (so a wait for either lands here), the read of what is on disk and its
    /// hash against the caller's base, and the hash of the new text.
    Hash,
    /// The directory check, the permissions stat, creating the temp file and `write_all`.
    Write,
    /// The temp file's `sync_all` (fsync / `FlushFileBuffers`).
    Sync,
    /// Permissions on the temp file, the rename over the target and the directory sync.
    Rename,
    /// The index side's load: stat, read and hash of the note, before its parse. Armed runs
    /// mark [`SavePhase::Other`] first, so the vault write's return, the open-vault
    /// bookkeeping and the index-handle slot's lock are not in it.
    Load,
    /// The index side's parse.
    Parse,
    /// Building the op and handing it to the writer's queue.
    Submit,
    /// Marked by serat-app at the start of the index hand-off and once the index-handle slot's
    /// lock is taken, so that the write's return and that lock wait are not charged to
    /// [`SavePhase::Load`]. The harness adds the interval's unmarked remainder to it.
    Other,
}

/// How many phases there are.
pub const COUNT: usize = 8;

/// What [`SavePhase::Hash`] is made of (task #473; NFR-PRF-03 evidence, report-only).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HashPart {
    /// From `begin` to the start of the vault write: the caller's argument checks and the
    /// wait for the open-vault lock.
    Wait,
    /// The hashing itself: the new text, then what was read from disk and its comparison
    /// with the caller's base. The [`SavePhase::Hash`] mark charges what is left here.
    Digest,
    /// The vault folder check (task #399).
    Folder,
    /// The `lstat` of each segment of the path.
    Resolve,
    /// The wait for the per-path lock.
    Lock,
    /// Opening the note and the `fstat` of the handle.
    Open,
    /// Reading the note's bytes.
    Read,
}

/// How many parts there are.
pub const HASH_PARTS: usize = 7;

impl HashPart {
    /// Every part, in report order.
    pub const ALL: [HashPart; HASH_PARTS] = [
        HashPart::Wait,
        HashPart::Digest,
        HashPart::Folder,
        HashPart::Resolve,
        HashPart::Lock,
        HashPart::Open,
        HashPart::Read,
    ];

    /// The name the exit report and the harness use (`save_hash_part_<name>_ms`).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            HashPart::Wait => "wait",
            HashPart::Digest => "digest",
            HashPart::Folder => "folder",
            HashPart::Resolve => "resolve",
            HashPart::Lock => "lock",
            HashPart::Open => "open",
            HashPart::Read => "read",
        }
    }
}

impl SavePhase {
    /// Every phase, in the order they end.
    pub const ALL: [SavePhase; COUNT] = [
        SavePhase::Hash,
        SavePhase::Write,
        SavePhase::Sync,
        SavePhase::Rename,
        SavePhase::Load,
        SavePhase::Parse,
        SavePhase::Submit,
        SavePhase::Other,
    ];

    /// The name the exit report and the harness use (`save_phase_<name>_ms`).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            SavePhase::Hash => "hash",
            SavePhase::Write => "write",
            SavePhase::Sync => "sync",
            SavePhase::Rename => "rename",
            SavePhase::Load => "load",
            SavePhase::Parse => "parse",
            SavePhase::Submit => "submit",
            SavePhase::Other => "other",
        }
    }
}

/// Which handle a durability flush was issued on. Only the `cfg(test)` event log reads it;
/// `Dir` is built only where a directory can be synced (unix).
#[derive(Clone, Copy)]
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub(crate) enum Fsync {
    File,
    #[allow(dead_code)]
    Dir,
}

/// One entry of the `cfg(test)` event log: a phase or part mark or an fsync, in call order.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    Mark(SavePhase),
    Part(HashPart),
    Fsync(Fsync),
}

#[cfg(test)]
thread_local! {
    static LOG: std::cell::RefCell<Vec<Event>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
fn log_event(event: Event) {
    LOG.with(|log| log.borrow_mut().push(event));
}

#[cfg(test)]
pub(crate) fn log_fsync(what: Fsync) {
    log_event(Event::Fsync(what));
}

/// Take this thread's event log. Test only; recorded whether or not [`arm`] was called.
#[cfg(test)]
pub(crate) fn drain_log() -> Vec<Event> {
    LOG.with(|log| std::mem::take(&mut *log.borrow_mut()))
}

static ARMED: AtomicBool = AtomicBool::new(false);

thread_local! {
    static RUN: Cell<Option<Run>> = const { Cell::new(None) };
}

#[derive(Clone, Copy)]
struct Run {
    last: Instant,
    spent: [Duration; COUNT],
    part_last: Instant,
    parts: [Duration; HASH_PARTS],
}

impl Run {
    fn charge_part(&mut self, part: HashPart, now: Instant) {
        self.parts[part as usize] += now.duration_since(self.part_last);
        self.part_last = now;
    }
}

/// Turn collection on for the process. Called once by `--bench-save-list`; never by the
/// product path. There is no way to turn it off again: the process that armed it is a
/// benchmark that exits.
#[doc(hidden)]
pub fn arm() {
    ARMED.store(true, Ordering::Relaxed);
}

/// Whether [`arm`] was called.
#[inline]
#[must_use]
pub fn armed() -> bool {
    ARMED.load(Ordering::Relaxed)
}

/// Start collecting on this thread, discarding anything already collected. A no-op unless
/// armed.
#[inline]
pub fn begin() {
    if armed() {
        RUN.with(|run| {
            let now = Instant::now();
            run.set(Some(Run {
                last: now,
                spent: [Duration::ZERO; COUNT],
                part_last: now,
                parts: [Duration::ZERO; HASH_PARTS],
            }));
        });
    }
}

/// Add the time since the previous mark to `phase`. A no-op unless armed and this thread
/// has begun.
#[inline]
pub fn mark(phase: SavePhase) {
    #[cfg(test)]
    log_event(Event::Mark(phase));
    if armed() {
        mark_armed(phase);
    }
}

#[cold]
fn mark_armed(phase: SavePhase) {
    RUN.with(|run| {
        if let Some(mut r) = run.get() {
            let now = Instant::now();
            r.spent[phase as usize] += now.duration_since(r.last);
            r.last = now;
            if phase == SavePhase::Hash {
                r.charge_part(HashPart::Digest, now);
            }
            run.set(Some(r));
        }
    });
}

/// Add the time since the previous part mark (or [`begin`]) to `part`. Only for marks
/// before the [`SavePhase::Hash`] mark. A no-op unless armed and this thread has begun.
#[inline]
pub(crate) fn mark_part(part: HashPart) {
    #[cfg(test)]
    log_event(Event::Part(part));
    if armed() {
        mark_part_armed(part);
    }
}

#[cold]
fn mark_part_armed(part: HashPart) {
    RUN.with(|run| {
        if let Some(mut r) = run.get() {
            r.charge_part(part, Instant::now());
            run.set(Some(r));
        }
    });
}

/// What [`SavePhase::Hash`] was made of so far on this thread, in [`HashPart::ALL`] order.
/// Read it before [`finish`]. `None` when nothing was begun here.
#[must_use]
pub fn hash_parts() -> Option<[Duration; HASH_PARTS]> {
    RUN.with(Cell::get).map(|r| r.parts)
}

/// Stop collecting on this thread and return what each phase took, in [`SavePhase::ALL`]
/// order. `None` when nothing was begun here (not armed, or no `begin`).
#[must_use]
pub fn finish() -> Option<[Duration; COUNT]> {
    RUN.with(Cell::take).map(|r| r.spent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_accumulate_by_name_and_finish_takes_the_run() {
        arm();
        assert!(armed());
        // A mark with no begin on this thread records nothing and does not panic.
        mark(SavePhase::Sync);
        assert!(finish().is_none());
        begin();
        std::thread::sleep(Duration::from_millis(3));
        mark(SavePhase::Write);
        std::thread::sleep(Duration::from_millis(3));
        mark(SavePhase::Sync);
        mark(SavePhase::Write);
        let spent = finish().expect("a run was begun");
        assert!(spent[SavePhase::Write as usize] >= Duration::from_millis(3));
        assert!(spent[SavePhase::Sync as usize] >= Duration::from_millis(3));
        assert_eq!(spent[SavePhase::Hash as usize], Duration::ZERO);
        assert!(finish().is_none(), "finish took it");
    }

    /// NFR-PRF-03 evidence (task #473): the parts of `hash` sum to it exactly, and nothing
    /// after the `Hash` mark reaches them.
    #[test]
    fn the_hash_parts_partition_the_hash_phase() {
        arm();
        begin();
        for part in HashPart::ALL {
            std::thread::sleep(Duration::from_millis(1));
            mark_part(part);
        }
        std::thread::sleep(Duration::from_millis(1));
        mark(SavePhase::Hash);
        std::thread::sleep(Duration::from_millis(1));
        mark(SavePhase::Write);
        let parts = hash_parts().expect("a run was begun");
        let spent = finish().expect("a run was begun");
        assert_eq!(
            parts.iter().sum::<Duration>(),
            spent[SavePhase::Hash as usize]
        );
        assert!(parts.iter().all(|d| *d >= Duration::from_millis(1)));
        assert!(parts[HashPart::Digest as usize] >= Duration::from_millis(2));
        assert!(hash_parts().is_none(), "finish took the run");
    }

    #[test]
    fn the_part_names_are_the_report_keys() {
        let names: Vec<_> = HashPart::ALL.iter().map(|p| p.name()).collect();
        assert_eq!(
            names,
            [
                "wait", "digest", "folder", "resolve", "lock", "open", "read"
            ]
        );
        for (i, p) in HashPart::ALL.iter().enumerate() {
            assert_eq!(*p as usize, i, "the array index is the order");
        }
    }

    #[test]
    fn names_are_the_report_keys_and_cover_every_phase_once() {
        let names: Vec<_> = SavePhase::ALL.iter().map(|p| p.name()).collect();
        assert_eq!(
            names,
            [
                "hash", "write", "sync", "rename", "load", "parse", "submit", "other"
            ]
        );
        for (i, p) in SavePhase::ALL.iter().enumerate() {
            assert_eq!(*p as usize, i, "the array index is the order");
        }
    }
}
