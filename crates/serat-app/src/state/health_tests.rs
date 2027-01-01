//! A damaged index, and an index that is behind, end to end (#423, TC-219, TC-220,
//! TC-241; FR-VLT-04, NFR-REL-01, NFR-USE-01, C-02, ADR-0015). Damage is injected: the
//! file stays sound.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::rebuild_tests::saving_editor;
use super::{AppState, OpenHooks, index_dir_for};
use serat_core::{IndexOp, IndexWriter as _, VaultPath};

use crate::cli::Boot;
use crate::consumer::Indexer;
use crate::ipc::{BehindCause, IndexState, IndexStatus, OpenVaultArgs, RebuildReason};
use crate::settings::Settings;
use crate::startup::Startup;

type Log = Arc<Mutex<Vec<IndexStatus>>>;

fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !ok() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn args(dir: &Path) -> OpenVaultArgs {
    OpenVaultArgs {
        root: dir.display().to_string(),
    }
}

fn ready(state: &AppState) -> bool {
    matches!(state.index_status().state, IndexState::Ready { .. })
}

fn opened_with(name: &str, hooks: OpenHooks) -> (Arc<AppState>, crate::TestDir, Log) {
    let dir = crate::test_temp_dir().join(format!("serat-health-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("fixture");
    std::fs::write(dir.join("a.md"), "# a\n").expect("fixture");
    let dir = crate::TestDir::new(dir);
    let state = AppState::with_settings(
        Arc::new(Startup::begin()),
        Boot::default(),
        Settings::default(),
    )
    .with_walk_gate(Duration::ZERO)
    .with_open_hooks(hooks);
    let state = Arc::new(state);
    saving_editor(&state);
    let log = Log::default();
    let sink = Arc::clone(&log);
    state
        .events
        .install(move |status| sink.lock().expect("log").push(status.clone()));
    open(&state, &dir);
    (state, dir, log)
}

fn open(state: &AppState, dir: &Path) {
    state.open_vault(args(dir)).expect("open");
    wait_until("Ready", || ready(state));
}

fn indexer(state: &AppState) -> Arc<Indexer> {
    Arc::clone(&state.open_lock().as_ref().expect("open").indexer)
}

/// A consumer's read meets damage.
fn damage_read(state: &AppState) {
    let indexer = indexer(state);
    indexer.fail_next_round(serat_core::IndexError::Corrupt {
        message: "injected".to_owned(),
    });
    indexer.owe_rescan_after_rebuild();
}

/// The writer meets damage committing a change.
fn damage_write(state: &AppState, dir: &Path) {
    {
        let guard = state.open_lock();
        let open = guard.as_ref().expect("open");
        let slot = open.index_handle.lock().expect("slot");
        // SQLITE_CORRUPT.
        slot.as_ref()
            .expect("a handle")
            .fault_injector()
            .fail_every_commit_with(11);
    }
    std::fs::write(dir.join("a.md"), "# a, changed\n").expect("write");
}

fn rebuilds(log: &Log) -> usize {
    let mut count = 0;
    let mut in_one = false;
    for status in log.lock().expect("log").iter() {
        let now = matches!(
            status.state,
            IndexState::Rebuilding {
                reason: RebuildReason::Corrupt,
                ..
            }
        );
        count += usize::from(now && !in_one);
        in_one = now;
    }
    count
}

fn behind(state: &AppState) -> Option<BehindCause> {
    state.index_status().behind
}

fn database(dir: &Path) -> PathBuf {
    let root = std::fs::canonicalize(dir).expect("root");
    serat_index::index_path(&index_dir_for(&root))
}

/// What a close left in the index: `index_meta.state` and `clean_close`.
fn left(dir: &Path) -> (String, i64) {
    let conn = rusqlite::Connection::open(database(dir)).expect("db");
    conn.query_row("SELECT state, clean_close FROM index_meta", [], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })
    .expect("meta")
}

/// TC-219: one rebuild, then `behind: other`; a new opening starts over.
fn damage_is_rebuilt_once(name: &str, damage: impl Fn(&AppState, &Path)) {
    let (state, dir, log) = opened_with(name, OpenHooks::default());
    damage(&state, &dir);
    wait_until("the rebuild", || rebuilds(&log) == 1 && ready(&state));
    assert_eq!(behind(&state), None);

    damage(&state, &dir);
    wait_until("behind", || behind(&state) == Some(BehindCause::Other));
    assert_eq!(rebuilds(&log), 1);
    assert!(ready(&state));

    // The handle was distrusted: the next opening rebuilds before anything meets damage.
    state.close_vault();
    assert_eq!(left(&dir), ("building".to_owned(), 0));
    open(&state, &dir);
    assert_eq!(behind(&state), None);
    damage(&state, &dir);
    wait_until("another rebuild", || rebuilds(&log) == 2 && ready(&state));
    state.close_vault();
}

#[test]
fn damage_met_by_a_read_is_rebuilt_once_in_an_opening() {
    damage_is_rebuilt_once("read", |state, _| damage_read(state));
}

#[test]
fn damage_met_by_the_writer_is_rebuilt_once_in_an_opening() {
    damage_is_rebuilt_once("writer", damage_write);
}

/// TC-219: a rebuild that fails leaves `Unavailable`, and *Try again* starts afresh.
#[test]
fn a_damage_rebuild_that_fails_leaves_try_again() {
    let (state, dir, log) = opened_with("fails", OpenHooks::default());
    let id = state.index_status().vault_id;
    let refused = serat_index::rebuild::refuse_builds(&database(&dir));
    damage_read(&state);
    wait_until("Unavailable", || {
        matches!(state.index_status().state, IndexState::Unavailable { .. })
    });
    assert_eq!(behind(&state), None);
    drop(refused);
    state
        .retry_index(&crate::ipc::RetryIndexArgs { vault_id: id })
        .expect("try again");
    wait_until("Ready again", || ready(&state));
    damage_read(&state);
    wait_until("rebuilt once more", || rebuilds(&log) == 2 && ready(&state));
    state.close_vault();
}

/// Rule 5: a rebuild that keeps the old index says `behind: other` at once. Waits the
/// whole 10 s a rebuild gives a reader.
#[test]
fn a_damage_rebuild_that_keeps_the_index_says_behind_at_once() {
    let (state, dir, _log) = opened_with("kept", OpenHooks::default());
    let held = serat_index::Reader::open(&database(&dir)).expect("reader");
    damage_read(&state);
    wait_until("behind", || behind(&state) == Some(BehindCause::Other));
    assert!(ready(&state));
    drop(held);
    state.close_vault();
    assert_eq!(left(&dir), ("building".to_owned(), 0));
}

/// TC-241: the vault closes before the rebuild has the handle.
#[test]
fn damage_is_remembered_when_the_vault_closes_before_the_rebuild() {
    let (reach, reached) = channel();
    let (release, released) = channel::<()>();
    let (released, reached): (Mutex<Receiver<()>>, _) = (Mutex::new(released), reached);
    let hooks = OpenHooks {
        before_damage_rebuild: Some(Arc::new(move || {
            reach.send(()).expect("the test is waiting");
            let _ = released.lock().expect("released").recv();
        })),
        ..OpenHooks::default()
    };
    let (state, dir, log) = opened_with("closes-first", hooks);
    damage_read(&state);
    reached
        .recv_timeout(Duration::from_secs(60))
        .expect("the rebuild is asked for");
    state.close_vault();
    assert_eq!(left(&dir), ("building".to_owned(), 0));
    drop(release);
    // The held thread lets go of the hook, and finds nothing to rebuild.
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(left(&dir), ("building".to_owned(), 0));
    assert_eq!(rebuilds(&log), 0);

    log.lock().expect("log").clear();
    open(&state, &dir);
    assert!(log.lock().expect("log").iter().any(|s| matches!(
        s.state,
        IndexState::Rebuilding {
            reason: RebuildReason::Interrupted,
            ..
        }
    )));
    state.close_vault();
}

/// TC-220: said after 10 s, sent with its cause, and sent again without it at the end.
#[test]
fn behind_is_sent_when_it_changes() {
    let (state, dir, log) = opened_with("status", OpenHooks::default());
    let (faults, writer) = {
        let guard = state.open_lock();
        let slot = guard
            .as_ref()
            .expect("open")
            .index_handle
            .lock()
            .expect("slot");
        let handle = slot.as_ref().expect("a handle");
        (handle.fault_injector(), handle.writer_status())
    };
    // Stopped, so that nothing is behind until the clock is moved.
    indexer(&state).stop_clock();
    // SQLITE_FULL.
    faults.fail_every_commit_with(13);
    std::fs::write(dir.join("a.md"), "# a, changed\n").expect("write");
    wait_until("a held batch", || writer.holding());
    assert_eq!(behind(&state), None);

    let sent = || {
        let log = log.lock().expect("log");
        log.iter().filter_map(|s| s.behind).collect::<Vec<_>>()
    };
    // Far past ten seconds after the writer's own stamp.
    indexer(&state).advance(Duration::from_secs(3600));
    wait_until("behind", || behind(&state).is_some());
    assert_eq!(sent().first(), Some(&BehindCause::DiskFull));

    faults.stop_failing();
    wait_until("no longer behind", || {
        behind(&state).is_none()
            && log
                .lock()
                .expect("log")
                .last()
                .is_some_and(|s| s.behind.is_none())
    });
    state.close_vault();
}

/// TC-216: a close while a batch is held does not wait for the cause to end, which here
/// never does, and does not mark the close clean. How long it takes is not measured: the
/// bound only tells a close that waits for the batch from one that does not.
#[test]
fn a_close_while_a_batch_is_held_ends_and_is_not_marked_clean() {
    let (state, dir, _log) = opened_with("close-held", OpenHooks::default());
    let (faults, writer) = {
        let guard = state.open_lock();
        let slot = guard
            .as_ref()
            .expect("open")
            .index_handle
            .lock()
            .expect("slot");
        let handle = slot.as_ref().expect("a handle");
        (handle.fault_injector(), handle.writer_status())
    };
    faults.fail_every_commit_with(13);
    std::fs::write(dir.join("a.md"), "# a, changed\n").expect("write");
    wait_until("a held batch", || writer.holding());

    let (closed, ended) = channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            state.close_vault();
            let _ = closed.send(());
        });
        ended
            .recv_timeout(Duration::from_secs(60))
            .expect("the close waits for the held batch");
    });
    assert_eq!(left(&dir).1, 0, "clean_close");
}

/// TC-242: *Try again* starts afresh, however long the old waits had grown.
#[test]
fn try_again_forgets_the_wait_and_the_time_behind() {
    let (state, dir, log) = opened_with("afresh", OpenHooks::default());
    let id = state.index_status().vault_id;
    let indexer = indexer(&state);
    indexer.stop_clock();
    indexer.fail_walks(true);
    indexer.owe_rescan_after_rebuild();
    // The watcher may ask for a rescan beside the owed one, and so double the wait before
    // it is seen: the later steps are made from the value read.
    wait_until("failing", || indexer.failing_wait().is_some());
    loop {
        let wait = indexer.failing_wait().expect("failing");
        if wait == Duration::from_secs(60) {
            break;
        }
        indexer.advance(wait);
        wait_until("the next try", || indexer.failing_wait() != Some(wait));
    }
    indexer.advance(Duration::from_secs(10));
    wait_until("behind", || behind(&state) == Some(BehindCause::Other));

    let refused = serat_index::rebuild::refuse_builds(&database(&dir));
    state.rebuild_index().expect_err("refused");
    drop(refused);
    log.lock().expect("log").clear();
    state
        .retry_index(&crate::ipc::RetryIndexArgs { vault_id: id })
        .expect("try again");
    wait_until("Ready", || ready(&state));
    wait_until("the new failure", || {
        indexer
            .failing_wait()
            .is_some_and(|wait| wait < Duration::from_secs(60))
    });
    let wait = indexer.failing_wait().expect("failing");
    let nine = Duration::from_secs(9);
    assert!(wait <= nine, "the new failure waits {wait:?}");
    indexer.advance(nine);
    wait_until("a try after nine seconds", || {
        indexer.failing_wait() != Some(wait)
    });
    assert!(
        log.lock().expect("log").iter().all(|s| s.behind.is_none()),
        "behind was sent within ten seconds of the new failure"
    );
    indexer.advance(Duration::from_secs(1));
    wait_until("behind again", || {
        behind(&state) == Some(BehindCause::Other)
    });
    state.close_vault();
}

/// A hook that says it was reached and waits to be let go.
fn held_at() -> (Arc<dyn Fn() + Send + Sync>, Receiver<()>, Sender<()>) {
    let (reach, reached) = channel();
    let (release, released) = channel::<()>();
    let released = Mutex::new(released);
    let hook: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        reach.send(()).expect("the test is waiting");
        let _ = released.lock().expect("released").recv();
    });
    (hook, reached, release)
}

fn arrives(reached: &Receiver<()>) {
    reached
        .recv_timeout(Duration::from_secs(60))
        .expect("not reached");
}

/// The damage thread's rebuild finds another writer in the slot: that index has been dealt
/// with, and is not rebuilt a second time.
#[test]
fn damage_dealt_with_meanwhile_is_not_rebuilt_again() {
    let (before, reached, release) = held_at();
    let (done, finished) = channel();
    let done = Mutex::new(done);
    let hooks = OpenHooks {
        before_damage_rebuild: Some(before),
        after_damage_rebuild: Some(Arc::new(move || {
            done.lock().expect("done").send(()).expect("waiting");
        })),
        ..OpenHooks::default()
    };
    let (state, _dir, log) = opened_with("dealt-with", hooks);
    damage_read(&state);
    arrives(&reached);
    state.rebuild_index().expect("another rebuild");
    release.send(()).expect("release");
    arrives(&finished);
    assert_eq!(rebuilds(&log), 0, "rebuilt again");
    assert_eq!(behind(&state), None);
    assert!(ready(&state));
    state.close_vault();
}

/// A vault whose index the background check of the next opening finds damaged, opened:
/// `after_check` runs when the check has looked.
fn opened_to_be_checked(
    name: &str,
    after_check: Arc<dyn Fn() + Send + Sync>,
) -> (AppState, crate::TestDir, Log) {
    let hooks = OpenHooks {
        after_check: Some(after_check),
        ..OpenHooks::default()
    };
    let dir = crate::test_temp_dir().join(format!("serat-health-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("fixture");
    std::fs::write(dir.join("a.md"), "# a\n\n[[b]]\n").expect("fixture");
    let dir = crate::TestDir::new(dir);
    let quiet = AppState::with_settings(
        Arc::new(Startup::begin()),
        Boot::default(),
        Settings::default(),
    )
    .with_walk_gate(Duration::ZERO);
    open(&quiet, &dir);
    quiet.close_vault();
    drop(quiet);
    {
        // As a crash leaves it, with a page the check finds and an open does not read.
        let conn = rusqlite::Connection::open(database(&dir)).expect("db");
        conn.execute("UPDATE index_meta SET clean_close = 0", [])
            .expect("unclean");
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .expect("checkpoint");
        let number = |sql: &str| {
            let value: i64 = conn.query_row(sql, [], |row| row.get(0)).expect("number");
            usize::try_from(value).expect("size")
        };
        let root = number("SELECT rootpage FROM sqlite_master WHERE name = 'links'");
        let page = number("PRAGMA page_size");
        drop(conn);
        let mut bytes = std::fs::read(database(&dir)).expect("read");
        bytes[(root - 1) * page..root * page].fill(0xFF);
        std::fs::write(database(&dir), bytes).expect("damage");
    }
    let state = AppState::with_settings(
        Arc::new(Startup::begin()),
        Boot::default(),
        Settings::default(),
    )
    .with_walk_gate(Duration::ZERO)
    .with_check_timing(Duration::from_millis(100), Duration::from_millis(100))
    .with_open_hooks(hooks);
    let log = Log::default();
    let sink = Arc::clone(&log);
    state
        .events
        .install(move |status| sink.lock().expect("log").push(status.clone()));
    open(&state, &dir);
    (state, dir, log)
}

/// The same for the background index check, which then drops its problems from the status.
#[test]
fn damage_the_check_found_and_another_rebuilt_is_not_rebuilt_again() {
    let (after, reached, release) = held_at();
    let (state, _dir, log) = opened_to_be_checked("checked", after);
    arrives(&reached);
    state.rebuild_index().expect("another rebuild");
    release.send(()).expect("release");
    wait_until("the problems to go", || {
        log.lock()
            .expect("log")
            .iter()
            .any(|s| s.index_check_problems.is_some())
            && state.index_status().index_check_problems.is_none()
    });
    assert_eq!(rebuilds(&log), 0, "rebuilt again");
    state.close_vault();
}

/// Another rebuild kept the damaged index before the check asked for its own: what the check
/// found stays on the status.
#[test]
fn a_kept_index_keeps_what_the_check_found() {
    thread_local! {
        static CHECK_THREAD: std::cell::RefCell<Option<Sender<()>>> =
            const { std::cell::RefCell::new(None) };
    }
    let (held, reached, release) = held_at();
    // Dropped when the check's thread ends, which is after it has acted.
    let (alive, ended) = channel::<()>();
    let alive = Mutex::new(Some(alive));
    let after: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        CHECK_THREAD.set(alive.lock().expect("alive").take());
        held();
    });
    let (state, dir, _log) = opened_to_be_checked("check-kept", after);
    arrives(&reached);
    // The writer the check looked at is replaced, and damage met on the new one is
    // rebuilt with a reader held, which keeps the index.
    state.rebuild_index().expect("another rebuild");
    let reader = serat_index::Reader::open(&database(&dir)).expect("reader");
    damage_read(&state);
    wait_until("behind", || behind(&state) == Some(BehindCause::Other));
    release.send(()).expect("release");
    assert_eq!(
        ended.recv_timeout(Duration::from_secs(60)),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected),
    );
    assert!(indexer(&state).damage_stands(), "not kept");
    assert!(state.index_status().index_check_problems.is_some());
    drop(reader);
    state.close_vault();
}

/// TC-219: the check's rebuild is not the opening's one rebuild. The writer gets one more,
/// and then none.
#[test]
fn a_rebuild_by_the_check_is_not_the_openings_one() {
    let (state, dir, log) = opened_to_be_checked("check-first", Arc::new(|| {}));
    wait_until("the check's rebuild", || {
        rebuilds(&log) == 1 && ready(&state)
    });
    damage_write(&state, &dir);
    wait_until("one more", || rebuilds(&log) == 2 && ready(&state));
    assert_eq!(behind(&state), None);
    damage_write(&state, &dir);
    wait_until("behind", || behind(&state) == Some(BehindCause::Other));
    assert_eq!(rebuilds(&log), 2);
    state.close_vault();
}

/// TC-241: damage the writer met and no tick has seen is remembered by the close.
#[test]
fn a_close_remembers_damage_that_no_tick_has_seen() {
    let (state, dir, log) = opened_with("unseen", OpenHooks::default());
    // No more ticks look at the writer.
    indexer(&state).stop();
    let writer = {
        let guard = state.open_lock();
        let slot = guard
            .as_ref()
            .expect("open")
            .index_handle
            .lock()
            .expect("slot");
        let handle = slot.as_ref().expect("a handle");
        handle.fault_injector().fail_every_commit_with(11);
        handle.writer()
    };
    writer
        .submit(IndexOp::Remove {
            path: VaultPath::new("a.md").expect("path"),
        })
        .expect("taken");
    assert!(writer.flush().is_err());
    assert_eq!(rebuilds(&log), 0);
    state.close_vault();
    assert_eq!(left(&dir), ("building".to_owned(), 0));
}

/// TC-221: a held batch belongs to one opening of one vault. `cause_gone`: the cause has
/// ended when the first vault is opened again; otherwise it ends after that opening.
fn a_held_batch_stays_with_its_vault(cause_gone: bool) {
    let name = if cause_gone { "switch-gone" } else { "switch" };
    let (state, first, log) = opened_with(name, OpenHooks::default());
    let (other_state, second, _) = opened_with(&format!("{name}-other"), OpenHooks::default());
    other_state.close_vault();
    drop(other_state);
    let writer_of = |state: &AppState| {
        let guard = state.open_lock();
        let slot = guard
            .as_ref()
            .expect("open")
            .index_handle
            .lock()
            .expect("slot");
        let handle = slot.as_ref().expect("a handle");
        (handle.fault_injector(), handle.writer())
    };
    let nothing = || IndexOp::Remove {
        path: VaultPath::new("nothing.md").expect("path"),
    };
    let save = |dir: &Path, file: &str| {
        std::fs::write(dir.join(file), format!("# {file}\n\nheld\n")).expect("write");
    };
    let stored = |dir: &Path, file: &str| {
        let conn = rusqlite::Connection::open(database(dir)).expect("db");
        conn.query_row(
            "SELECT count(*) FROM notes WHERE path = ?1",
            [file],
            |row| row.get::<_, i64>(0),
        )
        .expect("count")
            == 1
    };

    let held = indexer(&state);
    held.stop_clock();
    let (faults, writer) = writer_of(&state);
    faults.fail_every_commit_with(13);
    save(&first, "held.md");
    wait_until("held", || writer.flush().is_err());
    held.advance(Duration::from_secs(3600));
    wait_until("behind", || behind(&state) == Some(BehindCause::DiskFull));
    // A change the consumer must defer, one refused at the writer.
    save(&first, "deferred.md");
    save(&first, "refused.md");
    assert!(writer.submit(nothing()).is_err());

    log.lock().expect("log").clear();
    open(&state, &second);
    let other = indexer(&state);
    let (_, writer) = writer_of(&state);
    writer.submit(nothing()).expect("accepted");
    save(&second, "own.md");
    wait_until("the second vault's save", || stored(&second, "own.md"));
    assert!(!other.rescan_owed());
    assert_eq!(behind(&state), None);
    let second_id = state.index_status().vault_id;
    assert!(
        log.lock()
            .expect("log")
            .iter()
            .filter(|s| s.vault_id == second_id)
            .all(|s| s.behind.is_none()),
        "behind was sent for the other vault"
    );
    for file in ["held.md", "deferred.md", "refused.md"] {
        assert!(
            !stored(&second, file),
            "{file} is in the other vault's index"
        );
    }

    open(&state, &first);
    if !cause_gone {
        let (faults, writer) = writer_of(&state);
        faults.fail_every_commit_with(13);
        save(&first, "after.md");
        wait_until("held again", || writer.flush().is_err());
        faults.stop_failing();
        wait_until("after.md", || stored(&first, "after.md"));
    }
    for file in ["held.md", "deferred.md", "refused.md"] {
        wait_until(file, || stored(&first, file));
    }
    state.close_vault();
}

#[test]
fn a_held_batch_stays_with_its_vault_when_the_cause_ends_meanwhile() {
    a_held_batch_stays_with_its_vault(true);
}

#[test]
fn a_held_batch_stays_with_its_vault_when_the_cause_is_still_there() {
    a_held_batch_stays_with_its_vault(false);
}
