//! `not_local_list`, `hydrate` and `hydrate_cancel` (ADR-0018 brief C; FR-VLT-12).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serat_core::VaultPath;

use super::AppState;
use super::not_local_tests::{cloud, cloud_with, local_in_index, opens, wait_until};
use crate::ipc::{
    HydrateArgs, Hydrated, HydrationProgress, IndexRead, IpcError, NotLocalEntry, NotLocalList,
    NotLocalListArgs, TreeEntryKind,
};

fn file(path: &str) -> HydrateArgs {
    HydrateArgs {
        path: path.to_owned(),
    }
}

fn list(state: &AppState, offset: u32, limit: u32) -> NotLocalList {
    match state
        .not_local_list(NotLocalListArgs { offset, limit })
        .expect("list")
    {
        IndexRead::Ready { value } => value,
        IndexRead::NotReady { state } => panic!("not ready: {state:?}"),
    }
}

type Log = Arc<Mutex<Vec<(Instant, HydrationProgress)>>>;

fn progress(state: &AppState) -> Log {
    let log = Log::default();
    let sink = Arc::clone(&log);
    state.events.install_hydrating(move |event| {
        sink.lock()
            .expect("log")
            .push((Instant::now(), event.clone()));
    });
    log
}

#[test]
fn the_list_holds_the_online_only_rows_and_agrees_with_the_status() {
    let cloud = cloud("list");
    let state = &cloud.state;
    wait_until("count 2", || state.index_status().not_local == Some(2));
    let note = NotLocalEntry {
        path: "cold.md".to_owned(),
        size: 7,
        kind: TreeEntryKind::Note,
    };
    let asset = NotLocalEntry {
        path: "cold.pdf".to_owned(),
        size: 4,
        kind: TreeEntryKind::Asset,
    };
    let before = opens(state);

    let all = list(state, 0, u32::MAX);

    assert_eq!(Some(all.total), state.index_status().not_local);
    assert_eq!(all.entries, vec![note.clone(), asset.clone()]);
    assert_eq!(list(state, 1, 500).entries, vec![asset]);
    let first = list(state, 0, 1);
    assert_eq!((first.total, first.entries), (2, vec![note]));
    assert!(list(state, 2, 500).entries.is_empty());
    assert_eq!(opens(state), before, "listing downloads nothing");
}

#[test]
fn a_page_holds_at_most_500_entries() {
    let cloud = cloud("cap");
    let paths: Vec<VaultPath> = (0..501)
        .map(|i| {
            let name = format!("n{i:03}.md");
            std::fs::write(cloud.dir.join(&name), "x").expect("fixture");
            VaultPath::new(&name).expect("path")
        })
        .collect();
    let indexer = Arc::clone(&cloud.state.open_lock().as_ref().expect("open").indexer);
    indexer.index_paths(&paths);
    wait_until("503 rows", || list(&cloud.state, 0, 0).total == 503);

    assert_eq!(list(&cloud.state, 0, u32::MAX).entries.len(), 500);
    assert_eq!(list(&cloud.state, 0, 501).entries.len(), 500);
    assert_eq!(list(&cloud.state, 500, 500).entries.len(), 3);
}

#[test]
fn a_file_that_arrives_after_a_cancel_is_queued_and_indexed() {
    let release = Arc::new(AtomicBool::new(false));
    let blocked = Arc::new(AtomicBool::new(false));
    let (go, reached) = (Arc::clone(&release), Arc::clone(&blocked));
    let cloud = cloud_with("late", move |hooks| {
        hooks.after_download = None;
        // Blocked with bytes already read: the file is open and arriving.
        hooks.hydrate_chunk = Some(Arc::new(move |bytes| {
            if bytes > 0 {
                reached.store(true, Ordering::SeqCst);
                while !go.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }));
    });
    let state = &cloud.state;
    let queue = state.open_lock().as_ref().expect("open").walk.queue();
    let queued = queue.stats().accepted;

    let answer = std::thread::scope(|scope| {
        let download = scope.spawn(|| state.hydrate(file("cold.md")));
        wait_until("the read", || blocked.load(Ordering::SeqCst));
        state.hydrate_cancel(file("cold.md")).expect("cancel");
        download.join().expect("join")
    });
    assert!(
        matches!(answer, Err(IpcError::NotLocal { .. })),
        "{answer:?}"
    );
    assert_eq!(queue.stats().accepted, queued);

    // The sync client delivers, then the blocked read returns.
    cloud.freed.store(false, Ordering::SeqCst);
    release.store(true, Ordering::SeqCst);

    wait_until("queued", || queue.stats().accepted == queued + 1);
    wait_until("a local row", || {
        local_in_index(&cloud, "cold.md") == Some(true)
    });
}

#[test]
fn a_hydrate_that_registers_after_the_close_cancelled_downloads_nothing() {
    let cloud = cloud("closing");
    let state = &cloud.state;
    let hydrations = Arc::clone(&state.open_lock().as_ref().expect("open").hydrations);
    let before = opens(state);
    // What the close does, between a command's look-up of the vault and its download.
    hydrations.cancel_all();

    assert_eq!(
        state.hydrate(file("cold.md")),
        Err(IpcError::NotLocal {
            path: "cold.md".to_owned()
        })
    );
    assert_eq!(opens(state), before);
}

#[test]
fn hydrate_downloads_answers_and_leaves_indexing_to_the_watcher_queue() {
    let cloud = cloud("command");
    let state = &cloud.state;
    let events = progress(state);
    let changed = Arc::new(AtomicBool::new(false));
    let saw = Arc::clone(&changed);
    state
        .events
        .install_changed(move |_| saw.store(true, Ordering::SeqCst));
    let (queue, commits) = {
        let guard = state.open_lock();
        let open = guard.as_ref().expect("open");
        let handle = open.index_handle.lock().expect("slot");
        (
            open.walk.queue(),
            handle.as_ref().expect("handle").commit_gate(),
        )
    };
    let queued = queue.stats().accepted;
    // With commits held, an inline index would leave the command waiting or the row
    // already written.
    let held = commits.hold();

    let answer = state.hydrate(file("cold.md"));

    assert_eq!(answer, Ok(Hydrated { size: 7 }));
    assert_eq!(queue.stats().accepted, queued + 1);
    assert_eq!(local_in_index(&cloud, "cold.md"), Some(false));
    changed.store(false, Ordering::SeqCst);
    drop(held);
    wait_until("index://changed", || changed.load(Ordering::SeqCst));
    wait_until("a local row", || {
        local_in_index(&cloud, "cold.md") == Some(true)
    });
    wait_until("count 1", || state.index_status().not_local == Some(1));
    assert_eq!(list(state, 0, 500).total, 1);

    let events = events.lock().expect("log");
    let first = &events.first().expect("a start").1;
    let last = &events.last().expect("an end").1;
    assert_eq!((first.done, first.bytes_so_far), (false, Some(0)));
    assert_eq!((last.done, last.bytes_so_far), (true, Some(7)));
    assert_eq!(last.path, "cold.md");
    assert!(
        events.iter().all(|(_, e)| e.total_bytes == Some(7)),
        "{events:?}"
    );
}

#[test]
fn a_metadata_size_of_zero_leaves_total_bytes_off_the_event() {
    let cloud = cloud("no-size");
    std::fs::write(cloud.dir.join("empty.pdf"), "").expect("fixture");
    let events = progress(&cloud.state);

    assert_eq!(
        cloud.state.hydrate(file("empty.pdf")),
        Ok(Hydrated { size: 0 })
    );

    let events = events.lock().expect("log");
    assert!(!events.is_empty());
    for (_, event) in events.iter() {
        assert_eq!(event.total_bytes, None, "{events:?}");
        let wire = serde_json::to_value(event).expect("json");
        assert!(wire.get("total_bytes").is_none(), "{wire}");
    }
}

#[test]
fn progress_is_reported_at_most_every_100_ms() {
    let cloud = cloud_with("paced", |hooks| {
        hooks.hydrate_chunk = Some(Arc::new(|_| {
            std::thread::sleep(Duration::from_millis(70));
        }));
    });
    std::fs::write(cloud.dir.join("cold.pdf"), vec![0u8; 5 * 64 * 1024]).expect("fixture");
    let events = progress(&cloud.state);

    cloud.state.hydrate(file("cold.pdf")).expect("hydrate");

    let events = events.lock().expect("log");
    let running: Vec<_> = events.iter().filter(|(_, e)| !e.done).collect();
    assert!(running.len() >= 3, "{events:?}");
    for pair in running.windows(2) {
        // The sink stamps after the send, so allow for that jitter.
        assert!(
            pair[1].0 - pair[0].0 >= Duration::from_millis(90),
            "{events:?}"
        );
    }
    assert_eq!(events.iter().filter(|(_, e)| e.done).count(), 1);
}

#[test]
fn cancel_answers_while_the_read_is_blocked_and_leaves_the_row_not_local() {
    let release = Arc::new(AtomicBool::new(false));
    let blocked = Arc::new(AtomicBool::new(false));
    let (go, reached) = (Arc::clone(&release), Arc::clone(&blocked));
    let cloud = cloud_with("cancel", move |hooks| {
        hooks.after_download = None;
        hooks.hydrate_chunk = Some(Arc::new(move |_| {
            reached.store(true, Ordering::SeqCst);
            while !go.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }));
    });
    let state = &cloud.state;
    let events = progress(state);
    let queue = state.open_lock().as_ref().expect("open").walk.queue();
    let queued = queue.stats().accepted;
    let before = opens(state);

    let answer = std::thread::scope(|scope| {
        let download = scope.spawn(|| state.hydrate(file("cold.md")));
        wait_until("the read", || blocked.load(Ordering::SeqCst));
        state.hydrate_cancel(file("cold.md")).expect("cancel");
        download.join().expect("join")
    });
    release.store(true, Ordering::SeqCst);

    assert_eq!(
        answer,
        Err(IpcError::NotLocal {
            path: "cold.md".to_owned()
        })
    );
    assert_eq!(queue.stats().accepted, queued);
    assert_eq!(local_in_index(&cloud, "cold.md"), Some(false));
    let events = events.lock().expect("log");
    assert!(events.last().expect("an end").1.done);
    // The size was on the first event, sent while no byte had been read.
    let first = &events.first().expect("a start").1;
    assert_eq!((first.bytes_so_far, first.total_bytes), (Some(0), Some(7)));
    drop(events);
    // Abandoned before the open: the released reader opens nothing.
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(opens(state), before);
    assert_eq!(state.hydrate_cancel(file("cold.md")), Ok(()));
}

#[test]
fn a_file_still_online_only_after_the_read_is_not_local() {
    let cloud = cloud_with("still", |hooks| hooks.after_download = None);
    assert_eq!(
        cloud.state.hydrate(file("cold.md")),
        Err(IpcError::NotLocal {
            path: "cold.md".to_owned()
        })
    );
}

#[test]
fn hydrate_refuses_what_is_not_a_vault_file() {
    let cloud = cloud("contained");
    let state = &cloud.state;
    let before = opens(state);
    for bad in ["../out.md", "/etc/passwd", ".serat/index.db"] {
        assert!(
            matches!(
                state.hydrate(file(bad)),
                Err(IpcError::PathEscapesVault { .. } | IpcError::NotFound { .. })
            ),
            "{bad}"
        );
    }
    assert!(matches!(
        state.hydrate(file("../out.md")),
        Err(IpcError::PathEscapesVault { .. })
    ));
    for missing in [".git/config", ".git", "gone.md"] {
        assert!(
            matches!(
                state.hydrate(file(missing)),
                Err(IpcError::NotFound { .. } | IpcError::PathEscapesVault { .. })
            ),
            "{missing}"
        );
    }
    assert_eq!(opens(state), before);
}

/// No test seam: what a platform with no locality signal does (A-09).
#[cfg(not(any(windows, target_os = "macos")))]
#[test]
fn without_a_signal_hydrate_does_nothing_and_the_list_is_empty() {
    use super::OpenHooks;
    use crate::cli::Boot;
    use crate::ipc::{IndexState, OpenVaultArgs};
    use crate::settings::Settings;
    use crate::startup::Startup;

    let dir = crate::test_temp_dir().join(format!("serat-no-signal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("fixture");
    std::fs::write(dir.join("warm.md"), "# Warm\n").expect("fixture");
    let dir = crate::TestDir::new(dir);
    let state = AppState::with_settings(
        Arc::new(Startup::begin()),
        Boot::default(),
        Settings::default(),
    )
    .with_walk_gate(Duration::ZERO)
    .with_open_hooks(OpenHooks::default());
    state
        .open_vault(OpenVaultArgs {
            root: dir.display().to_string(),
        })
        .expect("open");
    wait_until("Ready", || {
        matches!(state.index_status().state, IndexState::Ready { .. })
    });
    let events = progress(&state);
    let queue = state.open_lock().as_ref().expect("open").walk.queue();
    let (queued, before) = (queue.stats().accepted, opens(&state));

    assert_eq!(state.hydrate(file("warm.md")), Ok(Hydrated { size: 7 }));
    assert_eq!((queue.stats().accepted, opens(&state)), (queued, before));
    assert!(events.lock().expect("log").is_empty());
    let page = list(&state, 0, 500);
    assert_eq!((page.total, page.entries), (0, Vec::new()));
}
