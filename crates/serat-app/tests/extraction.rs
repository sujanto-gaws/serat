//! The extraction queue through the real open path (task #294; FR-BIN-07, FR-BIN-08,
//! FR-BIN-10, NFR-REL-03, NFR-USE-03; ADR-0024 decisions 2 and 4). The worker is the
//! test child of serat-extract-worker, which parses nothing: one block per line. A
//! test binary of its own, because it spawns processes (#189).
#![cfg(target_os = "linux")]
// Reads here are of /proc and the index, never a vault file (clippy.toml).
#![allow(clippy::disallowed_methods)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags};
use serat_app::cli::Boot;
use serat_app::ipc::{ExtractionReason, ExtractionStatus, IndexState, IndexStatus, OpenVaultArgs};
use serat_app::settings::Settings;
use serat_app::startup::Startup;
use serat_app::state::AppState;
use serat_extract::contract::Format;

const WAIT: Duration = Duration::from_secs(30);

fn test_child() -> &'static Path {
    static CHILD: OnceLock<PathBuf> = OnceLock::new();
    CHILD.get_or_init(|| {
        let name = "serat-extract-spike";
        let mut build = Command::new(env!("CARGO"));
        build
            .args(["build", "-p", "serat-extract-worker", "--bin", name])
            .arg("--message-format=json")
            .current_dir(env!("CARGO_MANIFEST_DIR"));
        if !cfg!(debug_assertions) {
            build.arg("--release");
        }
        let out = build.output().expect("cargo runs");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|message| message["target"]["name"] == name)
            .find_map(|message| message["executable"].as_str().map(PathBuf::from))
            .expect("the binary's path")
    })
}

struct Rig {
    dir: tempfile::TempDir,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir(dir.path().join("vault")).expect("vault");
        let rig = Self { dir };
        rig.write("note.md", "# note\n");
        rig
    }

    fn vault(&self) -> PathBuf {
        self.dir.path().join("vault")
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.vault().join(name), text).expect("write");
    }

    /// A worker directory in which every format behaves as `mode`.
    fn workers(&self, mode: &str) -> PathBuf {
        let dir = self.dir.path().join("workers").join(mode);
        if !dir.exists() {
            std::fs::create_dir_all(&dir).expect("workers");
            for format in Format::ALL {
                std::os::unix::fs::symlink(test_child(), dir.join(format.worker_name()))
                    .expect("link");
            }
        }
        dir
    }

    fn open(&self, workers: PathBuf) -> App {
        let state = AppState::with_settings(
            Arc::new(Startup::begin()),
            Boot::default(),
            Settings::default(),
        )
        .with_walk_gate(Duration::ZERO)
        .with_worker_dir(workers);
        let seen: Arc<Mutex<Vec<IndexStatus>>> = Arc::default();
        let log = Arc::clone(&seen);
        state
            .events
            .install(move |status| log.lock().expect("log").push(status.clone()));
        state
            .open_vault(OpenVaultArgs {
                root: self.vault().display().to_string(),
            })
            .expect("open");
        App { state, seen }
    }

    /// `(extract_state, text)` of an asset, the blocks joined by `|`.
    fn asset(&self, name: &str) -> Option<(String, String)> {
        let db = self.vault().join(".serat/index.db");
        let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
        let (id, state): (i64, String) = conn
            .query_row(
                "SELECT n.id, a.extract_state FROM assets a JOIN notes n ON n.id = a.note_id
                  WHERE n.path = ?1",
                [name],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .ok()?;
        let mut statement = conn
            .prepare("SELECT text FROM blocks WHERE note_id = ?1 ORDER BY ord")
            .ok()?;
        let text: Vec<String> = statement
            .query_map([id], |row| row.get(0))
            .ok()?
            .collect::<Result<_, _>>()
            .ok()?;
        Some((state, text.join("|")))
    }

    fn wait_asset(&self, name: &str, state: &str) -> String {
        wait_until(&format!("{name} to be {state}"), || {
            self.asset(name).is_some_and(|(s, _)| s == state)
        });
        self.asset(name).expect("asset").1
    }
}

struct App {
    state: AppState,
    seen: Arc<Mutex<Vec<IndexStatus>>>,
}

impl App {
    fn wait_extraction(&self, want: ExtractionStatus) {
        wait_until(&format!("extraction {want:?}"), || {
            self.state.index_status().extraction.as_ref() == Some(&want)
        });
        wait_until("the event", || {
            self.seen
                .lock()
                .expect("log")
                .iter()
                .any(|status| status.extraction.as_ref() == Some(&want))
        });
    }
}

fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !ok() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Processes run from `dir`.
fn children(dir: &Path) -> usize {
    std::fs::read_dir("/proc")
        .expect("/proc")
        .flatten()
        .filter_map(|entry| std::fs::read(entry.path().join("cmdline")).ok())
        .filter(|cmdline| {
            let argv0 = cmdline.split(|&b| b == 0).next().unwrap_or_default();
            argv0.starts_with(dir.as_os_str().as_encoded_bytes())
        })
        .count()
}

const MISSING: ExtractionStatus = ExtractionStatus::Unavailable {
    reason: ExtractionReason::WorkersMissing,
};

#[test]
fn the_queue_starts_once_ready_and_a_rebuild_gets_a_new_one() {
    let rig = Rig::new();
    rig.write("a.pdf", "first line\nsecond line\n");
    let app = rig.open(rig.workers("ok"));
    assert_eq!(
        rig.wait_asset("a.pdf", "extracted"),
        "first line|second line"
    );
    app.wait_extraction(ExtractionStatus::On);
    {
        // Nothing is said of extraction while the first pass builds the index.
        let seen = app.seen.lock().expect("log");
        assert!(
            seen.iter()
                .any(|s| matches!(s.state, IndexState::Rebuilding { .. }))
        );
        let first = seen
            .iter()
            .position(|s| s.extraction.is_some())
            .expect("told");
        assert!(matches!(seen[first].state, IndexState::Ready { .. }));
        assert!(
            seen[..first]
                .iter()
                .any(|s| matches!(s.state, IndexState::Ready { .. }))
        );
    }

    app.state.rebuild_index().expect("rebuild");
    rig.write("b.pdf", "after the rebuild\n");
    assert_eq!(rig.wait_asset("b.pdf", "extracted"), "after the rebuild");
    app.state.close_vault();

    // A warm open starts it at the end of the catch-up.
    rig.write("c.pdf", "while closed\n");
    let app = rig.open(rig.workers("ok"));
    assert_eq!(rig.wait_asset("c.pdf", "extracted"), "while closed");
    app.wait_extraction(ExtractionStatus::On);
    app.state.close_vault();
}

#[test]
fn closing_the_vault_kills_the_workers() {
    let rig = Rig::new();
    rig.write("a.pdf", "never answered\n");
    let workers = rig.workers("hang");
    let app = rig.open(workers.clone());
    wait_until("a worker", || children(&workers) > 0);
    let closing = Instant::now();
    app.state.close_vault();
    assert!(
        closing.elapsed() < Duration::from_secs(5),
        "{:?}",
        closing.elapsed()
    );
    assert_eq!(children(&workers), 0);
    assert_eq!(rig.asset("a.pdf").expect("row").0, "pending");
}

#[test]
fn with_no_worker_the_state_says_so_and_cached_text_is_still_served() {
    let rig = Rig::new();
    rig.write("a.pdf", "cached line\n");
    let app = rig.open(rig.workers("ok"));
    rig.wait_asset("a.pdf", "extracted");
    app.state.close_vault();

    // The index goes; the cache stays.
    for name in ["index.db", "index.db-wal", "index.db-shm"] {
        let _ = std::fs::remove_file(rig.vault().join(".serat").join(name));
    }
    rig.write("b.pdf", "not cached\n");
    let app = rig.open(rig.dir.path().join("no-such-directory"));
    app.wait_extraction(MISSING);
    assert_eq!(rig.wait_asset("a.pdf", "extracted"), "cached line");
    assert_eq!(rig.wait_asset("b.pdf", "unavailable"), "");
    app.state.close_vault();
}

#[test]
fn a_platform_that_cannot_confine_a_worker_is_reported_off() {
    let rig = Rig::new();
    rig.write("a.pdf", "text\n");
    let app = rig.open(rig.workers("unconfinable"));
    app.wait_extraction(ExtractionStatus::Off {
        reason: ExtractionReason::ConfinementUnavailable,
        // The stand-in worker says no more than the kind.
        detail: None,
    });
    assert_eq!(rig.asset("a.pdf").expect("row").0, "pending");
    app.state.close_vault();
}

#[test]
fn the_cache_is_cleaned_once_idle_at_open_daily_and_at_close() {
    let rig = Rig::new();
    rig.write("a.pdf", "text\n");
    // An entry directory of a superseded version goes at any clean-up.
    let old = rig.vault().join(".serat/extract/v1/pdf-0");
    let plant = || std::fs::create_dir_all(old.join("ab")).expect("plant");
    plant();
    let app = rig.open(rig.workers("ok"));
    wait_until("the clean-up at open", || !old.exists());
    app.state.close_vault();

    // Cleaned today: not again at open, but again at close.
    plant();
    rig.write("b.pdf", "more\n");
    let stamp = rig.vault().join(".serat/extract/cleaned");
    let stamped = || {
        std::fs::metadata(&stamp)
            .and_then(|m| m.modified())
            .expect("stamp")
    };
    let before = stamped();
    let app = rig.open(rig.workers("ok"));
    rig.wait_asset("b.pdf", "extracted");
    assert_eq!(stamped(), before, "a second clean-up at open within a day");
    app.state.close_vault();
    // Not waited for: `close_vault` returns after the clean-up it owes, and nothing
    // runs it later, so a wait here could only hide a close that did not.
    assert!(
        !old.exists(),
        "no clean-up at close: a.pdf {:?}, b.pdf {:?}",
        rig.asset("a.pdf"),
        rig.asset("b.pdf")
    );
}
