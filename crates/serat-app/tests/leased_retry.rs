//! A rebuild skips a file another process holds a lease on, and nothing says when the
//! lease ends, so the file is read again later (task #388; NFR-REL-01). Needs `python3`.
//! A binary of its own because it spawns (see `src/spawn_guard_tests.rs`).
#![cfg(target_os = "linux")]

use std::io::BufRead as _;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serat_app::cli::Boot;
use serat_app::ipc::{IndexRead, NotePathArgs, OpenVaultArgs};
use serat_app::settings::Settings;
use serat_app::startup::Startup;
use serat_app::state::AppState;

/// Gives the lease up after 8 s and keeps the file open, so no event is raised.
const HOLD: &str = "
import fcntl, os, signal, sys, time
signal.signal(signal.SIGIO, signal.SIG_IGN)
fd = os.open(sys.argv[1], os.O_RDWR)
fcntl.fcntl(fd, fcntl.F_SETLEASE, fcntl.F_WRLCK)
print('held', flush=True)
time.sleep(8)
fcntl.fcntl(fd, fcntl.F_SETLEASE, fcntl.F_UNLCK)
print('released', flush=True)
time.sleep(60)
";

fn linked(state: &AppState) -> Option<bool> {
    match state.backlinks(NotePathArgs {
        path: "other.md".into(),
    }) {
        Ok(IndexRead::Ready { value }) => Some(value.iter().any(|b| b.source_path == "leased.md")),
        _ => None,
    }
}

fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !ok() {
        assert!(Instant::now() < deadline, "no {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_file_skipped_for_a_lease_is_indexed_when_it_is_tried_again() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("other.md"), "# Other\n").expect("write");
    std::fs::write(dir.path().join("leased.md"), "[[other]]\n").expect("write");
    let state = AppState::with_settings(
        Arc::new(Startup::begin()),
        Boot::default(),
        Settings::default(),
    );
    state
        .open_vault(OpenVaultArgs {
            root: dir.path().display().to_string(),
        })
        .expect("open");
    wait_until("index", || linked(&state) == Some(true));
    // Let the open's catch-up end, so that only the rebuild reads the leased file.
    std::thread::sleep(Duration::from_secs(1));

    let mut holder = Command::new("python3")
        .args(["-I", "-c", HOLD])
        .arg(dir.path().join("leased.md"))
        .stdout(Stdio::piped())
        .spawn()
        .expect("python3");
    let mut lines = std::io::BufReader::new(holder.stdout.take().expect("stdout")).lines();
    assert_eq!(lines.next().expect("line").expect("read"), "held");

    state.rebuild_index().expect("rebuild");
    assert_eq!(linked(&state), Some(false), "read while leased");
    assert_eq!(lines.next().expect("line").expect("read"), "released");
    assert_eq!(linked(&state), Some(false), "something else read it");

    state.retry_leased_files(Duration::ZERO);
    wait_until("retried note", || linked(&state) == Some(true));
    let _ = holder.kill();
    let _ = holder.wait();
    state.close_vault();
}
