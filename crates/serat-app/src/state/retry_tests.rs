//! Task #394: `retry_index`, trying an unavailable index again inside the open vault
//! (architecture §3.4, *Trying an unavailable index again*; FR-VLT-01, FR-VLT-04,
//! NFR-REL-01). The numbers are those of the ruling's test list.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use super::*;
use crate::ipc::{NoteBufferArgs, OpeningReason, Pos};

const NOTE: &str = "10-projects/serat.md";
const OTHER_FOLDER: &str =
    "the folder at this path is not the one that was opened; open the vault again";
const NO_FOLDER: &str = "the vault folder could not be opened to check its index: ";

#[derive(Debug, Clone)]
enum Seen {
    Status(IndexStatus),
    Changed,
    Opened,
}

type Log = Arc<Mutex<Vec<Seen>>>;

fn folder(name: &str) -> crate::TestDir {
    let dir = crate::test_temp_dir().join(format!("serat-retry-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("10-projects")).expect("fixture");
    std::fs::write(dir.join(NOTE), "# Serat\n").expect("fixture");
    crate::TestDir::new(dir)
}

fn database(root: &Path) -> PathBuf {
    let root = std::fs::canonicalize(root).expect("root");
    serat_index::index_path(&index_dir_for(&root))
}

/// An `index.db` that has to be rebuilt.
fn damage(root: &Path) -> PathBuf {
    std::fs::create_dir_all(root.join(".serat")).expect(".serat");
    let db = database(root);
    std::fs::write(&db, "not a database").expect("damage");
    db
}

fn state_with(hooks: OpenHooks) -> (Arc<AppState>, Log) {
    observed(app(hooks))
}

fn app(hooks: OpenHooks) -> AppState {
    AppState::with_settings(
        Arc::new(Startup::begin()),
        Boot::default(),
        Settings::default(),
    )
    .with_walk_gate(Duration::ZERO)
    .with_open_hooks(hooks)
}

fn observed(state: AppState) -> (Arc<AppState>, Log) {
    let state = Arc::new(state);
    let log: Log = Arc::default();
    let (statuses, changes, opens) = (Arc::clone(&log), Arc::clone(&log), Arc::clone(&log));
    state.events.install(move |status| {
        statuses
            .lock()
            .expect("log")
            .push(Seen::Status(status.clone()));
    });
    state
        .events
        .install_changed(move |_| changes.lock().expect("log").push(Seen::Changed));
    state
        .events
        .install_opened(move |_| opens.lock().expect("log").push(Seen::Opened));
    (state, log)
}

fn open(state: &AppState, root: &Path, opener: SeratIndexOpen) -> String {
    state
        .open_vault_with(
            OpenVaultArgs {
                root: root.display().to_string(),
            },
            opener,
        )
        .expect("open")
        .vault_id
}

fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !ok() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn length(log: &Log) -> usize {
    log.lock().expect("log").len()
}

fn statuses_from(log: &Log, from: usize) -> Vec<IndexStatus> {
    log.lock().expect("log")[from..]
        .iter()
        .filter_map(|seen| match seen {
            Seen::Status(status) => Some(status.clone()),
            _ => None,
        })
        .collect()
}

/// The first `Ready` or `Unavailable` sent after the first `from` messages.
fn ending(log: &Log, from: usize) -> IndexState {
    let find = || {
        statuses_from(log, from)
            .into_iter()
            .map(|status| status.state)
            .find(|state| {
                matches!(
                    state,
                    IndexState::Ready { .. } | IndexState::Unavailable { .. }
                )
            })
    };
    wait_until("the end of the open or the try", || find().is_some());
    find().expect("ended")
}

fn retry_with(state: &AppState, id: &str, opener: impl IndexOpen) {
    state
        .retry_index_with(
            &RetryIndexArgs {
                vault_id: id.to_owned(),
            },
            opener,
        )
        .expect("retry");
}

/// Where the try's first `Opening` is, after the first `from` messages: `retry_index` has
/// sent it by the time it returns. A status before it repeats the state from before.
fn try_began(log: &Log, from: usize) -> usize {
    log.lock().expect("log")[from..]
        .iter()
        .position(|seen| {
            matches!(seen, Seen::Status(status)
                if matches!(status.state, IndexState::Opening { .. }))
        })
        .expect("the try's Opening")
        + from
}

/// How the try pressed after the first `from` messages ended.
fn tried(log: &Log, from: usize) -> IndexState {
    ending(log, try_began(log, from))
}

/// Press, and wait for how it ends.
fn retry(state: &AppState, log: &Log, id: &str) -> IndexState {
    let from = length(log);
    retry_with(state, id, SeratIndexOpen::default());
    tried(log, from)
}

#[track_caller]
fn message(state: IndexState) -> String {
    match state {
        IndexState::Unavailable { message, .. } => message,
        other => panic!("not unavailable: {other:?}"),
    }
}

#[track_caller]
fn assert_ready(state: IndexState) {
    assert!(matches!(state, IndexState::Ready { .. }), "{state:?}");
}

fn parts(state: &AppState) -> (Arc<Publisher>, Arc<Indexer>, Arc<Extraction>) {
    let guard = state.open_lock();
    let open = guard.as_ref().expect("open");
    (
        Arc::clone(&open.publisher),
        Arc::clone(&open.indexer),
        Arc::clone(&open.extraction),
    )
}

fn finds(state: &AppState, word: &str, path: &str) -> bool {
    matches!(
        state.search(SearchArgs {
            query: word.into(),
            offset: 0,
            limit: 10,
        }),
        Ok(IndexRead::Ready {
            value: SearchOutcome::Hits { items },
        }) if items.iter().any(|hit| hit.path == path)
    )
}

fn save(state: &AppState, text: &str) {
    let read = state
        .read_file(ReadFileArgs { path: NOTE.into() })
        .expect("read");
    state
        .save_patch(&SavePatchArgs {
            path: NOTE.into(),
            base_hash: read.hash,
            patches: vec![Patch {
                from: Pos { line: 0, col: 0 },
                to: Pos { line: 0, col: 0 },
                insert: text.into(),
            }],
        })
        .expect("save");
}

/// A vault whose index could not be opened, because `index.db` needs a rebuild and is
/// held.
fn unavailable(
    name: &str,
    hooks: OpenHooks,
) -> (
    Arc<AppState>,
    Log,
    crate::TestDir,
    String,
    serat_index::rebuild::Held,
) {
    let dir = folder(name);
    let held = serat_index::rebuild::hold_against_removal(&damage(&dir));
    let (state, log) = state_with(hooks);
    let id = open(&state, &dir, SeratIndexOpen::default());
    message(ending(&log, 0));
    (state, log, dir, id, held)
}

// (1)
#[test]
fn a_try_after_the_cause_is_gone_ends_ready_inside_the_same_vault() {
    let (state, log, dir, id, held) = unavailable("released", OpenHooks::default());
    let read = state
        .read_file(ReadFileArgs { path: NOTE.into() })
        .expect("read");
    state
        .note_opened(&NoteBufferArgs {
            path: NOTE.into(),
            base_hash: read.hash.clone(),
        })
        .expect("registered");
    let (publisher, ..) = parts(&state);
    publisher.set_check_problems(Some(3));
    drop(held);

    let from = length(&log);
    assert_ready(retry(&state, &log, &id));
    wait_until("index://changed", || {
        log.lock().expect("log")[from..]
            .iter()
            .any(|seen| matches!(seen, Seen::Changed))
    });
    // Long enough for a second one that the throttle held back.
    std::thread::sleep(Duration::from_millis(600));

    // `Opening` first, and the count goes only after it: a press does not show the old
    // state again.
    let sent = statuses_from(&log, from);
    assert_eq!(sent[0].state, IndexState::Opening { reason: None });
    assert!(sent[1..].iter().all(|s| s.index_check_problems.is_none()));
    let after: Vec<Seen> = log.lock().expect("log")[from..].to_vec();
    let ready = after
        .iter()
        .position(|s| matches!(s, Seen::Status(s) if matches!(s.state, IndexState::Ready { .. })))
        .expect("ready");
    let changed: Vec<usize> = (0..after.len())
        .filter(|&i| matches!(after[i], Seen::Changed))
        .collect();
    assert_eq!(changed.len(), 1, "{after:?}");
    assert!(changed[0] > ready, "{after:?}");
    assert!(!after.iter().any(|s| matches!(s, Seen::Opened)));
    assert_eq!(state.vault_id().as_deref(), Some(id.as_str()));
    // The note is still registered: its base still saves.
    assert_eq!(state.editor().expect("editor").buffers().open_count(), 1);
    let changes = || {
        log.lock()
            .expect("log")
            .iter()
            .filter(|seen| matches!(seen, Seen::Changed))
            .count()
    };
    let before = changes();
    state
        .save_patch(&SavePatchArgs {
            path: NOTE.into(),
            base_hash: read.hash,
            patches: vec![Patch {
                from: Pos { line: 0, col: 0 },
                to: Pos { line: 0, col: 0 },
                insert: "wombat ".into(),
            }],
        })
        .expect("save");
    wait_until("the save in the index", || finds(&state, "wombat", NOTE));
    // The new writer announces what it commits.
    wait_until("index://changed for the save", || changes() > before);
    drop(dir);
}

// (2)
#[test]
fn a_try_with_the_cause_still_there_ends_unavailable_and_the_next_one_can_succeed() {
    let (state, log, _dir, id, held) = unavailable("still-held", OpenHooks::default());
    message(retry(&state, &log, &id));
    drop(held);
    assert_ready(retry(&state, &log, &id));
}

fn holder(root: &Path) -> serat_index::IndexHandle {
    let source = Vault::open(root).expect("vault");
    serat_index::open_or_rebuild(
        root,
        &root.join(".serat"),
        &source,
        &CommonMarkParser::new(),
        &|_| {},
    )
    .map(|(handle, _)| handle)
    .expect("the holder opens first")
}

fn impatient() -> SeratIndexOpen {
    SeratIndexOpen::default().with_retry(Duration::from_millis(10), Duration::from_millis(200))
}

// (3)
#[test]
fn a_try_after_another_holder_has_gone_finds_what_changed_meanwhile() {
    let dir = folder("other-holder");
    std::fs::write(dir.join("closed.md"), "# before\n").expect("fixture");
    let other = holder(&dir);
    // Changed while no vault of ours was open.
    std::fs::write(dir.join("closed.md"), "# narwhal, longer than before\n").expect("change");

    let (state, log) = state_with(OpenHooks::default());
    let id = open(&state, &dir, impatient());
    message(ending(&log, 0));
    save(&state, "quokka ");
    other.close().expect("close");

    let from = length(&log);
    assert_ready(retry(&state, &log, &id));
    assert!(
        !statuses_from(&log, from)
            .iter()
            .any(|s| matches!(s.state, IndexState::Rebuilding { .. })),
        "the old index was good"
    );
    wait_until("the change made while closed", || {
        finds(&state, "narwhal", "closed.md")
    });
    wait_until("the save made without an index", || {
        finds(&state, "quokka", NOTE)
    });
    // What the owed rescan's end starts.
    let (_, _, extraction) = parts(&state);
    wait_until("the extraction queue", || extraction.is_running());
}

// (4)
#[test]
fn a_try_after_a_failed_rebuild_at_run_time_searches_and_extracts_again() {
    let dir = folder("run-time");
    let (state, log) = state_with(OpenHooks::default());
    let id = open(&state, &dir, SeratIndexOpen::default());
    assert_ready(ending(&log, 0));
    let (_, _, extraction) = parts(&state);
    wait_until("the extraction queue", || extraction.is_running());

    let refused = serat_index::rebuild::refuse_builds(&database(&dir));
    state.rebuild_index().expect_err("refused");
    message(state.index_status().state);
    assert!(!extraction.is_running());
    drop(refused);

    assert_ready(retry(&state, &log, &id));
    wait_until("search", || finds(&state, "Serat", NOTE));
    wait_until("the extraction queue again", || extraction.is_running());
}

// (5)
#[test]
fn a_search_connection_left_behind_does_not_hold_up_the_try() {
    let dir = folder("left-behind");
    holder(&dir).close().expect("close");
    let other = holder(&dir);
    let (state, log) = state_with(OpenHooks::default());
    let id = open(&state, &dir, impatient());
    message(ending(&log, 0));
    other.close().expect("close");
    // Another `user_version`, at its place in the header: only a rebuild waits for
    // readers.
    let db = database(&dir);
    let mut bytes = std::fs::read(&db).expect("index.db");
    bytes[60..64].copy_from_slice(&1_u32.to_be_bytes());
    std::fs::write(&db, bytes).expect("index.db");
    let search = Arc::clone(&state.open_lock().as_ref().expect("open").search);
    drop(search.get(&db).expect("a connection"));

    let started = Instant::now();
    let from = length(&log);
    assert_ready(retry(&state, &log, &id));
    assert!(
        statuses_from(&log, from)
            .iter()
            .any(|s| matches!(s.state, IndexState::Rebuilding { .. }))
    );
    assert!(started.elapsed() < Duration::from_secs(8), "waited it out");
}

/// [`SeratIndexOpen`], counting the actors that run it.
struct Counted(SeratIndexOpen, Arc<AtomicUsize>);

impl IndexOpen for Counted {
    fn open(&mut self, root: &Path, dir: &Path, publish: &dyn Fn(IndexState)) {
        self.1.fetch_add(1, Ordering::SeqCst);
        self.0.open(root, dir, publish);
    }

    fn into_handle(self) -> Option<serat_index::IndexHandle> {
        self.0.into_handle()
    }

    fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
        self.0.install_commit_observer(observer);
    }

    fn expect_folder(&mut self, folder: Option<serat_vault::FileIdentity>) {
        self.0.expect_folder(folder);
    }
}

// (6)
#[test]
fn two_presses_start_one_actor_and_a_press_with_nothing_to_do_starts_none() {
    let (state, log, _dir, id, held) = unavailable("twice", OpenHooks::default());
    drop(held);
    let actors = Arc::new(AtomicUsize::new(0));
    let from = length(&log);
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                retry_with(
                    &state,
                    &id,
                    Counted(SeratIndexOpen::default(), Arc::clone(&actors)),
                );
            });
        }
    });
    assert_ready(tried(&log, from));
    assert_eq!(actors.load(Ordering::SeqCst), 1);

    // `Ready`: nothing.
    let from = length(&log);
    retry_with(
        &state,
        &id,
        Counted(SeratIndexOpen::default(), Arc::clone(&actors)),
    );
    assert_eq!(actors.load(Ordering::SeqCst), 1);
    // Other facts may still be arriving; none is the start of a try.
    assert!(
        statuses_from(&log, from)
            .iter()
            .all(|s| matches!(s.state, IndexState::Ready { .. }))
    );

    let press = |vault_id: &str| {
        state.retry_index(&RetryIndexArgs {
            vault_id: vault_id.to_owned(),
        })
    };
    assert!(matches!(press("v999"), Err(IpcError::VaultNotFound { .. })));
    state.close_vault();
    assert!(matches!(press(&id), Err(IpcError::VaultNotFound { .. })));
}

// (7)
#[test]
fn a_vault_closed_and_opened_again_during_a_try_waits_for_it() {
    let (state, log, dir, old, held) = unavailable("switch", OpenHooks::default());
    drop(held);
    let (locked, has_locked) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let (locked, released) = (Mutex::new(locked), Mutex::new(released));
    let opener = SeratIndexOpen::default().after_lock(move || {
        let _ = locked.lock().expect("tx").send(());
        let _ = released.lock().expect("rx").recv();
    });
    retry_with(&state, &old, opener);
    has_locked
        .recv_timeout(Duration::from_secs(30))
        .expect("the try has the lock");

    state.close_vault();
    let from = length(&log);
    let new = state
        .open_vault(OpenVaultArgs {
            root: dir.display().to_string(),
        })
        .expect("open");
    assert_eq!(
        new.index,
        IndexState::Opening {
            reason: Some(OpeningReason::PreviousIndexStillClosing),
        }
    );
    let new = new.vault_id;
    assert_ne!(new, old);
    release.send(()).expect("release");
    assert_ready(ending(&log, from));
    assert!(statuses_from(&log, from).iter().all(|s| s.vault_id == new));
}

/// Rename a folder, again while Windows refuses because a file in it is open for a
/// moment (the walk reading a note, for one).
fn rename(from: &Path, to: &Path) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while let Err(err) = std::fs::rename(from, to) {
        assert!(Instant::now() < deadline, "{}: {err}", from.display());
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Where [`swap`] put the vault's folder. Removed with this, if a failing test leaves it.
struct Away(PathBuf);

impl Drop for Away {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Move the vault's folder away and put an empty one in its place.
fn swap(root: &Path) -> Away {
    let away = Away(root.with_extension("away"));
    let empty = root.with_extension("empty");
    std::fs::create_dir(&empty).expect("empty");
    rename(root, &away.0);
    rename(&empty, root);
    away
}

fn swap_back(root: &Path, away: &Away) {
    std::fs::remove_dir(root).expect("it is empty");
    rename(&away.0, root);
}

fn is_empty(dir: &Path) -> bool {
    std::fs::read_dir(dir).expect("dir").next().is_none()
}

// (8)
#[test]
fn a_try_makes_no_index_in_another_folder_at_the_same_path() {
    let (state, log, dir, id, held) = unavailable("swapped", OpenHooks::default());
    drop(held);
    let away = swap(&dir);
    assert_eq!(message(retry(&state, &log, &id)), OTHER_FOLDER);
    assert!(is_empty(&dir));
    // No folder at all.
    std::fs::remove_dir(&*dir).expect("remove");
    let gone = message(retry(&state, &log, &id));
    assert!(gone.starts_with(NO_FOLDER), "{gone}");
    assert!(!dir.exists());
    rename(&away.0, &dir);
    assert_ready(retry(&state, &log, &id));
}

// (8)
#[test]
fn a_folder_swapped_during_the_wait_for_the_lock_ends_the_wait() {
    let dir = folder("swapped-waiting");
    let other = Mutex::new(Some(holder(&dir)));
    let (state, log) = state_with(OpenHooks::default());
    let id = open(&state, &dir, impatient());
    message(ending(&log, 0));

    let root = dir.to_path_buf();
    let away = Arc::new(Mutex::new(None));
    let kept = Arc::clone(&away);
    let from = length(&log);
    // Inside the wait, on the actor's thread: the holder lets go, so that nothing is
    // open in the folder, and the folder is swapped before the next look.
    let opener = SeratIndexOpen::default()
        .with_retry(Duration::from_millis(10), Duration::from_secs(60))
        .while_waiting(move || {
            if let Some(other) = other.lock().expect("holder").take() {
                other.close().expect("close");
                *kept.lock().expect("away") = Some(swap(&root));
            }
        });
    retry_with(&state, &id, opener);
    assert_eq!(message(tried(&log, from)), OTHER_FOLDER);
    assert!(
        statuses_from(&log, from).iter().any(|s| {
            s.state
                == IndexState::Opening {
                    reason: Some(OpeningReason::IndexHeldByAnotherProcess),
                }
        }),
        "it never waited"
    );
    assert!(is_empty(&dir));
    let away = away.lock().expect("away").take().expect("swapped");
    swap_back(&dir, &away);
}

// (8) Unix only, because of how the case is made: the folder is moved while the try holds
// `.serat/index.lock` open in it, which Windows refuses. A user on Windows can still meet
// it, with no rename: a drive is pulled and another takes its letter, or a network drive
// is reconnected elsewhere. That a refusal under the lock touches no index file is tested
// on every platform in serat-index; that Serat refuses there for another folder, only here.
#[cfg(unix)]
#[test]
fn a_folder_swapped_once_the_lock_is_taken_gets_no_index_file() {
    let (state, log, dir, id, held) = unavailable("swapped-locked", OpenHooks::default());
    drop(held);
    let root = dir.to_path_buf();
    let away = Arc::new(Mutex::new(None));
    let kept = Arc::clone(&away);
    let from = length(&log);
    retry_with(
        &state,
        &id,
        SeratIndexOpen::default().after_lock(move || {
            *kept.lock().expect("away") = Some(swap(&root));
        }),
    );
    assert_eq!(message(tried(&log, from)), OTHER_FOLDER);
    assert!(is_empty(&dir));
    let away = away.lock().expect("away").take().expect("swapped");
    assert_eq!(
        std::fs::read(away.0.join(".serat/index.db")).expect("index.db"),
        b"not a database"
    );
    swap_back(&dir, &away);
}

// (8) Two reads that differ give the same vault without an identity: serat-vault's test.
#[test]
fn a_vault_without_an_identity_opens_and_is_tried_again() {
    let (state, log, _dir, id, held) = unavailable(
        "no-identity",
        OpenHooks {
            no_identity: true,
            ..OpenHooks::default()
        },
    );
    drop(held);
    assert_ready(retry(&state, &log, &id));
}

// (9)
#[test]
fn a_try_starts_the_watch_again() {
    let (state, log, dir, id, held) = unavailable("dead-watch", OpenHooks::default());
    let tree: Arc<Mutex<String>> = Arc::default();
    let sent = Arc::clone(&tree);
    state
        .open_tree(Arc::new(move |message| {
            sent.lock().expect("tree").push_str(&format!("{message:?}"));
            true
        }))
        .expect("tree");
    wait_until("the first walk", || {
        tree.lock().expect("tree").contains("WalkSettled")
    });
    let watch = state.open_lock().as_ref().expect("open").walk.rewatch();
    watch.end_watch();
    // Nothing is watching: only comparing the whole vault can find this.
    std::fs::write(dir.join("missed.md"), "# missed\n").expect("write");
    drop(held);
    assert_ready(retry(&state, &log, &id));
    let (_, indexer, _) = parts(&state);
    wait_until("the owed rescan", || !indexer.rescan_owed());
    // Past the rescan the new watch asks for, so only the watch can bring what follows.
    std::thread::sleep(Duration::from_millis(800));
    std::fs::write(dir.join("outside.md"), "# axolotl\n").expect("write");
    wait_until("the change from outside", || {
        finds(&state, "axolotl", "outside.md")
    });
    wait_until("the tree to hear of the missed file", || {
        tree.lock().expect("tree").contains("missed.md")
    });
}

/// [`SeratIndexOpen`], not looking at anything until it is told to.
struct Paused(SeratIndexOpen, mpsc::Receiver<()>);

impl IndexOpen for Paused {
    fn open(&mut self, root: &Path, dir: &Path, publish: &dyn Fn(IndexState)) {
        let _ = self.1.recv();
        self.0.open(root, dir, publish);
    }

    fn into_handle(self) -> Option<serat_index::IndexHandle> {
        self.0.into_handle()
    }

    fn install_commit_observer(&mut self, observer: serat_index::CommitObserver) {
        self.0.install_commit_observer(observer);
    }

    fn expect_folder(&mut self, folder: Option<serat_vault::FileIdentity>) {
        self.0.expect_folder(folder);
    }
}

// (8), at an ordinary open.
#[test]
fn an_open_makes_no_index_in_a_folder_that_took_the_vaults_place() {
    let dir = folder("swapped-at-open");
    let (state, log) = state_with(OpenHooks::default());
    let (go, told) = mpsc::channel();
    state
        .open_vault_with(
            OpenVaultArgs {
                root: dir.display().to_string(),
            },
            Paused(SeratIndexOpen::default(), told),
        )
        .expect("open");
    let away = swap(&dir);
    go.send(()).expect("go");
    assert_eq!(message(ending(&log, 0)), OTHER_FOLDER);
    assert!(is_empty(&dir));
    state.close_vault();
    swap_back(&dir, &away);
}

// The wait for the old actor runs out: it is inside a listener that does not return.
#[test]
fn a_try_goes_on_when_the_old_actor_is_held_up_in_a_listener() {
    let dir = folder("listener");
    let held = serat_index::rebuild::hold_against_removal(&damage(&dir));
    let (state, log) =
        observed(app(OpenHooks::default()).with_actor_deadline(Duration::from_millis(100)));
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(Some(released));
    let seen = Arc::clone(&log);
    state.events.install(move |status| {
        seen.lock().expect("log").push(Seen::Status(status.clone()));
        if matches!(status.state, IndexState::Unavailable { .. }) {
            let once = released.lock().expect("released").take();
            if let Some(released) = once {
                let _ = released.recv();
            }
        }
    });
    let id = open(&state, &dir, SeratIndexOpen::default());
    message(ending(&log, 0));
    drop(held);

    let from = length(&log);
    let pressing = {
        let (state, id) = (Arc::clone(&state), id.clone());
        std::thread::spawn(move || retry_with(&state, &id, SeratIndexOpen::default()))
    };
    wait_until("the old actor to be given up on", || {
        state.detached.live_count() == 1
    });
    release.send(()).expect("release");
    pressing.join().expect("pressed");
    assert_ready(tried(&log, from));
}

/// TC-243 (task #423): a disk that is full during a rebuild ends it in `Unavailable`,
/// never in `Ready` with notes set aside, and *Try again* then gives every note.
#[test]
fn a_rebuild_on_a_full_disk_ends_unavailable_and_a_retry_gives_every_note() {
    let dir = folder("full-rebuild");
    std::fs::write(dir.join("other.md"), "# Other\n").expect("fixture");
    let (state, log) = state_with(OpenHooks::default());
    let id = open(&state, &dir, SeratIndexOpen::default());
    assert_ready(ending(&log, 0));

    let full = serat_index::rebuild::fill_disk(&database(&dir));
    let from = length(&log);
    state.rebuild_index().expect_err("no room");
    // Counted from the start of the rebuild: a status of the index before it can
    // arrive late, under load.
    let rebuilding = log.lock().expect("log")[from..]
        .iter()
        .position(|seen| {
            matches!(seen, Seen::Status(s) if matches!(s.state, IndexState::Rebuilding { .. }))
        })
        .expect("rebuilding");
    let from = from + rebuilding;
    message(ending(&log, from));
    assert!(
        statuses_from(&log, from)
            .iter()
            .all(|s| !matches!(s.state, IndexState::Ready { .. })),
        "never ready"
    );

    drop(full);
    assert_ready(retry(&state, &log, &id));
    let reader = serat_index::Reader::open(&database(&dir)).expect("reader");
    for path in [NOTE, "other.md"] {
        let checked = reader.note_check(path).expect("check");
        assert!(checked.is_some(), "{path} is read");
    }
    drop(reader);
    state.close_vault();
}
